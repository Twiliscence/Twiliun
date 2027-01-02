//! Modrinth 的搜尋和安裝，以及光影、資料包的啟用和停用。

use std::path::PathBuf;

use iced::widget::{
    button, column, container, pick_list, row, scrollable, space, text, text_input,
};
use iced::{Center, Element, Length, Task};
use twiliun_core::content::{Entry, World};
use twiliun_core::modrinth::{
    self, Dependency, Hit, Modrinth, ProjectKind, SearchPage, Target, Version, VersionFile,
};

use crate::jobs::{ImportKind, Job};
use crate::motion::Motion;
use crate::pictures::Size;
use crate::theme::{self, Icon};
use crate::{App, Place, view};

const PAGE: u32 = 10;

#[derive(Default)]
enum Results {
    #[default]
    Empty,
    Loading,
    Loaded(SearchPage),
    Failed(String),
}

/// 離開分頁時留下的搜尋結果，切回來直接顯示
struct Cached {
    kind: ProjectKind,
    query: String,
    offset: u32,
    page: SearchPage,
}

/// 選定版本和它的必要相依
type Found = Option<(Version, Vec<Dependency>)>;

struct Detail {
    hit: Hit,
    /// None 表示還在查
    found: Option<Result<Found, String>>,
    installing: bool,
    done: bool,
}

pub struct State {
    pub kind: ProjectKind,
    query: String,
    offset: u32,
    results: Results,
    /// 正在查下一批，舊的結果先留在畫面上
    searching: bool,
    cache: Vec<Cached>,
    detail: Option<Detail>,
    /// 看已安裝的清單，只有光影和資料包有
    installed: bool,
    /// 資料包要裝進哪個世界
    pub world: Option<String>,
    /// 過期的查詢結果用這個分辨
    request: u64,
    confirm: Option<Entry>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            kind: ProjectKind::Mod,
            query: String::new(),
            offset: 0,
            results: Results::Empty,
            searching: false,
            cache: Vec::new(),
            detail: None,
            installed: false,
            world: None,
            request: 0,
            confirm: None,
        }
    }
}

impl State {
    pub fn set_kind(&mut self, kind: ProjectKind) {
        if self.kind != kind {
            // 查到一半離開的不留，回來重查
            if !self.searching
                && let Results::Loaded(page) = std::mem::take(&mut self.results)
            {
                self.cache.retain(|c| c.kind != self.kind);
                self.cache.push(Cached {
                    kind: self.kind,
                    query: self.query.clone(),
                    offset: self.offset,
                    page,
                });
            }
            self.searching = false;
            self.kind = kind;
            self.offset = 0;
            self.results = Results::Empty;
            if let Some(index) = self
                .cache
                .iter()
                .position(|c| c.kind == kind && c.query == self.query)
            {
                let cached = self.cache.swap_remove(index);
                self.offset = cached.offset;
                self.results = Results::Loaded(cached.page);
            }
            self.detail = None;
            self.installed = false;
            self.confirm = None;
            // 舊分頁還沒回來的查詢結果不要了
            self.request += 1;
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Kind(ProjectKind),
    Installed(bool),
    Query(String),
    Search,
    Clear,
    Page(u32),
    Results(u64, Result<SearchPage, String>),
    Open(Box<Hit>),
    Close,
    Found(u64, Box<Result<Found, String>>),
    Install,
    /// 中間是按下安裝時選的世界
    Downloaded(
        u64,
        Option<World>,
        Result<Vec<(ProjectKind, PathBuf)>, String>,
    ),
    World(String),
    Shader(Option<String>),
    Datapack(Entry),
    AskRemove(Entry),
    Keep,
    Remove(Entry),
}

fn wrap(message: Message) -> crate::Message {
    crate::Message::Browse(message)
}

/// 圖庫最多顯示的張數，代表圖排第一
fn previews(hit: &Hit) -> impl Iterator<Item = &str> {
    let featured = hit.featured_gallery.as_deref();
    featured
        .into_iter()
        .chain(
            hit.gallery
                .iter()
                .map(String::as_str)
                .filter(move |url| Some(*url) != featured),
        )
        .take(6)
}

fn icons(page: &SearchPage) -> Vec<(String, Size)> {
    page.hits
        .iter()
        .filter_map(|hit| Some((hit.icon_url.clone()?, Size::Icon)))
        .collect()
}

/// 下拉選單的項目
#[derive(Debug, Clone, PartialEq)]
pub struct Choice<T>(pub T, pub String);

impl<T> std::fmt::Display for Choice<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

impl App {
    fn target(&self) -> Target {
        Target {
            kind: self.browse.kind,
            game_version: self.version().map(str::to_owned),
            loader: self.loader(),
        }
    }

    /// 模組要有載入器
    fn cannot_browse(&self) -> bool {
        self.browse.kind == ProjectKind::Mod && self.loader().is_none()
    }

    pub fn search_if_empty(&mut self) -> Task<crate::Message> {
        // 詳情開著的時候不重查，search 會把它關掉
        if self.browse.detail.is_some() {
            return Task::none();
        }
        match &self.browse.results {
            Results::Empty => self.search(),
            // 快取的結果，圖可能已經清掉了
            Results::Loaded(page) => {
                let icons = icons(page);
                self.pictures.load(icons)
            }
            _ => Task::none(),
        }
    }

    fn search(&mut self) -> Task<crate::Message> {
        if self.cannot_browse() {
            return Task::none();
        }
        let api = match Modrinth::new() {
            Ok(api) => api,
            Err(error) => {
                self.browse.results = Results::Failed(error);
                return Task::none();
            }
        };
        self.browse.detail = None;
        if !matches!(self.browse.results, Results::Loaded(_)) {
            self.browse.results = Results::Loading;
        }
        self.browse.searching = true;
        self.browse.request += 1;
        let request = self.browse.request;
        let search = api.search(
            self.target(),
            self.browse.query.trim().to_owned(),
            self.browse.offset,
            PAGE,
        );
        Task::perform(search, move |r| wrap(Message::Results(request, r)))
    }

    fn open_detail(&mut self, hit: Hit) -> Task<crate::Message> {
        let api = match Modrinth::new() {
            Ok(api) => api,
            Err(error) => {
                self.error = Some((Place::Content, error));
                return Task::none();
            }
        };
        let (target, project) = (self.target(), hit.project_id.clone());
        let mut pictures: Vec<_> = previews(&hit)
            .map(|url| (url.to_owned(), Size::Gallery))
            .collect();
        pictures.extend(hit.icon_url.clone().map(|url| (url, Size::Icon)));
        let pictures = self.pictures.load(pictures);
        self.animate();
        self.browse.detail = Some(Detail {
            hit,
            found: None,
            installing: false,
            done: false,
        });
        self.browse.request += 1;
        let request = self.browse.request;
        let find = async move {
            let list = api.clone().versions(project, target.clone()).await?;
            let Some(version) = modrinth::pick(&list).cloned() else {
                return Ok(None);
            };
            let dependencies = api.dependencies(version.clone(), target).await?;
            Ok(Some((version, dependencies)))
        };
        let find = Task::perform(find, move |r| wrap(Message::Found(request, Box::new(r))));
        Task::batch([find, pictures])
    }

    /// 已經有的模組檔名，含等待套用的
    fn has_mod(&self, file: &str) -> bool {
        self.content
            .mods
            .iter()
            .any(|m| m.file.eq_ignore_ascii_case(file))
            || self.pending.iter().any(|job| {
                matches!(job, Job::Import { source, .. }
                    if source.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(file)))
            })
    }

    fn start_install(&mut self) -> Task<crate::Message> {
        let kind = self.browse.kind;
        let Some(detail) = &self.browse.detail else {
            return Task::none();
        };
        let Some(Ok(Some((version, dependencies)))) = &detail.found else {
            return Task::none();
        };
        let mut files: Vec<(ProjectKind, VersionFile)> = Vec::new();
        for (index, version) in std::iter::once(version)
            .chain(dependencies.iter().filter_map(|d| d.version.as_ref()))
            .enumerate()
        {
            let Some(file) = version.primary_file() else {
                continue;
            };
            let kind = if file.filename.to_ascii_lowercase().ends_with(".jar") {
                ProjectKind::Mod
            } else {
                kind
            };
            // 相依的模組已經有了就不再下載
            if index > 0 && kind == ProjectKind::Mod && self.has_mod(&file.filename) {
                continue;
            }
            files.push((kind, file.clone()));
        }
        let api = match Modrinth::new() {
            Ok(api) => api,
            Err(error) => {
                self.error = Some((Place::Content, error));
                return Task::none();
            }
        };
        self.error = None;
        if let Some(detail) = &mut self.browse.detail {
            detail.installing = true;
        }
        let (request, data_dir) = (self.browse.request, self.data_dir.clone());
        let world = self.datapack_world();
        let download = async move {
            let mut paths = Vec::new();
            for (kind, file) in files {
                let path = api.clone().download(file, kind, data_dir.clone()).await?;
                paths.push((kind, path));
            }
            Ok(paths)
        };
        Task::perform(download, move |r| {
            wrap(Message::Downloaded(request, world.clone(), r))
        })
    }

    fn downloaded(
        &mut self,
        request: u64,
        world: Option<World>,
        result: Result<Vec<(ProjectKind, PathBuf)>, String>,
    ) -> Task<crate::Message> {
        // 下載期間開始準備遊戲的話，import 會拒絕
        let accepted = !self.game.preparing();
        // 換到別的項目後仍然裝完已經下載的檔案，只有畫面狀態不更新
        if request == self.browse.request
            && let Some(detail) = &mut self.browse.detail
        {
            detail.installing = false;
            detail.done = result.is_ok() && accepted;
        }
        let files = match result {
            Ok(files) => files,
            Err(error) => {
                self.error = Some((Place::Content, error));
                return Task::none();
            }
        };
        let mut tasks = Vec::new();
        for (kind, path) in files {
            let import = match kind {
                ProjectKind::Mod => ImportKind::Mod,
                ProjectKind::ResourcePack => ImportKind::ResourcePack,
                ProjectKind::Shader => ImportKind::Shader,
                ProjectKind::DataPack => match &world {
                    Some(world) => ImportKind::Datapack(world.clone()),
                    None => continue,
                },
            };
            tasks.push(self.import(import, path, true));
        }
        Task::batch(tasks)
    }

    /// 光影和資料包的檔案現在能不能改
    fn installed_lock(&self) -> Option<&'static str> {
        let t = self.t();
        if self.game.preparing() {
            Some(t.locked_while_preparing)
        } else if !self.game.running() {
            None
        } else if self.browse.kind == ProjectKind::DataPack {
            Some(t.locked_while_running)
        } else {
            Some(t.switch_in_game)
        }
    }

    pub fn update_browse(&mut self, message: Message) -> Task<crate::Message> {
        match message {
            Message::Kind(kind) => {
                self.error = None;
                self.browse.set_kind(kind);
                self.animate();
                let reload = self.reload();
                return Task::batch([reload, self.search_if_empty()]);
            }
            Message::Installed(installed) => {
                self.browse.installed = installed;
                self.browse.confirm = None;
                self.error = None;
                self.animate();
                return self.reload();
            }
            Message::Query(query) => self.browse.query = query,
            Message::Search => {
                self.browse.offset = 0;
                return self.search();
            }
            Message::Clear => {
                self.browse.query.clear();
                self.browse.offset = 0;
                return self.search();
            }
            Message::Page(offset) => {
                self.browse.offset = offset;
                return self.search();
            }
            Message::Results(request, result) => {
                if request == self.browse.request {
                    self.browse.searching = false;
                    match result {
                        Ok(page) => {
                            let icons = icons(&page);
                            self.browse.results = Results::Loaded(page);
                            return self.pictures.load(icons);
                        }
                        Err(error) => self.browse.results = Results::Failed(error),
                    }
                }
            }
            Message::Open(hit) => {
                self.error = None;
                return self.open_detail(*hit);
            }
            Message::Close => {
                self.error = None;
                self.browse.detail = None;
                self.animate();
                // 查詢中就離開的話重新搜尋
                return self.search_if_empty();
            }
            Message::Found(request, found) => {
                if request == self.browse.request
                    && let Some(detail) = &mut self.browse.detail
                {
                    detail.found = Some(*found);
                }
            }
            Message::Install => return self.start_install(),
            Message::Downloaded(request, world, result) => {
                return self.downloaded(request, world, result);
            }
            Message::World(name) => {
                self.browse.world = Some(name);
                self.browse.confirm = None;
            }
            Message::Shader(file) => {
                if self.installed_lock().is_none() {
                    return self.run([Job::Shader(file)]);
                }
            }
            Message::Datapack(entry) => {
                if self.installed_lock().is_none()
                    && let Some(world) = self.datapack_world()
                {
                    return self.run([Job::DatapackEnabled(world, entry.file, !entry.enabled)]);
                }
            }
            Message::AskRemove(entry) => self.browse.confirm = Some(entry),
            Message::Keep => self.browse.confirm = None,
            Message::Remove(entry) => {
                self.browse.confirm = None;
                if self.installed_lock().is_none()
                    && let Some(world) = self.datapack_world()
                {
                    return self.run([Job::TrashDatapack(world, entry.file, entry.enabled)]);
                }
            }
        }
        Task::none()
    }

    fn world_picker(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let choice = |w: &World| Choice(w.name.clone(), w.name.clone());
        let worlds: Vec<_> = self
            .content
            .worlds
            .iter()
            .filter(|w| w.enabled)
            .map(choice)
            .collect();
        if worlds.is_empty() {
            return view::warning(t.need_world);
        }
        pick_list(worlds, self.datapack_world().as_ref().map(choice), |c| {
            wrap(Message::World(c.0))
        })
        .placeholder(t.pick_world)
        .style(theme::dropdown)
        .menu_style(theme::dropdown_menu)
        .block()
    }

    pub fn browse_view(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let kinds = [
            (ProjectKind::Mod, Icon::Block, t.mods),
            (ProjectKind::ResourcePack, Icon::Picture, t.resource_packs),
            (ProjectKind::Shader, Icon::Sun, t.shaders),
            (ProjectKind::DataPack, Icon::Stack, t.datapacks),
        ]
        .map(|(kind, icon, label)| {
            let selected = self.browse.kind == kind;
            view::tab(icon, label, selected, wrap(Message::Kind(kind)))
        });
        let mut header = row(kinds).spacing(8).align_y(Center);
        let has_installed = matches!(
            self.browse.kind,
            ProjectKind::Shader | ProjectKind::DataPack
        );
        if has_installed {
            header = header
                .push(space().width(Length::Fill))
                .push(view::tab(
                    Icon::Search,
                    t.find,
                    !self.browse.installed,
                    wrap(Message::Installed(false)),
                ))
                .push(view::tab(
                    Icon::Folder,
                    t.installed,
                    self.browse.installed,
                    wrap(Message::Installed(true)),
                ));
        }

        let mut content = column![header].spacing(12);
        if self.browse.kind == ProjectKind::DataPack {
            content = content.push(self.world_picker());
        }
        if self.browse.kind == ProjectKind::Shader {
            content = content.push(text(t.need_iris).style(theme::muted));
        }
        content = content.push(if has_installed && self.browse.installed {
            self.installed_view()
        } else if self.cannot_browse() {
            view::empty(
                Icon::Alert,
                t.no_loader,
                t.back,
                crate::Message::Open(crate::Screen::Home),
            )
        } else if let Some(detail) = &self.browse.detail {
            self.detail_view(detail)
        } else {
            self.search_view()
        });
        if let Some(error) = self.error_at(Place::Content) {
            content = content.push(error);
        }
        if let Some(bar) = self.restart_bar() {
            content = content.push(bar);
        }
        content.into()
    }

    fn search_view(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let search = row![
            text_input(t.search_placeholder, &self.browse.query)
                .on_input(|q| wrap(Message::Query(q)))
                .on_submit(wrap(Message::Search))
                .padding(8)
                .style(theme::input),
            view::secondary(t.search)
                .on_press(wrap(Message::Search))
                .block(),
        ]
        .spacing(8);

        let body: Element<_> = match &self.browse.results {
            Results::Empty => space().height(Length::Fill).into(),
            Results::Loading => view::center_note(t.searching),
            Results::Failed(error) => column![
                view::error_box(error),
                view::secondary(t.retry)
                    .on_press(wrap(Message::Page(self.browse.offset)))
                    .block(),
            ]
            .spacing(12)
            .height(Length::Fill)
            .into(),
            Results::Loaded(page) if page.hits.is_empty() => view::empty(
                Icon::Block,
                t.no_results,
                t.clear_search,
                wrap(Message::Clear),
            ),
            Results::Loaded(page) => {
                let hits = page.hits.iter().map(|hit| {
                    button(
                        row![
                            self.pictures.view(hit.icon_url.as_deref(), Size::Icon),
                            column![
                                text(&hit.title),
                                text(&hit.description)
                                    .size(theme::TEXT_SMALL)
                                    .style(theme::muted),
                                text((t.byline)(&hit.author, hit.downloads))
                                    .size(theme::TEXT_SMALL)
                                    .style(theme::muted),
                            ]
                            .spacing(4)
                            .width(Length::Fill),
                        ]
                        .spacing(12)
                        .align_y(Center),
                    )
                    .width(Length::Fill)
                    .padding(8)
                    .style(theme::list_item(false))
                    .on_press(wrap(Message::Open(Box::new(hit.clone()))))
                    .smooth()
                });
                let pages = page.total_hits.div_ceil(PAGE).max(1);
                let next = page.offset + PAGE;
                let pager = row![
                    view::secondary(t.previous)
                        .on_press_maybe(
                            (page.offset > 0)
                                .then(|| wrap(Message::Page(page.offset.saturating_sub(PAGE))))
                        )
                        .block(),
                    if self.browse.searching {
                        text(t.searching).style(theme::muted)
                    } else {
                        text((t.page)(page.offset / PAGE + 1, pages)).style(theme::muted)
                    },
                    view::secondary(t.next)
                        .on_press_maybe((next < page.total_hits).then(|| wrap(Message::Page(next))))
                        .block(),
                ]
                .spacing(12)
                .align_y(Center);
                column![
                    scrollable(column(hits).spacing(4).appear())
                        .spacing(4)
                        .style(theme::scroll)
                        .height(Length::Fill),
                    container(pager).center_x(Length::Fill),
                ]
                .spacing(12)
                .into()
            }
        };
        column![search, body]
            .spacing(12)
            .height(Length::Fill)
            .into()
    }

    fn detail_view<'a>(&'a self, detail: &'a Detail) -> Element<'a, crate::Message> {
        let t = self.t();
        let title = column![
            text(&detail.hit.title).size(theme::TEXT_TITLE),
            text((t.byline)(&detail.hit.author, detail.hit.downloads)).style(theme::muted),
        ]
        .spacing(4);
        let mut content = column![
            row![
                self.pictures
                    .view(detail.hit.icon_url.as_deref(), Size::Icon),
                title
            ]
            .spacing(12)
            .align_y(Center),
            text(&detail.hit.description),
        ]
        .spacing(12);
        let gallery: Vec<_> = previews(&detail.hit)
            .map(|url| self.pictures.view(Some(url), Size::Gallery))
            .collect();
        if !gallery.is_empty() {
            content = content.push(
                scrollable(row(gallery).spacing(12))
                    .direction(scrollable::Direction::Horizontal(
                        scrollable::Scrollbar::new(),
                    ))
                    .spacing(4)
                    .style(theme::scroll)
                    .width(Length::Fill),
            );
        }

        let mut ready = false;
        match &detail.found {
            None => content = content.push(text(t.loading).style(theme::muted)),
            Some(Err(error)) => content = content.push(view::error_box(error)),
            Some(Ok(None)) => content = content.push(view::warning(t.no_compatible)),
            Some(Ok(Some((version, dependencies)))) => {
                ready = true;
                content = content.push(
                    text(format!(
                        "{} ({})",
                        version.version_number,
                        version.loaders.join(", ")
                    ))
                    .style(theme::muted),
                );
                if dependencies.is_empty() {
                    content = content.push(text(t.no_dependencies).style(theme::muted));
                } else {
                    content = content.push(text(t.dependencies));
                    for dependency in dependencies {
                        let file = dependency.version.as_ref().and_then(Version::primary_file);
                        let status = match file {
                            None => t.manual_dependency.to_owned(),
                            Some(file) if self.has_mod(&file.filename) => {
                                t.already_installed.to_owned()
                            }
                            Some(file) => file.filename.clone(),
                        };
                        content = content.push(
                            container(
                                row![
                                    text(&dependency.title).width(Length::Fill),
                                    text(status).style(theme::muted)
                                ]
                                .spacing(12),
                            )
                            .padding(8)
                            .style(theme::slot),
                        );
                    }
                }
            }
        }

        let kind = self.browse.kind;
        let blocked = if self.game.preparing() {
            Some(t.locked_while_preparing)
        } else if kind == ProjectKind::DataPack && self.game.running() {
            Some(t.locked_while_running)
        } else {
            None
        };
        if let Some(blocked) = blocked {
            content = content.push(view::warning(blocked));
        }
        let can_install = ready
            && blocked.is_none()
            && !detail.installing
            && !detail.done
            && (kind != ProjectKind::DataPack || self.datapack_world().is_some());
        let label = if detail.installing {
            t.installing
        } else if detail.done {
            t.installed_done
        } else {
            t.install
        };
        let actions = row![
            button(label)
                .padding([8, 24])
                .style(theme::primary_button)
                .on_press_maybe(can_install.then(|| wrap(Message::Install)))
                .block(),
            view::secondary(t.back)
                .on_press(wrap(Message::Close))
                .block(),
        ]
        .spacing(12)
        .align_y(Center);

        column![
            scrollable(content)
                .spacing(4)
                .style(theme::scroll)
                .height(Length::Fill),
            actions
        ]
        .spacing(12)
        .into()
    }

    fn installed_view(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let shader = self.browse.kind == ProjectKind::Shader;
        if !self.content.loaded {
            return view::center_note(t.loading);
        }
        let entries = if shader {
            self.content.shaders.as_slice()
        } else {
            self.datapacks()
        };
        if entries.is_empty() {
            if !shader && self.datapack_world().is_none() {
                return space().height(Length::Fill).into();
            }
            let sentence = if shader { t.no_shaders } else { t.no_datapacks };
            return view::empty(
                Icon::Block,
                sentence,
                t.find,
                wrap(Message::Installed(false)),
            );
        }
        let lock = self.installed_lock();
        let free = lock.is_none() && !self.working;
        let rows = entries.iter().map(|entry| {
            let mut line = row![text(&entry.file).width(Length::Fill)]
                .spacing(8)
                .align_y(Center);
            if self.browse.confirm.as_ref() == Some(entry) {
                line = line
                    .push(
                        button(t.remove)
                            .style(theme::danger_button)
                            .on_press(wrap(Message::Remove(entry.clone())))
                            .block(),
                    )
                    .push(
                        view::secondary(t.keep)
                            .on_press(wrap(Message::Keep))
                            .block(),
                    );
            } else {
                let toggle = if shader {
                    Message::Shader((!entry.enabled).then(|| entry.file.clone()))
                } else {
                    Message::Datapack(entry.clone())
                };
                line = line.push(
                    view::secondary(if entry.enabled { t.disable } else { t.enable })
                        .on_press_maybe(free.then(|| wrap(toggle)))
                        .block(),
                );
                if !shader {
                    line = line.push(view::tip(
                        view::icon_button(Icon::Trash)
                            .on_press_maybe(free.then(|| wrap(Message::AskRemove(entry.clone()))))
                            .block(),
                        t.remove,
                    ));
                }
            }
            container(line)
                .padding(8)
                .style(if entry.enabled {
                    theme::panel
                } else {
                    theme::well
                })
                .into()
        });
        let mut content = column![].spacing(12);
        if let Some(lock) = lock {
            content = content.push(view::warning(lock));
        }
        content
            .push(
                scrollable(column(rows).spacing(8))
                    .spacing(4)
                    .style(theme::scroll)
                    .height(Length::Fill),
            )
            .into()
    }
}
