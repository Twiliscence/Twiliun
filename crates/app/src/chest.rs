//! 配置頁：左邊的紫水晶是啟用中的配置，右邊的倉庫放下載過的東西。拖過去裝上，拖回來拆下。

use std::collections::BTreeSet;

use iced::widget::{
    column, container, mouse_area, pick_list, pin, row, scrollable, space, stack, text, text_input,
    tooltip,
};
use iced::{Center, Color, Element, Length, Point, Subscription, Task, event, mouse};
use twiliun_core::instances::{self, Instance};
use twiliun_core::loader::{self, Kind, Loader};
use twiliun_core::modrinth::ProjectKind;
use twiliun_core::modules::{self, Modules, Sockets};
use twiliun_core::{install, versions};

use crate::jobs::{self, Job};
use crate::motion::Motion;
use crate::phone::{self, Key, Part, Tab};
use crate::pictures;
use crate::theme::{self, Icon};
use crate::{App, Place, Screen, blocking, view};

/// 一格的邊長
const SLOT: f32 = 80.0;

/// 倉庫的分類
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Versions,
    Modules,
    Content(Tab),
}

/// 方塊的邊長，紋理放大五倍
const BLOCK: f32 = 80.0;

/// 水晶上每一格收什麼
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Socket {
    Version,
    Loader,
    Part(Tab),
}

/// 水晶的形狀，一列一列由上往下。空白是沒有方塊
const SHAPE: [&str; 7] = [
    "   V   ", "  MLM  ", " MMMMM ", "MMMMMMM", " MMMMM ", "  RSR  ", "  WWW  ",
];

fn socket_of(code: char) -> Option<Socket> {
    Some(match code {
        'V' => Socket::Version,
        'L' => Socket::Loader,
        'M' => Socket::Part(Tab::Mods),
        'R' => Socket::Part(Tab::ResourcePacks),
        'S' => Socket::Part(Tab::Shaders),
        'W' => Socket::Part(Tab::Worlds),
        _ => return None,
    })
}

fn accepts(socket: Socket, item: &Item) -> bool {
    match (socket, item) {
        (Socket::Part(tab), Item::Part(from, _)) => tab == *from,
        (Socket::Part(tab), Item::Module(_)) => tab == Tab::Mods,
        (Socket::Version, Item::Server | Item::Version(_)) => true,
        (Socket::Loader, Item::Server | Item::Version(_) | Item::New(_)) => true,
        _ => false,
    }
}

/// 有記住位置的放回原格，其他照順序補空格。放不下的留在倉庫
fn arrange(names: &[String], saved: &[Option<usize>], size: usize) -> Vec<Option<usize>> {
    let mut cells = vec![None; size];
    let mut rest = Vec::new();
    for (index, _) in names.iter().enumerate() {
        match saved[index] {
            Some(at) if at < size && cells[at].is_none() => cells[at] = Some(index),
            _ => rest.push(index),
        }
    }
    let mut rest = rest.into_iter();
    for cell in cells.iter_mut().filter(|c| c.is_none()) {
        *cell = rest.next();
    }
    cells
}

fn socket_key(tab: Tab, name: &str) -> String {
    format!("{tab:?}/{name}")
}

/// 可以拿起來拖的東西
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Part(Tab, Key),
    Server,
    /// 還沒建立的載入器，拖上去才建立
    New(Option<Kind>),
    /// 下載過的版本和載入器，值是實例代號
    Version(String),
    Module(String),
}

#[derive(Default)]
pub struct State {
    /// 版本清單，新的在前
    versions: Vec<String>,
    /// 點選了版本、還沒選載入器
    picked: Option<String>,
    /// 正在查載入器版本
    switching: Option<Option<Kind>>,
    modules: Modules,
    editing: Option<String>,
    name: String,
    filter: Filter,
    /// 建立過的版本
    installed: Vec<Instance>,
    /// 按住的東西，第二欄是不是從水晶上拿的
    drag: Option<(Item, bool)>,
    /// 游標在哪一格上
    over: Option<(Item, bool)>,
    /// 游標在哪一邊，true 是水晶
    side: Option<bool>,
    /// 游標在哪個模塊上，空字串是「新增」格
    module: Option<String>,
    trash: bool,
    sockets: Sockets,
    /// 游標在水晶的哪一格，數字是同類型裡的第幾個
    target: Option<(Socket, usize)>,
    /// 拖曳中的游標位置
    cursor: Option<Point>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Versions(Result<Vec<String>, String>),
    Pick(String),
    Resolved(String, Result<Option<Loader>, String>),
    Filter(Filter),
    Press(Item, bool),
    Enter(Item, bool),
    Exit(Item, bool),
    Side(bool),
    Leave(bool),
    OverModule(String),
    LeaveModule(String),
    OverTrash(bool),
    Cursor(Point),
    Target(Socket, usize),
    Untarget(Socket, usize),
    NewModule,
    Edit(Option<String>),
    Name(String),
    Rename,
    DeleteModule(String),
}

fn wrap(message: Message) -> crate::Message {
    crate::Message::Chest(message)
}

/// 一格嵌槽。`lit` 是裝在水晶上或選取中。
fn slot<'a>(
    art: Element<'a, crate::Message>,
    label: String,
    full: String,
    lit: bool,
    message: Option<crate::Message>,
) -> Element<'a, crate::Message> {
    let face = column![
        art,
        text(label)
            .size(theme::TEXT_SMALL)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(4)
    .align_x(Center);
    let cell = container(face)
        .center_x(SLOT)
        .center_y(SLOT)
        .clip(true)
        .style(theme::socket(lit));
    let cell: Element<_> = if lit {
        cell.into()
    } else {
        cell.outline(false)
    };
    let cell: Element<_> = match message {
        Some(message) => mouse_area(cell)
            .on_press(message)
            .interaction(mouse::Interaction::Pointer)
            .smooth(),
        None => cell,
    };
    tooltip(
        cell,
        container(text(full)).padding([4, 8]).style(theme::slot),
        tooltip::Position::Bottom,
    )
    .into()
}

fn art<'a>(icon: Icon) -> Element<'a, crate::Message> {
    theme::icon(icon, 40.0, theme::ink)
}

fn kind_art<'a>(kind: Option<Kind>) -> Element<'a, crate::Message> {
    kind.map_or_else(pictures::cube, |kind| pictures::loader(kind, 48))
}

fn tab_icon(tab: Tab) -> Icon {
    match tab {
        Tab::Mods => Icon::Block,
        Tab::ResourcePacks => Icon::Picture,
        Tab::Shaders => Icon::Sun,
        Tab::Worlds => Icon::Globe,
    }
}

/// 格子裡放不下的名稱
fn short(name: &str) -> String {
    let name = name.trim_end_matches(".jar").trim_end_matches(".zip");
    let mut chars = name.chars();
    let head: String = chars.by_ref().take(8).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

impl App {
    pub fn open_chest(&mut self) -> Task<crate::Message> {
        self.chest.drag = None;
        self.chest.over = None;
        self.chest.side = None;
        self.chest.module = None;
        self.chest.trash = false;
        self.chest.target = None;
        self.chest.editing = None;
        self.chest.picked = None;
        self.phone.confirm = None;
        self.load_modules();
        self.load_installed();
        if !self.chest.versions.is_empty() {
            return Task::none();
        }
        Task::perform(
            async {
                let manifest = versions::fetch_manifest()
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(manifest
                    .versions
                    .into_iter()
                    .filter(|v| v.is_release())
                    .map(|v| v.id)
                    .collect())
            },
            |result| wrap(Message::Versions(result)),
        )
    }

    fn load_installed(&mut self) {
        match instances::list(&self.data_dir) {
            Ok(mut list) => {
                list.retain(|i| !i.twiliscence);
                self.chest.installed = list;
            }
            Err(error) => self.error = Some((Place::Content, error)),
        }
    }

    fn load_modules(&mut self) {
        self.chest.sockets = self
            .game_dir()
            .map(|dir| modules::load_sockets(&dir))
            .unwrap_or_default();
        match self.game_dir().and_then(|dir| modules::load(&dir)) {
            Ok(modules) => self.chest.modules = modules,
            Err(error) => {
                self.chest.modules = Modules::new();
                self.error = Some((Place::Content, error));
            }
        }
    }

    /// 記住零件放在哪一格，原本占著那格的改回照順序排
    fn place(&mut self, tab: Tab, name: &str, at: usize) {
        let prefix = socket_key(tab, "");
        self.chest
            .sockets
            .retain(|key, index| !(key.starts_with(&prefix) && *index == at));
        self.chest.sockets.insert(socket_key(tab, name), at);
        let saved = self
            .game_dir()
            .and_then(|dir| modules::save_sockets(&dir, &self.chest.sockets));
        if let Err(error) = saved {
            self.error = Some((Place::Content, error));
        }
    }

    fn save_modules(&mut self) {
        let saved = self
            .game_dir()
            .and_then(|dir| modules::save(&dir, &self.chest.modules));
        if let Err(error) = saved {
            self.error = Some((Place::Content, error));
        }
    }

    /// 換到另一個遊戲資料夾。每個版本和載入器各有自己的模組和世界。
    fn switch_instance(&mut self, instance: Instance) -> Task<crate::Message> {
        self.settings.instance = (!instance.twiliscence).then(|| instance.id.clone());
        self.instance = Some(instance);
        self.save_settings();
        self.pending.clear();
        self.content = crate::Content::default();
        self.load_modules();
        self.load_installed();
        Task::batch([self.reload(), self.measure_disk()])
    }

    /// 同版本、同載入器的資料夾
    fn existing(&self, version: &str, kind: Option<Kind>) -> Result<Option<Instance>, String> {
        Ok(instances::list(&self.data_dir)?.into_iter().find(|i| {
            !i.twiliscence && i.version == version && i.loader.as_ref().map(Loader::kind) == kind
        }))
    }

    /// 已經有就沿用，沒有才建立
    fn instance_for(&self, version: &str, loader: Option<Loader>) -> Result<Instance, String> {
        let kind = loader.as_ref().map(Loader::kind);
        let mut instance = match self.existing(version, kind)? {
            Some(instance) => instance,
            None => {
                let name = match kind {
                    Some(kind) => format!("{version} {kind}"),
                    None => version.to_owned(),
                };
                let mut instance = instances::create(&self.data_dir, &name, version, loader)?;
                if let Some(current) = &self.instance {
                    instance.memory_gb = current.memory_gb;
                    instance.limits = current.limits;
                    instance.disk_warning_mb = current.disk_warning_mb;
                }
                instance
            }
        };
        instance.server = Some(self.server().to_owned());
        instances::save(&self.data_dir, &instance)?;
        Ok(instance)
    }

    /// 一整組啟用或停用，伺服器必要模組不動
    fn toggle_module(&mut self, name: &str) -> Task<crate::Message> {
        let Some(files) = self.chest.modules.get(name).cloned() else {
            return Task::none();
        };
        if self.lock_of(Tab::Mods).is_some() || self.working {
            return Task::none();
        }
        let members = self.members(&files);
        let on = !members.iter().all(|part| part.key.on);
        let changes = members.into_iter().filter(|part| part.key.on != on);
        self.error = None;
        if self.game.running() {
            for part in changes {
                jobs::queue_toggle(&mut self.pending, &part.key.name, on);
            }
            return Task::none();
        }
        let list: Vec<Job> = changes
            .map(|part| Job::ModEnabled(part.key.name, on))
            .collect();
        self.run(list)
    }

    /// 模塊裡目前還在、可以切換的模組
    fn members(&self, files: &BTreeSet<String>) -> Vec<Part> {
        self.parts_of(Tab::Mods)
            .into_iter()
            .filter(|p| !p.locked && !p.importing && files.contains(&p.key.name))
            .collect()
    }

    fn new_module(&mut self, first: Option<String>) {
        let base = self.t().module;
        let name = (1..)
            .map(|n| format!("{base} {n}"))
            .find(|n| !self.chest.modules.contains_key(n))
            .unwrap_or_default();
        self.chest
            .modules
            .insert(name.clone(), first.into_iter().collect());
        self.chest.name.clone_from(&name);
        self.chest.editing = Some(name);
        self.save_modules();
    }

    /// 放開滑鼠：丟到同類型的格子才裝上，拖回倉庫是拆下
    pub fn chest_release(&mut self) -> Task<crate::Message> {
        let Some((item, from_crystal)) = self.chest.drag.take() else {
            return Task::none();
        };
        if self.screen != Screen::Chest {
            return Task::none();
        }
        self.chest.cursor = None;
        let target = self
            .chest
            .target
            .take()
            .filter(|(socket, _)| accepts(*socket, &item));
        let back = from_crystal && self.chest.side == Some(false);
        if let Item::Part(tab, key) = &item {
            self.phone.tab = *tab;
            if self.chest.trash {
                return self.update_phone(phone::Message::AskRemove(key.clone()));
            }
            if *tab == Tab::Mods
                && let Some(name) = self.chest.module.clone()
            {
                match self.chest.modules.get_mut(&name) {
                    Some(files) => {
                        files.insert(key.name.clone());
                        self.save_modules();
                    }
                    None => self.new_module(Some(key.name.clone())),
                }
                return Task::none();
            }
        }
        if let Item::Part(tab, key) = &item
            && let Some((_, at)) = target
        {
            self.place(*tab, &key.name, at);
        }
        if !(back || target.is_some()) {
            return Task::none();
        }
        match item {
            // 只有狀態真的要變才切換
            Item::Part(_, key) if key.on == back => self.toggle(key),
            Item::Part(..) => Task::none(),
            Item::Module(name) => self.toggle_module(&name),
            _ if back => Task::none(),
            Item::New(kind) => self.choose_loader(kind),
            Item::Server => self.use_server(),
            Item::Version(id) => {
                let found = self.chest.installed.iter().find(|i| i.id == id).cloned();
                match found {
                    Some(instance) if self.game.idle() && !self.working => {
                        self.chest.picked = None;
                        self.switch_instance(instance)
                    }
                    _ => Task::none(),
                }
            }
        }
    }

    fn choose_loader(&mut self, kind: Option<Kind>) -> Task<crate::Message> {
        let Some(version) = self
            .chest
            .picked
            .clone()
            .or_else(|| self.version().map(str::to_owned))
        else {
            return Task::none();
        };
        if !self.game.idle() || self.working || self.chest.switching.is_some() {
            return Task::none();
        }
        self.error = None;
        // 只有新建資料夾時才要上網查載入器版本
        match self.existing(&version, kind) {
            Ok(Some(found)) => {
                match self.instance_for(&version, found.loader) {
                    Ok(instance) => return self.switch_instance(instance),
                    Err(error) => self.error = Some((Place::Content, error)),
                }
                return Task::none();
            }
            Ok(None) => {}
            Err(error) => {
                self.error = Some((Place::Content, error));
                return Task::none();
            }
        }
        self.chest.switching = Some(kind);
        let game = version.clone();
        Task::perform(
            async move {
                match kind {
                    Some(kind) => {
                        let client = install::client()?;
                        loader::latest(client, kind, game).await.map(Some)
                    }
                    None => blocking(|| Ok(None)).await,
                }
            },
            move |result| wrap(Message::Resolved(version.clone(), result)),
        )
    }

    /// 拖曳中才追蹤游標
    pub fn drag_cursor(&self) -> Subscription<crate::Message> {
        if self.chest.drag.is_none() {
            return Subscription::none();
        }
        event::listen_with(|event, _, _| match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                Some(wrap(Message::Cursor(position)))
            }
            _ => None,
        })
    }

    /// 跟著游標走的圖示
    pub fn drag_ghost(&self) -> Option<Element<'_, crate::Message>> {
        let (item, _) = self.chest.drag.as_ref()?;
        let at = self.chest.cursor?;
        let picture = match item {
            Item::Part(tab, _) => art(tab_icon(*tab)),
            Item::Server => pictures::emblem(),
            Item::New(kind) => kind_art(*kind),
            Item::Version(id) => kind_art(
                self.chest
                    .installed
                    .iter()
                    .find(|i| &i.id == id)
                    .and_then(|i| i.loader.as_ref().map(Loader::kind)),
            ),
            Item::Module(_) => art(Icon::Stack),
        };
        let face = container(picture)
            .center_x(SLOT)
            .center_y(SLOT)
            .style(theme::socket(true));
        // 放在游標右下，才不會擋住底下的放置區
        Some(pin(face).x(at.x + 8.0).y(at.y + 8.0).into())
    }

    fn use_server(&mut self) -> Task<crate::Message> {
        if !self.game.idle() || self.working {
            return Task::none();
        }
        self.chest.picked = None;
        match instances::twiliscence(&self.data_dir) {
            Ok(instance) => self.switch_instance(instance),
            Err(error) => {
                self.error = Some((Place::Content, error));
                Task::none()
            }
        }
    }

    pub fn update_chest(&mut self, message: Message) -> Task<crate::Message> {
        match message {
            Message::Versions(Ok(list)) => self.chest.versions = list,
            Message::Versions(Err(error)) => self.error = Some((Place::Content, error)),
            Message::Pick(version) => self.chest.picked = Some(version),
            Message::Resolved(version, result) => {
                self.chest.switching = None;
                if !self.game.idle() || self.working {
                    return Task::none();
                }
                match result.and_then(|loader| self.instance_for(&version, loader)) {
                    Ok(instance) => return self.switch_instance(instance),
                    Err(error) => self.error = Some((Place::Content, error)),
                }
            }
            Message::Filter(filter) => self.chest.filter = filter,
            Message::Press(item, crystal) => {
                // 編輯模塊時，點模組是加入或拿掉
                if let Item::Part(Tab::Mods, key) = &item
                    && let Some(files) = self
                        .chest
                        .editing
                        .as_ref()
                        .and_then(|name| self.chest.modules.get_mut(name))
                {
                    if !files.remove(&key.name) {
                        files.insert(key.name.clone());
                    }
                    self.save_modules();
                } else {
                    self.chest.drag = Some((item, crystal));
                }
            }
            Message::Enter(item, crystal) => self.chest.over = Some((item, crystal)),
            Message::Exit(item, crystal) => {
                if self.chest.over == Some((item, crystal)) {
                    self.chest.over = None;
                }
            }
            Message::Side(crystal) => self.chest.side = Some(crystal),
            Message::Leave(crystal) => {
                if self.chest.side == Some(crystal) {
                    self.chest.side = None;
                }
            }
            Message::OverModule(name) => self.chest.module = Some(name),
            Message::LeaveModule(name) => {
                if self.chest.module.as_ref() == Some(&name) {
                    self.chest.module = None;
                }
            }
            Message::OverTrash(over) => self.chest.trash = over,
            Message::Cursor(at) => self.chest.cursor = Some(at),
            Message::Target(socket, at) => self.chest.target = Some((socket, at)),
            Message::Untarget(socket, at) => {
                if self.chest.target == Some((socket, at)) {
                    self.chest.target = None;
                }
            }
            Message::NewModule => self.new_module(None),
            Message::Edit(name) => {
                self.chest.name = name.clone().unwrap_or_default();
                self.chest.editing = name;
            }
            Message::Name(name) => self.chest.name = name,
            Message::Rename => {
                let new = self.chest.name.trim().to_owned();
                if let Some(old) = self.chest.editing.clone()
                    && !new.is_empty()
                    && !self.chest.modules.contains_key(&new)
                    && let Some(files) = self.chest.modules.remove(&old)
                {
                    self.chest.modules.insert(new.clone(), files);
                    self.chest.editing = Some(new);
                    self.save_modules();
                }
                self.chest.editing = None;
            }
            Message::DeleteModule(name) => {
                self.chest.modules.remove(&name);
                self.chest.editing = None;
                self.save_modules();
            }
        }
        Task::none()
    }

    /// 可以拖的一格
    fn item<'a>(
        &self,
        item: Item,
        on_crystal: bool,
        art: Element<'a, crate::Message>,
        label: &str,
        full: String,
        lit: bool,
    ) -> Element<'a, crate::Message> {
        let cell = slot(art, short(label), full, lit, None);
        let mut area = mouse_area(cell)
            .on_press(wrap(Message::Press(item.clone(), on_crystal)))
            .on_enter(wrap(Message::Enter(item.clone(), on_crystal)))
            .on_exit(wrap(Message::Exit(item.clone(), on_crystal)))
            .interaction(if self.chest.drag.is_some() {
                mouse::Interaction::Grabbing
            } else {
                mouse::Interaction::Grab
            });
        if let Item::Part(Tab::ResourcePacks, key) = &item
            && on_crystal
        {
            area = area.on_right_press(crate::Message::Phone(phone::Message::Raise(
                key.name.clone(),
            )));
        }
        area.smooth()
    }

    /// 倉庫裡的一類零件
    fn part_cells(&self, tab: Tab) -> Vec<Element<'_, crate::Message>> {
        let members = self
            .chest
            .editing
            .as_ref()
            .filter(|_| tab == Tab::Mods)
            .and_then(|name| self.chest.modules.get(name));
        self.parts_of(tab)
            .into_iter()
            .map(|part| {
                // 編輯中亮的是模塊成員，平常亮的是啟用中
                let lit = members.map_or(part.key.on, |files| files.contains(&part.key.name));
                let icon = art(if part.locked {
                    Icon::Lock
                } else {
                    tab_icon(tab)
                });
                let full = self.describe(&part);
                if part.importing {
                    let cancel = crate::Message::Phone(phone::Message::CancelImport(part.key.name));
                    slot(icon, short(&part.title), full, lit, Some(cancel))
                } else if part.locked {
                    slot(icon, short(&part.title), full, lit, None)
                } else {
                    let item = Item::Part(tab, part.key);
                    self.item(item, false, icon, &part.title, full, lit)
                }
            })
            .collect()
    }

    fn describe(&self, part: &Part) -> String {
        let t = self.t();
        let note = if part.importing {
            Some(t.cancel)
        } else if part.locked {
            Some(t.required)
        } else if part.waiting {
            Some(t.waiting)
        } else {
            None
        };
        match note {
            Some(note) => format!("{}\n{note}", part.title),
            None => part.title.clone(),
        }
    }

    /// 水晶上的一塊。空的是暗紫色，拖曳中收得下的格子會亮起來
    fn block<'a>(
        &'a self,
        socket: Socket,
        at: usize,
        face: Option<(Item, Element<'a, crate::Message>, String)>,
        full: String,
    ) -> Element<'a, crate::Message> {
        let dragged = self.chest.drag.as_ref().map(|(item, _)| item);
        let welcomes = dragged.is_some_and(|item| accepts(socket, item));
        let hovered = welcomes && self.chest.target == Some((socket, at));
        let filled = face.is_some();
        let hint = match socket {
            Socket::Version => Icon::Block,
            Socket::Loader => Icon::Gear,
            Socket::Part(tab) => tab_icon(tab),
        };
        let (item, picture, label) = match face {
            Some((item, picture, label)) => (Some(item), picture, label),
            None => (
                None,
                theme::icon(hint, 24.0, theme::ink_faint),
                String::new(),
            ),
        };
        let mut content = column![picture].spacing(2).align_x(Center);
        if !label.is_empty() {
            content = content.push(
                text(short(&label))
                    .size(theme::TEXT_SMALL)
                    .color(Color::WHITE)
                    .wrapping(text::Wrapping::None),
            );
        }
        let cell = stack![
            pictures::block(filled || welcomes, BLOCK),
            container(content)
                .center_x(BLOCK)
                .center_y(BLOCK)
                .clip(true),
        ];
        let cell: Element<_> = if hovered {
            container(cell).style(theme::socket_target).into()
        } else {
            cell.into()
        };
        let mut area = mouse_area(cell)
            .on_enter(wrap(Message::Target(socket, at)))
            .on_exit(wrap(Message::Untarget(socket, at)));
        if let Some(item) = item {
            if let Item::Part(Tab::ResourcePacks, key) = &item {
                area = area.on_right_press(crate::Message::Phone(phone::Message::Raise(
                    key.name.clone(),
                )));
            }
            area = area
                .on_press(wrap(Message::Press(item, true)))
                .interaction(mouse::Interaction::Grab);
        }
        tooltip(
            area,
            container(text(full)).padding([4, 8]).style(theme::slot),
            tooltip::Position::Bottom,
        )
        .into()
    }

    /// 版本和載入器那兩塊
    fn core_block(&self, socket: Socket) -> Element<'_, crate::Message> {
        let t = self.t();
        let version = self.version().unwrap_or_default().to_owned();
        let server = self.instance.as_ref().is_some_and(|i| i.twiliscence);
        let item = if server {
            Item::Server
        } else {
            Item::Version(
                self.instance
                    .as_ref()
                    .map(|i| i.id.clone())
                    .unwrap_or_default(),
            )
        };
        let (picture, label) = if socket == Socket::Version {
            let picture = if server {
                pictures::emblem()
            } else {
                pictures::cube()
            };
            (picture, version)
        } else {
            let loader = self.loader();
            let name = loader.map_or_else(|| t.vanilla.to_owned(), |k| k.to_string());
            (kind_art(loader), name)
        };
        let full = label.clone();
        self.block(socket, 0, Some((item, picture, label)), full)
    }

    fn crystal_panel(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        // 每一類的啟用中零件，排到它們的格子裡
        let mut groups = [Tab::Mods, Tab::ResourcePacks, Tab::Shaders, Tab::Worlds].map(|tab| {
            let size = SHAPE
                .iter()
                .flat_map(|row| row.chars())
                .filter(|&c| socket_of(c) == Some(Socket::Part(tab)))
                .count();
            let mut parts: Vec<Option<Part>> = if self.content.loaded {
                self.parts_of(tab)
                    .into_iter()
                    .filter(|p| p.key.on)
                    .map(Some)
                    .collect()
            } else {
                Vec::new()
            };
            let names: Vec<String> = parts.iter().flatten().map(|p| p.key.name.clone()).collect();
            let saved: Vec<Option<usize>> = names
                .iter()
                .map(|n| self.chest.sockets.get(&socket_key(tab, n)).copied())
                .collect();
            let cells: Vec<Option<Part>> = arrange(&names, &saved, size)
                .into_iter()
                .map(|index| index.and_then(|i| parts[i].take()))
                .collect();
            let hidden = parts.iter().flatten().count();
            (tab, cells.into_iter().enumerate(), hidden)
        });

        let mut shape = column![].spacing(4).align_x(Center);
        for line in SHAPE {
            let mut blocks = row![].spacing(4);
            for code in line.chars() {
                let block = match socket_of(code) {
                    None => space().width(BLOCK).height(BLOCK).into(),
                    Some(Socket::Part(tab)) => {
                        let next = groups
                            .iter_mut()
                            .find(|g| g.0 == tab)
                            .and_then(|g| g.1.next());
                        let (at, part) = next.unwrap_or((0, None));
                        let name = match tab {
                            Tab::Mods => t.mods,
                            Tab::ResourcePacks => t.resource_packs,
                            Tab::Shaders => t.shaders,
                            Tab::Worlds => t.worlds,
                        };
                        match part {
                            Some(part) => {
                                let full = self.describe(&part);
                                let icon = art(if part.locked {
                                    Icon::Lock
                                } else {
                                    tab_icon(tab)
                                });
                                let face = (!part.locked && !part.importing)
                                    .then_some(Item::Part(tab, part.key));
                                match face {
                                    Some(item) => self.block(
                                        Socket::Part(tab),
                                        at,
                                        Some((item, icon, part.title)),
                                        full,
                                    ),
                                    None => stack![
                                        pictures::block(true, BLOCK),
                                        container(icon).center_x(BLOCK).center_y(BLOCK),
                                    ]
                                    .into(),
                                }
                            }
                            None => self.block(Socket::Part(tab), at, None, name.to_owned()),
                        }
                    }
                    Some(socket) => self.core_block(socket),
                };
                blocks = blocks.push(block);
            }
            shape = shape.push(blocks);
        }
        let hidden: usize = groups.iter().map(|g| g.2).sum();
        if hidden > 0 {
            shape = shape.push(text(format!("+{hidden}")).style(theme::muted));
        }

        let panel = container(
            scrollable(container(shape).center_x(Length::Fill))
                .spacing(0)
                .style(theme::scroll)
                .height(Length::Fill),
        )
        .width(Length::FillPortion(11))
        .height(Length::Fill)
        .center_y(Length::Fill);
        mouse_area(panel)
            .on_enter(wrap(Message::Side(true)))
            .on_exit(wrap(Message::Leave(true)))
            .into()
    }

    /// 下載過的版本，加上建立新版本的那一列
    fn version_shelf(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let current = self
            .instance
            .as_ref()
            .map(|i| (i.id.as_str(), i.twiliscence));
        let on_server = current.is_some_and(|(_, server)| server);
        let mut owned = vec![self.item(
            Item::Server,
            false,
            pictures::emblem(),
            t.server_version,
            self.server().to_owned(),
            on_server,
        )];
        for instance in &self.chest.installed {
            let kind = instance.loader.as_ref().map(Loader::kind);
            let lit = current.is_some_and(|(id, server)| !server && id == instance.id);
            owned.push(self.item(
                Item::Version(instance.id.clone()),
                false,
                kind_art(kind),
                &instance.version,
                instance.name.clone(),
                lit,
            ));
        }

        let picked = self
            .chest
            .picked
            .clone()
            .or_else(|| self.version().map(str::to_owned))
            .unwrap_or_default();
        let free = self.game.idle() && !self.working && self.chest.switching.is_none();
        let versions = pick_list(self.chest.versions.as_slice(), Some(picked.clone()), |v| {
            wrap(Message::Pick(v))
        })
        .width(Length::Fill)
        .style(theme::dropdown)
        .menu_style(theme::dropdown_menu)
        .block();
        let mut loaders = Vec::new();
        for (kind, label) in [
            (None, t.vanilla),
            (Some(Kind::Fabric), "Fabric"),
            (Some(Kind::NeoForge), "NeoForge"),
            (Some(Kind::Forge), "Forge"),
        ] {
            // 查版本的時候，放上去的那格先亮起來
            let lit = self.chest.switching == Some(kind);
            let full = format!("{picked} {label}");
            loaders.push(if free {
                self.item(Item::New(kind), false, kind_art(kind), label, full, lit)
            } else {
                slot(kind_art(kind), label.to_owned(), full, lit, None)
            });
        }
        column![
            row(owned).spacing(8).wrap(),
            text(t.new_version),
            versions,
            row(loaders).spacing(8).wrap(),
            text(t.versions_note)
                .size(theme::TEXT_SMALL)
                .style(theme::muted),
        ]
        .spacing(8)
        .into()
    }

    fn module_shelf(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let mut cells: Vec<Element<_>> = Vec::new();
        for (name, files) in &self.chest.modules {
            let members = self.members(files);
            let lit = !members.is_empty() && members.iter().all(|p| p.key.on);
            let cell = self.item(
                Item::Module(name.clone()),
                false,
                art(Icon::Stack),
                name,
                format!("{name} ({})", files.len()),
                lit,
            );
            let cell = mouse_area(cell)
                .on_enter(wrap(Message::OverModule(name.clone())))
                .on_exit(wrap(Message::LeaveModule(name.clone())));
            cells.push(
                column![
                    cell,
                    view::secondary(text(t.edit).size(theme::TEXT_SMALL).center())
                        .width(SLOT)
                        .on_press(wrap(Message::Edit(Some(name.clone()))))
                        .block(),
                ]
                .spacing(8)
                .into(),
            );
        }
        let add = slot(
            art(Icon::Plus),
            t.new_module.to_owned(),
            t.module_hint.to_owned(),
            false,
            Some(wrap(Message::NewModule)),
        );
        cells.push(
            mouse_area(add)
                .on_enter(wrap(Message::OverModule(String::new())))
                .on_exit(wrap(Message::LeaveModule(String::new())))
                .into(),
        );
        let mut body = column![row(cells).spacing(8).wrap()].spacing(8);
        if let Some(name) = &self.chest.editing {
            body = body
                .push(
                    text_input(t.module, &self.chest.name)
                        .on_input(|v| wrap(Message::Name(v)))
                        .on_submit(wrap(Message::Rename))
                        .style(theme::input),
                )
                .push(
                    row![
                        view::secondary(t.done)
                            .on_press(wrap(Message::Rename))
                            .block(),
                        view::secondary(t.delete_module)
                            .on_press(wrap(Message::DeleteModule(name.clone())))
                            .block(),
                    ]
                    .spacing(8),
                );
        }
        body.into()
    }

    /// 倉庫裡的一類零件，最後一格是新增
    fn content_shelf(&self, tab: Tab) -> Element<'_, crate::Message> {
        let t = self.t();
        let browse = |kind| crate::Message::Phone(phone::Message::Browse(kind));
        let (label, add) = match tab {
            Tab::Mods => (t.browse, browse(ProjectKind::Mod)),
            Tab::ResourcePacks => (t.browse, browse(ProjectKind::ResourcePack)),
            Tab::Shaders => (t.browse, browse(ProjectKind::Shader)),
            Tab::Worlds => (t.open_folder, crate::Message::OpenFolder("saves")),
        };
        let mut cells = self.part_cells(tab);
        cells.push(slot(
            art(Icon::Plus),
            label.to_owned(),
            label.to_owned(),
            false,
            Some(add),
        ));
        let mut body = column![row(cells).spacing(8).wrap()].spacing(8);
        if let Some(lock) = self.lock_of(tab) {
            body = body.push(view::warning(lock));
        }
        body.into()
    }

    fn warehouse_panel(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let filters = [
            (Filter::All, t.all),
            (Filter::Versions, t.versions),
            (Filter::Content(Tab::Mods), t.mods),
            (Filter::Content(Tab::ResourcePacks), t.resource_packs),
            (Filter::Content(Tab::Shaders), t.shaders),
            (Filter::Content(Tab::Worlds), t.worlds),
            (Filter::Modules, t.module),
        ];
        let tabs = filters.map(|(filter, label)| {
            let picked = self.chest.filter == filter;
            view::secondary(text(label).size(theme::TEXT_SMALL))
                .style(if picked {
                    theme::primary_button
                } else {
                    theme::secondary_button
                })
                .on_press(wrap(Message::Filter(filter)))
                .block()
        });

        let shown = |filter| self.chest.filter == Filter::All || self.chest.filter == filter;
        let mut shelves = column![].spacing(16).width(Length::Fill);
        let mut shelf = |title: &'static str, body| {
            let old = std::mem::replace(&mut shelves, column![]);
            shelves = old.push(column![text(title).style(theme::muted), body].spacing(8));
        };
        if shown(Filter::Versions) {
            shelf(t.versions, self.version_shelf());
        }
        if !self.content.loaded {
            shelf(t.loading, column![].into());
        } else {
            if shown(Filter::Modules) {
                shelf(t.module, self.module_shelf());
            }
            for (tab, label) in [
                (Tab::Mods, t.mods),
                (Tab::ResourcePacks, t.resource_packs),
                (Tab::Shaders, t.shaders),
                (Tab::Worlds, t.worlds),
            ] {
                if shown(Filter::Content(tab)) {
                    shelf(label, self.content_shelf(tab));
                }
            }
        }

        let mut body = column![
            text(t.warehouse).size(theme::TEXT_SMALL * 2.0),
            row(tabs.map(Into::into)).spacing(4).wrap(),
            text(t.crystal_hint)
                .size(theme::TEXT_SMALL)
                .style(theme::muted),
            scrollable(shelves)
                .spacing(4)
                .style(theme::scroll)
                .height(Length::Fill),
        ]
        .spacing(12);
        if matches!(self.chest.drag, Some((Item::Part(..), _))) {
            let zone = container(text(t.trash_zone))
                .center_x(Length::Fill)
                .padding(12)
                .style(theme::drop_zone(self.chest.trash));
            body = body.push(
                mouse_area(zone)
                    .on_enter(wrap(Message::OverTrash(true)))
                    .on_exit(wrap(Message::OverTrash(false))),
            );
        }
        if let Some(key) = &self.phone.confirm {
            body = body.push(
                column![
                    text((t.confirm_remove)(&key.name)),
                    row![
                        iced::widget::button(t.remove)
                            .style(theme::danger_button)
                            .on_press(crate::Message::Phone(phone::Message::Remove(key.clone())))
                            .block(),
                        view::secondary(t.keep)
                            .on_press(crate::Message::Phone(phone::Message::Keep))
                            .block(),
                    ]
                    .spacing(8),
                ]
                .spacing(8),
            );
        }
        let mut panel = container(body)
            .padding(16)
            .width(Length::FillPortion(9))
            .height(Length::Fill)
            .style(theme::panel);
        if matches!(self.chest.drag, Some((_, true))) {
            panel = panel.style(theme::drop_zone(self.chest.side == Some(false)));
        }
        mouse_area(panel)
            .on_enter(wrap(Message::Side(false)))
            .on_exit(wrap(Message::Leave(false)))
            .into()
    }

    pub fn chest_view(&self) -> Element<'_, crate::Message> {
        let mut page = column![
            row![self.crystal_panel(), self.warehouse_panel()]
                .spacing(16)
                .height(Length::Fill)
        ]
        .spacing(12);
        if let Some(error) = self.error_at(Place::Content) {
            page = page.push(error);
        }
        if let Some(bar) = self.restart_bar() {
            page = page.push(bar);
        }
        page.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_saved_sockets() {
        let names = ["a", "b", "c"].map(String::from);
        assert_eq!(
            arrange(&names, &[None, Some(0), None], 4),
            [Some(1), Some(0), Some(2), None]
        );
        let mods = Socket::Part(Tab::Mods);
        assert!(accepts(mods, &Item::Module("QOL".into())));
        assert!(!accepts(mods, &Item::Server));
        let cells = SHAPE.iter().flat_map(|row| row.chars());
        assert_eq!(cells.filter(|&c| socket_of(c) == Some(mods)).count(), 19);
    }
}
