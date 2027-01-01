// 發行版在 Windows 上不開主控台視窗
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod theme;
mod view;

use std::fmt;

use iced::theme::Mode;
use iced::widget::{
    button, checkbox, container, pick_list, progress_bar, qr_code, row, rule, scrollable, space,
    text, text_input,
};
use iced::{
    Center, Color, Element, Font, Length, Subscription, Task, Theme, clipboard, system, task,
};
use theme::ThemeOption;
use twiliun_core::auth::{self, Account, DeviceCode};
use twiliun_core::install::{self, Plan};
use twiliun_core::instances::{self, Instance};
use twiliun_core::launch::{self, GameEvent, Launch};
use twiliun_core::loader::{self, Kind, Loader};
use twiliun_core::pack;
use twiliun_core::settings::{self, Settings};
use twiliun_core::versions::{self, Version};

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("Twiliun")
        .theme(App::theme)
        .subscription(App::subscription)
        .window_size((720.0, 600.0))
        .run()
}

enum Versions {
    Loading,
    Loaded(Vec<Version>),
    Failed(String),
}

enum Login {
    SignedOut(Option<String>),
    Restoring { _task: task::Handle },
    Adding(Box<Adding>),
    SignedIn(Account),
}

// 離開這個畫面時 Handle 被丟棄，背景的登入工作跟著中止
#[derive(Default)]
struct Adding {
    device: Option<(DeviceCode, qr_code::Data)>,
    device_task: Option<task::Handle>,
    browser_task: Option<task::Handle>,
    error: Option<String>,
}

enum Install {
    Idle,
    Preparing {
        _task: task::Handle,
    },
    Downloading {
        done: usize,
        total: usize,
        launch: Box<Launch>,
        installer: Option<Loader>,
        _task: task::Handle,
    },
    InstallingLoader {
        _task: task::Handle,
    },
    Syncing {
        _task: task::Handle,
    },
    Running,
    Finished(String),
    Failed(String),
}

struct App {
    install: Install,
    instances: Vec<Instance>,
    instance: Option<String>,
    /// 按下啟動當時的實例，下載期間改選別的不受影響
    playing: Option<Instance>,
    /// Some 代表正在新增實例，內容是名稱
    new_name: Option<String>,
    new_loader: LoaderChoice,
    /// 正在查詢載入器版本
    creating: bool,
    confirm_delete: bool,
    notice: Option<String>,
    log: Vec<String>,
    login: Login,
    settings: Settings,
    system_mode: Mode,
    versions: Versions,
    show_all: bool,
    selected: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    Fetched(Result<Vec<Version>, String>),
    Retry,
    ThemePicked(ThemeOption),
    SystemTheme(Mode),
    ShowAll(bool),
    Selected(String),
    Login,
    CodeReceived(Result<DeviceCode, String>),
    LoggedIn(Result<Account, String>),
    BrowserLogin,
    CopyCode,
    OpenLink,
    CancelLogin,
    Restored(Result<Option<Account>, String>),
    LoggedOut(Result<(), String>),
    Logout,
    Play,
    MemoryPicked(Memory),
    InstancePicked(String),
    NewInstance,
    AddTwiliscence,
    PackSynced(Result<Instance, String>),
    NameChanged(String),
    CreateInstance,
    LoaderPicked(LoaderChoice),
    LoaderFound {
        version: String,
        loader: Result<Loader, String>,
    },
    LoaderInstalled(Result<Box<Launch>, String>),
    CancelCreate,
    OpenFolder,
    AskDelete,
    CancelDelete,
    Delete,
    Game(GameEvent),
    CloseLog,
    Planned(Result<Box<Plan>, String>),
    Downloaded(Result<(), String>),
    CancelInstall,
}

const LOG_LINES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LoaderChoice(Option<Kind>);

impl LoaderChoice {
    const ALL: [Self; 4] = [
        Self(None),
        Self(Some(Kind::ALL[0])),
        Self(Some(Kind::ALL[1])),
        Self(Some(Kind::ALL[2])),
    ];
}

impl fmt::Display for LoaderChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(kind) => kind.fmt(f),
            None => f.write_str("不裝模組載入器"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Memory(u32);

impl Memory {
    const ALL: [Self; 4] = [Self(2), Self(4), Self(6), Self(8)];
}

impl fmt::Display for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} GB", self.0)
    }
}

fn prepare(version: Version, instance: &Instance) -> Result<Task<Message>, String> {
    let dir = install::data_dir()?;
    let game_dir = instances::game_dir(&dir, &instance.id)?;
    let plan = install::plan(
        install::client()?,
        version,
        dir,
        game_dir,
        instance.loader.clone(),
    );
    let plan = async move { plan.await.map(Box::new) };
    Ok(Task::perform(plan, Message::Planned))
}

fn fetch() -> Task<Message> {
    Task::perform(versions::fetch_manifest(), |result| {
        Message::Fetched(result.map(|m| m.versions).map_err(|e| e.to_string()))
    })
}

impl App {
    fn new() -> (Self, Task<Message>) {
        let app = Self {
            install: Install::Idle,
            instances: Vec::new(),
            instance: None,
            playing: None,
            new_name: None,
            new_loader: LoaderChoice(None),
            creating: false,
            confirm_delete: false,
            notice: None,
            log: Vec::new(),
            login: Login::SignedOut(None),
            settings: install::data_dir()
                .map(|dir| settings::load(&dir))
                .unwrap_or_default(),
            system_mode: Mode::None,
            versions: Versions::Loading,
            show_all: false,
            selected: None,
        };
        let mut app = app;
        app.reload();
        app.instance = app.instances.first().map(|i| i.id.clone());
        let (restore, handle) = Task::perform(auth::restore_login(), Message::Restored).abortable();
        app.login = Login::Restoring {
            _task: handle.abort_on_drop(),
        };
        let mode = system::theme().map(Message::SystemTheme);
        (app, Task::batch([fetch(), restore, mode]))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Fetched(Ok(list)) => self.versions = Versions::Loaded(list),
            Message::Fetched(Err(error)) => self.versions = Versions::Failed(error),
            Message::Retry => {
                self.versions = Versions::Loading;
                return fetch();
            }
            Message::ThemePicked(ThemeOption(choice)) => {
                self.settings.theme = choice;
                let saved =
                    install::data_dir().and_then(|dir| settings::save(&dir, &self.settings));
                self.notice = saved.err();
            }
            Message::SystemTheme(mode) => self.system_mode = mode,
            Message::ShowAll(show_all) => self.show_all = show_all,
            Message::Selected(id) => self.selected = Some(id),
            Message::Login => {
                let (task, handle) =
                    Task::perform(auth::request_device_code(), Message::CodeReceived).abortable();
                self.login = Login::Adding(Box::new(Adding {
                    device_task: Some(handle.abort_on_drop()),
                    ..Adding::default()
                }));
                return task;
            }
            Message::CodeReceived(result) => {
                if let Login::Adding(adding) = &mut self.login {
                    match result {
                        Ok(code) => {
                            // otc 參數讓掃描 QR 碼後不用再輸入代碼
                            let link = format!("{}?otc={}", code.verification_uri, code.user_code);
                            match qr_code::Data::new(link) {
                                Ok(qr) => adding.device = Some((code.clone(), qr)),
                                Err(error) => adding.error = Some(error.to_string()),
                            }
                            let (task, handle) =
                                Task::perform(auth::finish_login(code), Message::LoggedIn)
                                    .abortable();
                            adding.device_task = Some(handle.abort_on_drop());
                            return task;
                        }
                        Err(error) => adding.error = Some(error),
                    }
                }
            }
            Message::BrowserLogin => {
                if let Login::Adding(adding) = &mut self.login {
                    adding.error = None;
                    let login = auth::browser_login(|url| {
                        // 開不起來時，仍可用下面的代碼登入
                        let _ = open::that_detached(url);
                    });
                    let (task, handle) = Task::perform(login, Message::LoggedIn).abortable();
                    adding.browser_task = Some(handle.abort_on_drop());
                    return task;
                }
            }
            Message::LoggedIn(Ok(account)) => self.login = Login::SignedIn(account),
            Message::LoggedIn(Err(error)) => {
                if let Login::Adding(adding) = &mut self.login {
                    adding.error = Some(error);
                }
            }
            Message::CopyCode => {
                if let Login::Adding(adding) = &self.login
                    && let Some((code, _)) = &adding.device
                {
                    return clipboard::write(code.user_code.clone());
                }
            }
            Message::OpenLink => {
                if let Login::Adding(adding) = &self.login
                    && let Some((code, _)) = &adding.device
                    // 只開 https 網址，回應內容不直接交給系統執行
                    && code.verification_uri.starts_with("https://")
                {
                    // 開不起來時，畫面上仍有網址可以手動輸入
                    let _ = open::that_detached(&code.verification_uri);
                }
            }
            Message::CancelLogin => self.login = Login::SignedOut(None),
            Message::Logout => {
                self.login = Login::SignedOut(None);
                return Task::perform(auth::logout(), Message::LoggedOut);
            }
            Message::LoggedOut(Ok(())) => {}
            Message::LoggedOut(Err(error)) => self.login = Login::SignedOut(Some(error)),
            Message::Restored(result) => {
                // 使用者可能已經開始手動登入
                if matches!(self.login, Login::Restoring { .. }) {
                    self.login = match result {
                        Ok(Some(account)) => Login::SignedIn(account),
                        Ok(None) => Login::SignedOut(None),
                        Err(error) => Login::SignedOut(Some(error)),
                    };
                }
            }
            Message::Play => {
                if let Some(instance) = self.selected_instance().cloned() {
                    if instance.twiliscence {
                        return self.sync_pack(instance);
                    }
                    return self.prepare_instance(instance);
                }
            }
            Message::PackSynced(result) => {
                // 取消後才到的結果忽略
                if matches!(self.install, Install::Syncing { .. }) {
                    match result {
                        Ok(instance) => {
                            self.reload();
                            return self.prepare_instance(instance);
                        }
                        Err(error) => self.install = Install::Failed(error),
                    }
                }
            }
            Message::AddTwiliscence => {
                // 版本在第一次啟動時由設定檔決定
                let created = install::data_dir().and_then(|dir| {
                    let mut instance = instances::create(&dir, "Twiliscence", "1.21.4", None)?;
                    instance.twiliscence = true;
                    instances::save(&dir, &instance)?;
                    Ok(instance)
                });
                match created {
                    Ok(instance) => {
                        self.instance = Some(instance.id);
                        self.reload();
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::Planned(Ok(plan)) => match install::client() {
                Ok(client) => {
                    let total = plan.files.len();
                    let (task, handle) = Task::run(
                        install::download_all(client, plan.files),
                        Message::Downloaded,
                    )
                    .abortable();
                    self.install = Install::Downloading {
                        done: 0,
                        total,
                        launch: Box::new(plan.launch),
                        installer: plan.installer,
                        _task: handle.abort_on_drop(),
                    };
                    return task;
                }
                Err(error) => self.install = Install::Failed(error),
            },
            Message::Downloaded(Ok(())) => {
                if let Install::Downloading {
                    done,
                    total,
                    launch,
                    installer,
                    ..
                } = &mut self.install
                {
                    *done += 1;
                    if done == total {
                        let launch = launch.clone();
                        let Some(loader) = installer.take() else {
                            return self.start_game(&launch);
                        };
                        return self.install_loader(*launch, loader);
                    }
                }
            }
            // 第一個錯誤就停止，已下載的檔案保留，重試時跳過
            Message::Planned(Err(error)) | Message::Downloaded(Err(error)) => {
                self.install = Install::Failed(error);
            }
            Message::MemoryPicked(memory) => {
                if let Some(id) = &self.instance
                    && let Some(instance) = self.instances.iter_mut().find(|i| &i.id == id)
                {
                    instance.memory_gb = memory.0;
                    let saved = install::data_dir().and_then(|dir| instances::save(&dir, instance));
                    self.notice = saved.err();
                }
            }
            Message::InstancePicked(id) => {
                self.instance = Some(id);
                self.confirm_delete = false;
            }
            Message::NewInstance => {
                self.new_name = Some(String::new());
                self.selected = None;
                self.new_loader = LoaderChoice(None);
                self.creating = false;
                self.notice = None;
                self.confirm_delete = false;
            }
            Message::NameChanged(name) => self.new_name = Some(name),
            Message::CancelCreate => self.new_name = None,
            Message::LoaderPicked(choice) => self.new_loader = choice,
            Message::CreateInstance => {
                let Some(version) = self.selected.clone() else {
                    return Task::none();
                };
                self.notice = None;
                let LoaderChoice(Some(kind)) = self.new_loader else {
                    self.create_instance(&version, None);
                    return Task::none();
                };
                match install::client() {
                    Ok(client) => {
                        self.creating = true;
                        let lookup = loader::latest(client, kind, version.clone());
                        return Task::perform(lookup, move |loader| Message::LoaderFound {
                            version: version.clone(),
                            loader,
                        });
                    }
                    Err(error) => self.notice = Some(error),
                }
            }
            Message::LoaderInstalled(result) => {
                // 取消後才到的結果忽略
                if matches!(self.install, Install::InstallingLoader { .. }) {
                    match result {
                        Ok(launch) => return self.start_game(&launch),
                        Err(error) => self.install = Install::Failed(error),
                    }
                }
            }
            Message::LoaderFound { version, loader } => {
                // 等待期間按了取消就不建立
                if self.creating && self.new_name.is_some() {
                    self.creating = false;
                    match loader {
                        Ok(loader) => self.create_instance(&version, Some(loader)),
                        Err(error) => self.notice = Some(error),
                    }
                }
            }
            Message::OpenFolder => {
                if let Some(id) = &self.instance {
                    let opened = install::data_dir()
                        .and_then(|dir| instances::game_dir(&dir, id))
                        .and_then(|dir| open::that_detached(dir).map_err(|e| e.to_string()));
                    self.notice = opened.err();
                }
            }
            Message::AskDelete => self.confirm_delete = true,
            Message::CancelDelete => self.confirm_delete = false,
            Message::Delete => {
                self.confirm_delete = false;
                if !self.busy()
                    && let Some(id) = &self.instance
                {
                    let deleted = install::data_dir().and_then(|dir| instances::delete(&dir, id));
                    self.notice = deleted.err();
                    self.reload();
                }
            }
            Message::Game(GameEvent::Line(line)) => {
                self.log.push(line);
                // 只保留最後幾百行，避免記憶體一直增加
                if self.log.len() > LOG_LINES {
                    self.log.remove(0);
                }
            }
            Message::Game(GameEvent::Exited(result)) => {
                self.install = match result {
                    Ok(Some(0)) => Install::Finished("遊戲已關閉".to_owned()),
                    Ok(code) => Install::Failed(match code {
                        Some(code) => format!("遊戲異常結束，結束代碼 {code}"),
                        None => "遊戲被系統中止".to_owned(),
                    }),
                    Err(error) => Install::Failed(error),
                };
            }
            Message::CloseLog => self.log.clear(),
            Message::CancelInstall => self.install = Install::Idle,
        }
        Task::none()
    }

    fn theme(&self) -> Theme {
        theme::resolve(self.settings.theme, self.system_mode)
    }

    fn subscription(&self) -> Subscription<Message> {
        system::theme_changes().map(Message::SystemTheme)
    }

    fn install_loader(&mut self, launch: Launch, loader: Loader) -> Task<Message> {
        match install::client() {
            Ok(client) => {
                let install = loader::install(client, launch, loader);
                let install = async move { install.await.map(Box::new) };
                let (task, handle) = Task::perform(install, Message::LoaderInstalled).abortable();
                self.install = Install::InstallingLoader {
                    _task: handle.abort_on_drop(),
                };
                task
            }
            Err(error) => {
                self.install = Install::Failed(error);
                Task::none()
            }
        }
    }

    fn create_instance(&mut self, version: &str, loader: Option<Loader>) {
        let Some(name) = &self.new_name else {
            return;
        };
        match install::data_dir().and_then(|dir| instances::create(&dir, name, version, loader)) {
            Ok(instance) => {
                self.instance = Some(instance.id);
                self.new_name = None;
                self.reload();
            }
            Err(error) => self.notice = Some(error),
        }
    }

    fn find_version(&self, id: &str) -> Option<Version> {
        let Versions::Loaded(list) = &self.versions else {
            return None;
        };
        list.iter().find(|v| v.id == id).cloned()
    }

    fn selected_instance(&self) -> Option<&Instance> {
        self.instances
            .iter()
            .find(|i| Some(&i.id) == self.instance.as_ref())
    }

    fn busy(&self) -> bool {
        matches!(
            self.install,
            Install::Preparing { .. }
                | Install::Downloading { .. }
                | Install::InstallingLoader { .. }
                | Install::Running
        )
    }

    fn reload(&mut self) {
        match install::data_dir().and_then(|dir| instances::list(&dir)) {
            Ok(list) => self.instances = list,
            Err(error) => self.notice = Some(error),
        }
        if self.selected_instance().is_none() {
            self.instance = self.instances.first().map(|i| i.id.clone());
        }
    }

    fn sync_pack(&mut self, instance: Instance) -> Task<Message> {
        let started = install::client().and_then(|client| Ok((client, install::data_dir()?)));
        match started {
            Ok((client, dir)) => {
                let sync = pack::sync(client, dir, instance);
                let (task, handle) = Task::perform(sync, Message::PackSynced).abortable();
                self.install = Install::Syncing {
                    _task: handle.abort_on_drop(),
                };
                task
            }
            Err(error) => {
                self.install = Install::Failed(error);
                Task::none()
            }
        }
    }

    fn prepare_instance(&mut self, instance: Instance) -> Task<Message> {
        let Some(version) = self.find_version(&instance.version) else {
            self.install = Install::Failed(format!("版本清單裡沒有 {}", instance.version));
            return Task::none();
        };
        match prepare(version, &instance) {
            Ok(task) => {
                let (task, handle) = task.abortable();
                self.install = Install::Preparing {
                    _task: handle.abort_on_drop(),
                };
                self.playing = Some(instance);
                task
            }
            Err(error) => {
                self.install = Install::Failed(error);
                Task::none()
            }
        }
    }

    fn start_game(&mut self, launch: &Launch) -> Task<Message> {
        let Login::SignedIn(account) = &self.login else {
            self.install = Install::Failed("下載完成，請登入後再啟動".to_owned());
            return Task::none();
        };
        let memory = self
            .playing
            .as_ref()
            .map_or(instances::DEFAULT_MEMORY_GB, |i| i.memory_gb);
        let mut launch = launch.clone();
        if let Some(server) = self.playing.as_ref().and_then(|i| i.server.as_deref()) {
            launch.join_server(server);
        }
        match launch::spawn(&launch, account, memory) {
            Ok(child) => {
                self.install = Install::Running;
                self.log.clear();
                Task::run(launch::events(child, account), Message::Game)
            }
            Err(error) => {
                self.install = Install::Failed(error);
                Task::none()
            }
        }
    }
}
