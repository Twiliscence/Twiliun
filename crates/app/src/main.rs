// 發行版在 Windows 上不開主控台視窗
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod account;
mod browse;
mod chest;
mod game;
mod i18n;
mod jobs;
mod logs;
mod motion;
mod phone;
mod pictures;
mod resources;
mod theme;
mod view;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use iced::theme::Mode;
use iced::{Subscription, Task, Theme, event, mouse, system, window};
use twiliun_core::content::{self, Entry, ModEntry, World};
use twiliun_core::install;
use twiliun_core::instances::{self, Instance};
use twiliun_core::loader;
use twiliun_core::pack::{self, Pack};
use twiliun_core::settings::{self, LanguageChoice, Settings, ThemeChoice};

use crate::i18n::Strings;
use crate::jobs::{ImportKind, Job};

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("Twiliun")
        .theme(App::theme)
        .subscription(App::subscription)
        .settings(iced::Settings {
            fonts: vec![theme::FONT_BYTES.into()],
            default_font: theme::FONT,
            default_text_size: theme::TEXT_BODY.into(),
            ..iced::Settings::default()
        })
        .window(window::Settings {
            size: (1200.0, 860.0).into(),
            min_size: Some((1040.0, 720.0).into()),
            icon: window::icon::from_file_data(include_bytes!("../assets/brand/window.png"), None)
                .ok(),
            ..window::Settings::default()
        })
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Phone,
    Chest,
    Browse,
    Logs,
    Settings,
}

/// 錯誤顯示在哪裡
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Home,
    Account,
    Content,
    Settings,
}

/// 畫面切換動畫的長度
const TRANSITION: Duration = Duration::from_millis(320);

/// 玩家的內容清單。在背景從磁碟讀，畫面只看這份快取
#[derive(Debug, Clone, Default)]
struct Content {
    loaded: bool,
    mods: Vec<ModEntry>,
    packs: Vec<Entry>,
    shaders: Vec<Entry>,
    worlds: Vec<World>,
    /// 啟用中的各個世界的資料包
    datapacks: HashMap<String, Vec<Entry>>,
}

/// 回傳內容和讀取時的錯誤
fn load_content(data_dir: &Path, game_dir: &Path) -> (Content, Option<String>) {
    let mut errors = Vec::new();
    let mut keep = |error| errors.push(error);
    let mut content = Content {
        loaded: true,
        mods: content::list_mods(data_dir, game_dir)
            .map_err(&mut keep)
            .unwrap_or_default(),
        packs: content::list_resource_packs(game_dir)
            .map_err(&mut keep)
            .unwrap_or_default(),
        shaders: content::list_shaders(game_dir)
            .map_err(&mut keep)
            .unwrap_or_default(),
        worlds: content::list_worlds(game_dir)
            .map_err(&mut keep)
            .unwrap_or_default(),
        datapacks: HashMap::new(),
    };
    for world in content.worlds.iter().filter(|w| w.enabled) {
        let list = content::list_datapacks(game_dir, world)
            .map_err(&mut keep)
            .unwrap_or_default();
        content.datapacks.insert(world.name.clone(), list);
    }
    let error = (!errors.is_empty()).then(|| errors.join("\n"));
    (content, error)
}

struct App {
    data_dir: PathBuf,
    instance: Option<Instance>,
    pack: Option<Pack>,
    settings: Settings,
    locale: Option<String>,
    system_mode: Mode,
    screen: Screen,
    error: Option<(Place, String)>,
    account: account::State,
    game: game::State,
    content: Content,
    phone: phone::State,
    chest: chest::State,
    browse: browse::State,
    /// 正在背景執行檔案操作
    working: bool,
    queued: VecDeque<Job>,
    /// 遊戲執行中先記下來的模組變更
    pending: Vec<Job>,
    /// 較舊的讀取結果用這個分辨
    content_request: u64,
    pictures: pictures::Pictures,
    resources: resources::State,
    /// 轉場開始的時間和進度 (0 到 1)
    transition: Option<(Instant, f32)>,
}

#[derive(Debug, Clone)]
enum Message {
    Open(Screen),
    SystemTheme(Mode),
    ThemePicked(ThemeChoice),
    LanguagePicked(LanguageChoice),
    MemoryPicked(u32),
    PackFetched(Result<Option<Pack>, String>),
    OpenDataFolder,
    /// 遊戲資料夾底下的子資料夾
    OpenFolder(&'static str),
    FileDropped(PathBuf),
    MouseReleased,
    JobsDone(Result<(), String>, Box<(Content, Option<String>)>),
    ContentLoaded(u64, Box<(Content, Option<String>)>),
    Picture(pictures::Key, Result<pictures::Pixels, String>),
    Frame(Instant),
    Account(account::Message),
    Game(game::Message),
    Phone(phone::Message),
    Chest(chest::Message),
    Browse(browse::Message),
    Resources(resources::Message),
}

/// 會卡住執行緒的工作放到背景
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

fn events(event: iced::Event, _: event::Status, _: window::Id) -> Option<Message> {
    match event {
        iced::Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
            Some(Message::MouseReleased)
        }
        _ => None,
    }
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let mut app = Self {
            data_dir: PathBuf::new(),
            instance: None,
            pack: None,
            settings: Settings::default(),
            locale: sys_locale::get_locale(),
            system_mode: Mode::None,
            screen: Screen::Home,
            error: None,
            account: account::State::default(),
            game: game::State::default(),
            content: Content::default(),
            phone: phone::State::default(),
            chest: chest::State::default(),
            browse: browse::State::default(),
            working: false,
            queued: VecDeque::new(),
            pending: Vec::new(),
            content_request: 0,
            pictures: pictures::Pictures::default(),
            resources: resources::State::default(),
            transition: None,
        };
        let mode = system::theme().map(Message::SystemTheme);
        let started = install::data_dir().and_then(|dir| {
            app.settings = settings::load(&dir);
            app.data_dir = dir;
            let server = instances::twiliscence(&app.data_dir)?;
            // 上次選了別的版本就沿用
            let chosen = app.settings.instance.as_ref().and_then(|id| {
                instances::list(&app.data_dir)
                    .ok()?
                    .into_iter()
                    .find(|i| i.id == *id)
            });
            Ok(chosen.unwrap_or(server))
        });
        let instance = match started {
            Ok(instance) => instance,
            Err(error) => {
                app.error = Some((Place::Home, error));
                return (app, mode);
            }
        };
        app.instance = Some(instance);
        let content = app.reload();
        let pack = app.fetch_pack();
        let account = app.start_account();
        let disk = app.measure_disk();
        (app, Task::batch([mode, content, pack, account, disk]))
    }

    fn t(&self) -> &'static Strings {
        i18n::strings(self.settings.language, self.locale.as_deref())
    }

    fn game_dir(&self) -> Result<PathBuf, String> {
        let instance = self.instance.as_ref().ok_or("找不到遊戲資料夾")?;
        instances::game_dir(&self.data_dir, &instance.id)
    }

    /// 伺服器設定檔只管伺服器版本的實例
    fn server_pack(&self) -> Option<&Pack> {
        let server = self.instance.as_ref().is_none_or(|i| i.twiliscence);
        self.pack.as_ref().filter(|_| server)
    }

    /// 目前要啟動的遊戲版本
    fn version(&self) -> Option<&str> {
        match self.server_pack() {
            Some(pack) => Some(&pack.minecraft),
            None => self.instance.as_ref().map(|i| i.version.as_str()),
        }
    }

    fn loader(&self) -> Option<loader::Kind> {
        match self.server_pack() {
            Some(pack) => pack.loader.as_ref(),
            None => self.instance.as_ref().and_then(|i| i.loader.as_ref()),
        }
        .map(loader::Loader::kind)
    }

    fn server(&self) -> &str {
        self.pack
            .as_ref()
            .and_then(|p| p.server.as_deref())
            .or_else(|| self.instance.as_ref().and_then(|i| i.server.as_deref()))
            .unwrap_or(pack::DEFAULT_SERVER)
    }

    fn fetch_pack(&self) -> Task<Message> {
        let Ok(game_dir) = instances::twiliscence(&self.data_dir)
            .and_then(|i| instances::game_dir(&self.data_dir, &i.id))
        else {
            return Task::none();
        };
        let data_dir = self.data_dir.clone();
        Task::perform(
            async move {
                let client = install::client()?;
                pack::fetch(&client, &data_dir, &game_dir).await
            },
            Message::PackFetched,
        )
    }

    /// 在背景重新讀取內容清單，讀完之前畫面繼續顯示舊的
    fn reload(&mut self) -> Task<Message> {
        let Ok(game_dir) = self.game_dir() else {
            return Task::none();
        };
        let data_dir = self.data_dir.clone();
        self.content_request += 1;
        let request = self.content_request;
        Task::perform(
            blocking(move || Ok(Box::new(load_content(&data_dir, &game_dir)))),
            move |result| {
                let content = result.unwrap_or_else(|e| Box::new((Content::default(), Some(e))));
                Message::ContentLoaded(request, content)
            },
        )
    }

    fn set_content(&mut self, (content, error): (Content, Option<String>)) {
        self.content = content;
        if let Some(error) = error {
            self.error = Some((Place::Content, error));
        }
    }

    /// 資料包畫面選的世界，沒選過時用第一個啟用中的
    fn datapack_world(&self) -> Option<World> {
        let mut enabled = self.content.worlds.iter().filter(|w| w.enabled);
        let first = enabled.clone().next();
        enabled
            .find(|w| Some(&w.name) == self.browse.world.as_ref())
            .or(first)
            .cloned()
    }

    fn datapacks(&self) -> &[Entry] {
        self.datapack_world()
            .and_then(|w| self.content.datapacks.get(&w.name))
            .map_or(&[], Vec::as_slice)
    }

    fn animate(&mut self) {
        self.transition = Some((Instant::now(), 0.0));
    }

    /// 排進背景工作，前一批做完才做下一批
    fn run(&mut self, jobs: impl IntoIterator<Item = Job>) -> Task<Message> {
        self.queued.extend(jobs);
        if self.working || self.queued.is_empty() {
            return Task::none();
        }
        let game_dir = match self.game_dir() {
            Ok(dir) => dir,
            Err(error) => {
                self.error = Some((Place::Content, error));
                return Task::none();
            }
        };
        let jobs: Vec<Job> = self.queued.drain(..).collect();
        let data_dir = self.data_dir.clone();
        self.working = true;
        // 改完在同一個背景工作裡重讀，按鈕恢復時清單已經是新的
        let work = blocking(move || {
            let result = jobs::run(jobs, &data_dir, &game_dir);
            Ok((result, Box::new(load_content(&data_dir, &game_dir))))
        });
        Task::perform(work, |done| {
            let (result, content) =
                done.unwrap_or_else(|e| (Err(e), Box::new((Content::default(), None))));
            Message::JobsDone(result, content)
        })
    }

    fn dropped(&mut self, path: PathBuf) -> Task<Message> {
        let t = self.t();
        if self.account.adding() {
            return Task::none();
        }
        self.error = None;
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        let kind = if path.is_dir() {
            Ok(ImportKind::World)
        } else {
            match extension.as_deref() {
                Some("jar") => Ok(ImportKind::Mod),
                Some("zip") => self.zip_kind().ok_or(t.drop_ambiguous),
                _ => Err(t.drop_unsupported),
            }
        };
        // 拖進來之後切到看得到結果的畫面
        if self.screen != Screen::Browse {
            self.screen = Screen::Phone;
            match &kind {
                Ok(ImportKind::Mod) => self.phone.tab = phone::Tab::Mods,
                Ok(ImportKind::ResourcePack) => self.phone.tab = phone::Tab::ResourcePacks,
                Ok(ImportKind::World) => self.phone.tab = phone::Tab::Worlds,
                _ => {}
            }
        }
        match kind {
            Ok(kind) => self.import(kind, path, false),
            Err(message) => {
                self.error = Some((Place::Content, message.to_owned()));
                Task::none()
            }
        }
    }

    /// 壓縮檔看不出種類，照目前的分頁決定
    fn zip_kind(&self) -> Option<ImportKind> {
        use twiliun_core::modrinth::ProjectKind;
        match self.screen {
            Screen::Phone if self.phone.tab == phone::Tab::ResourcePacks => {
                Some(ImportKind::ResourcePack)
            }
            Screen::Browse => match self.browse.kind {
                ProjectKind::ResourcePack => Some(ImportKind::ResourcePack),
                ProjectKind::Shader => Some(ImportKind::Shader),
                ProjectKind::DataPack => self.datapack_world().map(ImportKind::Datapack),
                ProjectKind::Mod => None,
            },
            _ => None,
        }
    }

    /// 依遊戲狀態決定立刻匯入、等重新啟動，或拒絕
    fn import(&mut self, kind: ImportKind, source: PathBuf, downloaded: bool) -> Task<Message> {
        let t = self.t();
        let running = self.game.running();
        let refused = if self.game.preparing() {
            Some(t.locked_while_preparing)
        } else if running && matches!(kind, ImportKind::World | ImportKind::Datapack(_)) {
            Some(t.locked_while_running)
        } else {
            None
        };
        if let Some(message) = refused {
            self.error = Some((Place::Content, message.to_owned()));
            return Task::none();
        }
        let later = running && kind == ImportKind::Mod;
        let job = Job::Import {
            kind,
            source,
            downloaded,
        };
        if later {
            self.pending.push(job);
            Task::none()
        } else {
            self.run([job])
        }
    }

    fn save_settings(&mut self) {
        self.error = settings::save(&self.data_dir, &self.settings)
            .err()
            .map(|e| (Place::Settings, e));
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Open(screen) => {
                self.screen = screen;
                self.error = None;
                self.account.close_menu();
                self.phone.reset();
                self.animate();
                let reload = self.reload();
                let next = match screen {
                    Screen::Logs => self.open_logs(),
                    Screen::Browse => self.search_if_empty(),
                    Screen::Chest => self.open_chest(),
                    Screen::Home | Screen::Settings => self.measure_disk(),
                    _ => Task::none(),
                };
                return Task::batch([reload, next]);
            }
            Message::SystemTheme(mode) => self.system_mode = mode,
            Message::ThemePicked(theme) => {
                self.settings.theme = theme;
                self.save_settings();
            }
            Message::LanguagePicked(language) => {
                self.settings.language = language;
                self.save_settings();
            }
            Message::MemoryPicked(memory) => {
                // 同步完成時會換掉 instance，期間的修改會遺失
                if !self.game.preparing()
                    && let Some(instance) = &mut self.instance
                {
                    instance.memory_gb = memory;
                    resources::raise_memory_limit(instance);
                    self.error = instances::save(&self.data_dir, instance)
                        .err()
                        .map(|e| (Place::Settings, e));
                }
            }
            Message::Resources(message) => return self.update_resources(message),
            Message::PackFetched(Ok(pack)) => {
                self.pack = pack;
                let reload = self.reload();
                // 設定取得前打開瀏覽畫面時，載入器還不知道，沒有搜尋
                let search = match self.screen {
                    Screen::Browse => self.search_if_empty(),
                    _ => Task::none(),
                };
                return Task::batch([reload, search]);
            }
            Message::PackFetched(Err(error)) => self.error = Some((Place::Home, error)),
            Message::OpenDataFolder => {
                self.error = open::that_detached(&self.data_dir)
                    .err()
                    .map(|e| (Place::Settings, e.to_string()));
            }
            Message::OpenFolder(folder) => {
                let opened = self.game_dir().and_then(|dir| {
                    let dir = dir.join(folder);
                    std::fs::create_dir_all(&dir)
                        .and_then(|()| open::that_detached(dir))
                        .map_err(|e| e.to_string())
                });
                self.error = opened.err().map(|e| (Place::Content, e));
            }
            Message::FileDropped(path) => return self.dropped(path),
            Message::MouseReleased => {
                return Task::batch([self.drag_end(), self.chest_release()]);
            }
            Message::ContentLoaded(request, content) => {
                if request == self.content_request {
                    self.set_content(*content);
                }
            }
            Message::Picture(key, result) => self.pictures.loaded(key, result),
            Message::Frame(now) => {
                if let Some((start, progress)) = &mut self.transition {
                    *progress = now.duration_since(*start).div_duration_f32(TRANSITION);
                    if *progress >= 1.0 {
                        self.transition = None;
                    }
                }
            }
            Message::JobsDone(result, content) => {
                self.working = false;
                // 這份比任何還沒回來的讀取新
                self.content_request += 1;
                self.set_content(*content);
                if let Err(error) = result {
                    self.error = Some((Place::Content, error));
                }
                let next = self.run([]);
                return Task::batch([next, self.after_jobs()]);
            }
            Message::Account(message) => return self.update_account(message),
            Message::Game(message) => return self.update_game(message),
            Message::Phone(message) => return self.update_phone(message),
            Message::Chest(message) => return self.update_chest(message),
            Message::Browse(message) => return self.update_browse(message),
        }
        Task::none()
    }

    fn theme(&self) -> Theme {
        // 主頁的底是主視覺，固定用深色
        let choice = if self.screen == Screen::Home && !self.account.adding() {
            ThemeChoice::Dark
        } else {
            self.settings.theme
        };
        theme::resolve(choice, self.system_mode)
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            system::theme_changes().map(Message::SystemTheme),
            event::listen_with(events),
            // 只在轉場時要畫面更新通知，閒置時不耗電
            if self.transition.is_some() {
                window::frames().map(Message::Frame)
            } else {
                Subscription::none()
            },
            self.spin_ticks(),
        ])
    }
}
