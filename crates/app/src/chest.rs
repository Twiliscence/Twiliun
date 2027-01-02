//! 配置頁：版本、模塊、模組、資源包、世界放在同一頁。虛線是未啟用，實線是啟用中。

use std::collections::BTreeSet;

use iced::widget::{
    column, container, mouse_area, pick_list, row, scrollable, text, text_input, tooltip,
};
use iced::{Center, Element, Length, Task, mouse};
use twiliun_core::instances::{self, Instance};
use twiliun_core::loader::{self, Kind, Loader};
use twiliun_core::modrinth::ProjectKind;
use twiliun_core::modules::{self, Modules};
use twiliun_core::{install, versions};

use crate::jobs::{self, Job};
use crate::motion::Motion;
use crate::phone::{self, Key, Part, Tab};
use crate::pictures;
use crate::theme::{self, Icon};
use crate::{App, Place, Screen, blocking, view};

/// 一格的邊長
const SLOT: f32 = 96.0;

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
    /// 按住的模組
    drag: Option<Key>,
    /// 游標在哪個模塊上，None 裡的空字串是「新增」格
    over: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Versions(Result<Vec<String>, String>),
    Pick(String),
    Server,
    Loader(Option<Kind>),
    Resolved(String, Result<Option<Loader>, String>),
    Press(Key),
    Toggle(Tab, Key),
    Over(String),
    Leave(String),
    NewModule,
    ToggleModule(String),
    Edit(Option<String>),
    Name(String),
    Rename,
    DeleteModule(String),
}

fn wrap(message: Message) -> crate::Message {
    crate::Message::Chest(message)
}

/// 一格。`lit` 是啟用或選取中。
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
    .spacing(8)
    .align_x(Center);
    let cell = container(face)
        .center_x(SLOT)
        .center_y(SLOT)
        .clip(true)
        .style(theme::item_slot(lit))
        .outline(lit);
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
    theme::icon(icon, 48.0, theme::ink)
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
        self.chest.editing = None;
        self.chest.picked = None;
        self.load_modules();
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

    fn load_modules(&mut self) {
        match self.game_dir().and_then(|dir| modules::load(&dir)) {
            Ok(modules) => self.chest.modules = modules,
            Err(error) => {
                self.chest.modules = Modules::new();
                self.error = Some((Place::Content, error));
            }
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

    /// 放開滑鼠：拖到模塊上是加入，原地放開是切換
    pub fn chest_release(&mut self) -> Task<crate::Message> {
        let Some(key) = self.chest.drag.take() else {
            return Task::none();
        };
        if self.screen != Screen::Chest {
            return Task::none();
        }
        match self.chest.over.clone() {
            Some(name) if name.is_empty() => self.new_module(Some(key.name)),
            Some(name) => {
                if let Some(files) = self.chest.modules.get_mut(&name) {
                    files.insert(key.name);
                    self.save_modules();
                }
            }
            None => return self.toggle(key),
        }
        Task::none()
    }

    pub fn update_chest(&mut self, message: Message) -> Task<crate::Message> {
        match message {
            Message::Versions(Ok(list)) => self.chest.versions = list,
            Message::Versions(Err(error)) => self.error = Some((Place::Content, error)),
            Message::Pick(version) => self.chest.picked = Some(version),
            Message::Server => {
                if self.game.idle() && !self.working {
                    self.chest.picked = None;
                    match instances::twiliscence(&self.data_dir) {
                        Ok(instance) => return self.switch_instance(instance),
                        Err(error) => self.error = Some((Place::Content, error)),
                    }
                }
            }
            Message::Loader(kind) => {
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
                return Task::perform(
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
                );
            }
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
            Message::Toggle(tab, key) => {
                self.phone.tab = tab;
                return self.toggle(key);
            }
            Message::Press(key) => {
                self.phone.tab = Tab::Mods;
                // 編輯模塊時，點模組是加入或拿掉
                match self
                    .chest
                    .editing
                    .as_ref()
                    .and_then(|name| self.chest.modules.get_mut(name))
                {
                    Some(files) => {
                        if !files.remove(&key.name) {
                            files.insert(key.name);
                        }
                        self.save_modules();
                    }
                    None => self.chest.drag = Some(key),
                }
            }
            Message::Over(name) => self.chest.over = Some(name),
            Message::Leave(name) => {
                if self.chest.over.as_ref() == Some(&name) {
                    self.chest.over = None;
                }
            }
            Message::NewModule => self.new_module(None),
            Message::ToggleModule(name) => return self.toggle_module(&name),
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

    /// 一個區塊：標題和它的格子
    fn section<'a>(
        title: String,
        body: impl Into<Element<'a, crate::Message>>,
    ) -> Element<'a, crate::Message> {
        container(column![text(title), body.into()].spacing(12))
            .padding(16)
            .width(Length::Fill)
            .style(theme::panel)
            .into()
    }

    fn version_section(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let server = self.instance.as_ref().is_some_and(|i| i.twiliscence);
        let current = self.version().unwrap_or_default().to_owned();
        let picked = self.chest.picked.clone().unwrap_or_else(|| current.clone());
        let free = self.game.idle() && !self.working && self.chest.switching.is_none();

        let versions = pick_list(self.chest.versions.as_slice(), Some(picked.clone()), |v| {
            wrap(Message::Pick(v))
        })
        .width(200)
        .style(theme::dropdown)
        .menu_style(theme::dropdown_menu)
        .block();
        let mut cells = row![slot(
            pictures::emblem(),
            t.server_version.to_owned(),
            self.server().to_owned(),
            server && self.chest.switching.is_none(),
            free.then(|| wrap(Message::Server)),
        )]
        .spacing(8)
        .align_y(Center);
        for (kind, label) in [
            (None, t.vanilla),
            (Some(Kind::Fabric), "Fabric"),
            (Some(Kind::NeoForge), "NeoForge"),
            (Some(Kind::Forge), "Forge"),
        ] {
            // 查版本的時候，按下的那格先亮起來
            let lit = match self.chest.switching {
                Some(pending) => pending == kind,
                None => !server && picked == current && self.loader() == kind,
            };
            cells = cells.push(slot(
                kind.map_or_else(pictures::cube, |kind| pictures::loader(kind, 48)),
                label.to_owned(),
                format!("{picked} {label}"),
                lit,
                free.then(|| wrap(Message::Loader(kind))),
            ));
        }
        Self::section(
            format!("{}  {current}", t.versions),
            column![
                row![versions, cells.wrap()].spacing(16).align_y(Center),
                text(t.versions_note)
                    .size(theme::TEXT_SMALL)
                    .style(theme::muted),
            ]
            .spacing(12),
        )
    }

    fn module_section(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let mut cells: Vec<Element<_>> = Vec::new();
        for (name, files) in &self.chest.modules {
            let members = self.members(files);
            let lit = !members.is_empty() && members.iter().all(|p| p.key.on);
            let cell = slot(
                art(Icon::Stack),
                short(name),
                format!("{name} ({})", files.len()),
                lit,
                Some(wrap(Message::ToggleModule(name.clone()))),
            );
            let cell = mouse_area(cell)
                .on_enter(wrap(Message::Over(name.clone())))
                .on_exit(wrap(Message::Leave(name.clone())));
            cells.push(
                column![
                    cell,
                    view::secondary(text(t.edit).size(theme::TEXT_SMALL).center())
                        .width(SLOT)
                        .on_press(wrap(Message::Edit(Some(name.clone()))))
                        .block(),
                ]
                .spacing(12)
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
                .on_enter(wrap(Message::Over(String::new())))
                .on_exit(wrap(Message::Leave(String::new())))
                .into(),
        );
        let mut body = column![row(cells).spacing(8).wrap()].spacing(12);
        if let Some(name) = &self.chest.editing {
            body = body.push(
                row![
                    text_input(t.module, &self.chest.name)
                        .on_input(|v| wrap(Message::Name(v)))
                        .on_submit(wrap(Message::Rename))
                        .style(theme::input)
                        .width(300),
                    view::secondary(t.done)
                        .on_press(wrap(Message::Rename))
                        .block(),
                    view::secondary(t.delete_module)
                        .on_press(wrap(Message::DeleteModule(name.clone())))
                        .block(),
                ]
                .spacing(8)
                .align_y(Center),
            );
        }
        Self::section(t.module.to_owned(), body)
    }

    /// 模組、資源包或世界。最後一格是新增。
    fn content_section(&self, tab: Tab) -> Element<'_, crate::Message> {
        let t = self.t();
        let lock = self.lock_of(tab);
        let locked = lock.is_some() || self.working;
        let members = self
            .chest
            .editing
            .as_ref()
            .filter(|_| tab == Tab::Mods)
            .and_then(|name| self.chest.modules.get(name));
        let (title, icon, add) = match tab {
            Tab::Mods => (
                t.mods,
                Icon::Block,
                crate::Message::Phone(phone::Message::Browse(ProjectKind::Mod)),
            ),
            Tab::ResourcePacks => (
                t.resource_packs,
                Icon::Picture,
                crate::Message::Phone(phone::Message::Browse(ProjectKind::ResourcePack)),
            ),
            Tab::Worlds => (t.worlds, Icon::Globe, crate::Message::OpenFolder("saves")),
        };
        let parts = self.parts_of(tab);
        let on = parts.iter().filter(|p| p.key.on).count();
        let title = format!("{title}  {on}/{}", parts.len());
        let mut cells: Vec<Element<_>> = parts
            .into_iter()
            .map(|part| {
                // 編輯中亮的是模塊成員，平常亮的是啟用中
                let lit = members.map_or(part.key.on, |files| files.contains(&part.key.name));
                let movable = !(part.locked || part.importing);
                let message = match tab {
                    _ if !movable => None,
                    Tab::Mods if members.is_some() || !locked => {
                        Some(wrap(Message::Press(part.key.clone())))
                    }
                    _ if locked => None,
                    _ => Some(wrap(Message::Toggle(tab, part.key.clone()))),
                };
                slot(
                    art(if part.locked { Icon::Lock } else { icon }),
                    short(&part.title),
                    part.title,
                    lit,
                    message,
                )
            })
            .collect();
        let label = if tab == Tab::Worlds {
            t.open_folder
        } else {
            t.browse
        };
        cells.push(slot(
            art(Icon::Plus),
            label.to_owned(),
            label.to_owned(),
            false,
            Some(add),
        ));
        let mut body = column![row(cells).spacing(8).wrap()].spacing(12);
        if let Some(lock) = lock {
            body = body.push(view::warning(lock));
        }
        Self::section(title, body)
    }

    pub fn chest_view(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let mut sections = column![self.version_section()].spacing(16);
        if self.content.loaded {
            sections = sections
                .push(self.module_section())
                .push(self.content_section(Tab::Mods))
                .push(self.content_section(Tab::ResourcePacks))
                .push(self.content_section(Tab::Worlds));
        } else {
            sections = sections.push(text(t.loading).style(theme::muted));
        }
        let mut page = column![
            scrollable(sections)
                .spacing(4)
                .style(theme::scroll)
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
