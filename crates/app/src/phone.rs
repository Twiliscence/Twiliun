//! 可拆卸式手機：啟用中的零件插在機身上，停用的放在零件架。

use std::hash::{DefaultHasher, Hash, Hasher};

use iced::widget::{button, column, container, keyed, mouse_area, row, scrollable, space, text};
use iced::{Center, Element, Length, Task, mouse};
use twiliun_core::content::{ModSource, World};
use twiliun_core::modrinth::ProjectKind;

use crate::jobs::{self, ImportKind, Job};
use crate::motion::Motion;
use crate::theme::{self, Icon, PartState};
use crate::{App, Screen, view};

/// 手機上至少畫幾格插槽
const MIN_SLOTS: usize = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Mods,
    ResourcePacks,
    Worlds,
}

/// 同名的項目可能同時在啟用和停用資料夾，要加上狀態才分得開
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub name: String,
    pub on: bool,
}

#[derive(Default)]
pub struct State {
    pub tab: Tab,
    drag: Option<Key>,
    /// 游標在哪一邊，true 是手機
    over: Option<bool>,
    confirm: Option<Key>,
}

impl State {
    pub fn reset(&mut self) {
        self.drag = None;
        self.over = None;
        self.confirm = None;
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Tab(Tab),
    Drag(Key),
    Enter(bool),
    Exit(bool),
    Toggle(Key),
    Raise(String),
    AskRemove(Key),
    Keep,
    Remove(Key),
    /// 取消等待套用的匯入
    CancelImport(String),
    Browse(ProjectKind),
}

fn wrap(message: Message) -> crate::Message {
    crate::Message::Phone(message)
}

pub struct Part {
    pub key: Key,
    pub title: String,
    detail: Option<String>,
    pub locked: bool,
    removable: bool,
    /// 重新啟動後才生效
    waiting: bool,
    /// 還沒匯入的檔案
    pub importing: bool,
}

impl Part {
    fn new(name: &str, on: bool) -> Self {
        Self {
            key: Key {
                name: name.to_owned(),
                on,
            },
            title: name.to_owned(),
            detail: None,
            locked: false,
            removable: false,
            waiting: false,
            importing: false,
        }
    }
}

impl App {
    /// 目前分頁能不能改
    pub fn phone_lock(&self) -> Option<&'static str> {
        self.lock_of(self.phone.tab)
    }

    pub fn lock_of(&self, tab: Tab) -> Option<&'static str> {
        let t = self.t();
        if self.game.preparing() {
            return Some(t.locked_while_preparing);
        }
        match tab {
            // 遊戲結束時會覆寫 options.txt
            Tab::ResourcePacks if self.game.running() => Some(t.switch_in_game),
            Tab::Worlds if self.game.running() => Some(t.locked_while_running),
            _ => None,
        }
    }

    fn parts(&self) -> Vec<Part> {
        self.parts_of(self.phone.tab)
    }

    pub fn parts_of(&self, tab: Tab) -> Vec<Part> {
        let t = self.t();
        match tab {
            Tab::Mods => {
                let running = self.game.running();
                let mut parts: Vec<Part> = self
                    .content
                    .mods
                    .iter()
                    .map(|m| {
                        let queued = self.pending.iter().find_map(|job| match job {
                            Job::ModEnabled(file, on) if *file == m.file => Some(*on),
                            _ => None,
                        });
                        let mut part = Part::new(&m.file, queued.unwrap_or(m.enabled));
                        part.waiting = queued.is_some();
                        part.title = m.name.clone().unwrap_or_else(|| m.file.clone());
                        part.locked = m.source == ModSource::Required;
                        part.removable = m.source == ModSource::Player && !running;
                        part.detail = m.description.clone().or_else(|| match m.source {
                            ModSource::Required => Some(t.required.to_owned()),
                            ModSource::Optional => Some(t.optional.to_owned()),
                            ModSource::Player => None,
                        });
                        part
                    })
                    .collect();
                parts.extend(self.pending.iter().filter_map(|job| match job {
                    Job::Import {
                        kind: ImportKind::Mod,
                        source,
                        ..
                    } => {
                        let mut part = Part::new(&source.file_name()?.to_string_lossy(), true);
                        part.waiting = true;
                        part.importing = true;
                        Some(part)
                    }
                    _ => None,
                }));
                parts
            }
            Tab::ResourcePacks => self
                .content
                .packs
                .iter()
                .map(|p| Part::new(&p.file, p.enabled))
                .collect(),
            Tab::Worlds => self
                .content
                .worlds
                .iter()
                .map(|w| {
                    let mut part = Part::new(&w.name, w.enabled);
                    part.removable = !self.game.running();
                    part
                })
                .collect(),
        }
    }

    fn enabled_packs(&self) -> Vec<String> {
        self.content
            .packs
            .iter()
            .filter(|p| p.enabled)
            .map(|p| p.file.clone())
            .collect()
    }

    pub fn toggle(&mut self, key: Key) -> Task<crate::Message> {
        if self.phone_lock().is_some() || self.working {
            return Task::none();
        }
        self.error = None;
        let on = !key.on;
        let job = match self.phone.tab {
            Tab::Mods => {
                if self.game.running() {
                    jobs::queue_toggle(&mut self.pending, &key.name, on);
                    return Task::none();
                }
                Job::ModEnabled(key.name, on)
            }
            Tab::ResourcePacks => {
                let mut enabled = self.enabled_packs();
                enabled.retain(|f| *f != key.name);
                if on {
                    enabled.insert(0, key.name);
                }
                Job::ResourcePacks(enabled)
            }
            Tab::Worlds => Job::WorldEnabled(
                World {
                    name: key.name,
                    enabled: key.on,
                },
                on,
            ),
        };
        self.run([job])
    }

    /// 放開滑鼠時，拖到另一邊才切換
    pub fn drag_end(&mut self) -> Task<crate::Message> {
        let Some(key) = self.phone.drag.take() else {
            return Task::none();
        };
        match self.phone.over {
            Some(side) if side != key.on && self.screen == Screen::Phone => self.toggle(key),
            _ => Task::none(),
        }
    }

    pub fn update_phone(&mut self, message: Message) -> Task<crate::Message> {
        match message {
            Message::Tab(tab) => {
                self.phone.tab = tab;
                self.phone.reset();
                self.error = None;
                self.animate();
                return self.reload();
            }
            Message::Drag(key) => self.phone.drag = Some(key),
            Message::Enter(side) => self.phone.over = Some(side),
            Message::Exit(side) => {
                if self.phone.over == Some(side) {
                    self.phone.over = None;
                }
            }
            Message::Toggle(key) => return self.toggle(key),
            Message::Raise(file) => {
                let mut enabled = self.enabled_packs();
                if self.phone_lock().is_none()
                    && let Some(index) = enabled.iter().position(|f| *f == file)
                    && index > 0
                {
                    enabled.swap(index, index - 1);
                    return self.run([Job::ResourcePacks(enabled)]);
                }
            }
            Message::AskRemove(key) => self.phone.confirm = Some(key),
            Message::Keep => self.phone.confirm = None,
            Message::Remove(key) => {
                self.phone.confirm = None;
                if self.phone_lock().is_some() || self.game.running() {
                    return Task::none();
                }
                let job = match self.phone.tab {
                    Tab::Mods => Job::RemoveMod(key.name, key.on),
                    Tab::Worlds => Job::TrashWorld(World {
                        name: key.name,
                        enabled: key.on,
                    }),
                    Tab::ResourcePacks => return Task::none(),
                };
                return self.run([job]);
            }
            Message::CancelImport(name) => self.pending.retain(|job| {
                !matches!(job, Job::Import { source, .. }
                    if source.file_name().is_some_and(|n| n.to_string_lossy() == name))
            }),
            Message::Browse(kind) => {
                self.browse.set_kind(kind);
                return self.update(crate::Message::Open(Screen::Browse));
            }
        }
        Task::none()
    }

    fn part_view(&self, part: Part, first: bool, locked: bool) -> Element<'_, crate::Message> {
        let t = self.t();
        let dragging = self.phone.drag.as_ref() == Some(&part.key);
        let state = if part.locked {
            PartState::Locked
        } else if dragging {
            PartState::Dragging
        } else {
            PartState::Idle
        };
        let movable = !(part.locked || part.importing || locked || self.working);

        let mut info = column![text(part.title.clone())]
            .spacing(4)
            .width(Length::Fill);
        let detail = if part.waiting {
            Some(t.waiting.to_owned())
        } else {
            part.detail
        };
        if let Some(detail) = detail {
            info = info.push(text(detail).size(theme::TEXT_SMALL));
        }

        let mut actions = row![].spacing(8).align_y(Center);
        if part.locked {
            actions = actions.push(theme::icon(Icon::Lock, 24.0, theme::ink));
        } else if part.importing {
            actions = actions.push(
                view::secondary(t.cancel)
                    .on_press(wrap(Message::CancelImport(part.key.name.clone())))
                    .block(),
            );
        } else if self.phone.confirm.as_ref() == Some(&part.key) {
            actions = actions
                .push(
                    button(t.remove)
                        .style(theme::danger_button)
                        .on_press(wrap(Message::Remove(part.key.clone())))
                        .block(),
                )
                .push(
                    view::secondary(t.keep)
                        .on_press(wrap(Message::Keep))
                        .block(),
                );
        } else {
            if self.phone.tab == Tab::ResourcePacks && part.key.on && !first {
                actions = actions.push(
                    view::secondary(t.raise)
                        .on_press_maybe(
                            movable.then(|| wrap(Message::Raise(part.key.name.clone()))),
                        )
                        .block(),
                );
            }
            actions = actions.push(
                view::secondary(if part.key.on { t.detach } else { t.attach })
                    .on_press_maybe(movable.then(|| wrap(Message::Toggle(part.key.clone()))))
                    .block(),
            );
            if part.removable {
                actions = actions.push(view::tip(
                    view::icon_button(Icon::Trash)
                        .on_press(wrap(Message::AskRemove(part.key.clone())))
                        .block(),
                    t.remove,
                ));
            }
        }

        let icon = match self.phone.tab {
            Tab::Mods => Icon::Block,
            Tab::ResourcePacks => Icon::Picture,
            Tab::Worlds => Icon::Globe,
        };
        let face = theme::icon(icon, 32.0, theme::ink_accent);
        let card = container(row![face, info, actions].spacing(8).align_y(Center))
            .padding(8)
            .width(Length::Fill)
            .style(theme::part_card(state));
        if movable {
            mouse_area(card)
                .on_press(wrap(Message::Drag(part.key)))
                .interaction(if dragging {
                    mouse::Interaction::Grabbing
                } else {
                    mouse::Interaction::Grab
                })
                .smooth()
        } else {
            card.into()
        }
    }

    /// 手機或零件架其中一邊
    fn side<'a>(&'a self, on: bool, parts: Vec<Part>, locked: bool) -> Element<'a, crate::Message> {
        let t = self.t();
        let count = parts.len();
        // 用名稱當鍵，只有剛移過來的零件會播放動畫
        let mut list = keyed::Column::new().spacing(8);
        for (index, part) in parts.into_iter().enumerate() {
            let mut hasher = DefaultHasher::new();
            (&part.key.name, part.key.on).hash(&mut hasher);
            list = list.push(
                hasher.finish(),
                self.part_view(part, index == 0, locked).appear(),
            );
        }
        let slots = if on { MIN_SLOTS } else { 1 };
        for slot in count..slots {
            list = list.push(
                slot as u64,
                container(text(t.empty_slot).style(theme::muted))
                    .center_x(Length::Fill)
                    .padding(12)
                    .style(theme::slot),
            );
        }
        let title = if on { t.installed_slots } else { t.rack };
        let body = column![
            text(title).style(theme::muted),
            scrollable(list)
                .spacing(4)
                .style(theme::scroll)
                .height(Length::Fill),
        ]
        .spacing(12);
        let mut area = container(body).padding(16).height(Length::Fill);
        // 拖曳中標出可以放的那一邊
        area = match &self.phone.drag {
            Some(key) if key.on != on => area.style(theme::drop_zone(self.phone.over == Some(on))),
            _ if on => area.style(theme::phone),
            _ => area.style(theme::well),
        };
        mouse_area(area)
            .on_enter(wrap(Message::Enter(on)))
            .on_exit(wrap(Message::Exit(on)))
            .into()
    }

    pub fn phone_view(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let tabs = [
            (Tab::Mods, Icon::Block, t.mods),
            (Tab::ResourcePacks, Icon::Picture, t.resource_packs),
            (Tab::Worlds, Icon::Globe, t.worlds),
        ]
        .map(|(tab, icon, label)| {
            view::tab(icon, label, self.phone.tab == tab, wrap(Message::Tab(tab)))
        });
        let folder = match self.phone.tab {
            Tab::Mods => "mods",
            Tab::ResourcePacks => "resourcepacks",
            Tab::Worlds => "saves",
        };
        let header = row(tabs)
            .push(space().width(Length::Fill))
            .push(
                view::secondary(t.open_folder)
                    .on_press(crate::Message::OpenFolder(folder))
                    .block(),
            )
            .spacing(8)
            .align_y(Center);

        let lock = self.phone_lock();
        let parts = self.parts();
        let body: Element<_> = if !self.content.loaded {
            view::center_note(t.loading)
        } else if parts.is_empty() {
            match self.phone.tab {
                Tab::Mods => view::empty(
                    Icon::Block,
                    t.no_mods,
                    t.browse,
                    wrap(Message::Browse(ProjectKind::Mod)),
                ),
                Tab::ResourcePacks => view::empty(
                    Icon::Block,
                    t.no_resource_packs,
                    t.browse,
                    wrap(Message::Browse(ProjectKind::ResourcePack)),
                ),
                Tab::Worlds => view::empty(
                    Icon::Folder,
                    t.no_worlds,
                    t.open_folder,
                    crate::Message::OpenFolder("saves"),
                ),
            }
        } else {
            let (on, off): (Vec<Part>, Vec<Part>) = parts.into_iter().partition(|p| p.key.on);
            row![
                self.side(true, on, lock.is_some()),
                self.side(false, off, lock.is_some()),
            ]
            .spacing(16)
            .height(Length::Fill)
            .into()
        };

        let mut content = column![header].spacing(12);
        if let Some(lock) = lock {
            content = content.push(view::warning(lock));
        }
        content = content.push(body);
        if let Some(error) = self.error_at(crate::Place::Content) {
            content = content.push(error);
        }
        if let Some(bar) = self.restart_bar() {
            content = content.push(bar);
        }
        content
            .push(
                text(t.drop_hint)
                    .size(theme::TEXT_SMALL)
                    .style(theme::muted),
            )
            .into()
    }
}
