//! 可以裝上拆下的零件：模組、資源包、光影、世界的清單和操作。

use iced::Task;
use twiliun_core::content::{ModSource, World};
use twiliun_core::modrinth::ProjectKind;

use crate::jobs::{self, ImportKind, Job};
use crate::{App, Screen};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Mods,
    ResourcePacks,
    Shaders,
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
    /// 等玩家確認要移除的零件
    pub confirm: Option<Key>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Raise(String),
    AskRemove(Key),
    Keep,
    Remove(Key),
    /// 取消等待套用的匯入
    CancelImport(String),
    Browse(ProjectKind),
}

pub struct Part {
    pub key: Key,
    pub title: String,
    pub locked: bool,
    pub removable: bool,
    /// 重新啟動後才生效
    pub waiting: bool,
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
            locked: false,
            removable: false,
            waiting: false,
            importing: false,
        }
    }
}

impl App {
    pub fn lock_of(&self, tab: Tab) -> Option<&'static str> {
        let t = self.t();
        if self.game.preparing() {
            return Some(t.locked_while_preparing);
        }
        match tab {
            // 遊戲結束時會覆寫 options.txt
            Tab::ResourcePacks | Tab::Shaders if self.game.running() => Some(t.switch_in_game),
            Tab::Worlds if self.game.running() => Some(t.locked_while_running),
            _ => None,
        }
    }

    pub fn parts_of(&self, tab: Tab) -> Vec<Part> {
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
            Tab::Shaders => self
                .content
                .shaders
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
        if self.lock_of(self.phone.tab).is_some() || self.working {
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
            Tab::Shaders => Job::Shader(on.then_some(key.name)),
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

    pub fn update_phone(&mut self, message: Message) -> Task<crate::Message> {
        match message {
            Message::Raise(file) => {
                let mut enabled = self.enabled_packs();
                if self.lock_of(self.phone.tab).is_none()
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
                if self.lock_of(self.phone.tab).is_some() || self.game.running() {
                    return Task::none();
                }
                let job = match self.phone.tab {
                    Tab::Mods => Job::RemoveMod(key.name, key.on),
                    Tab::Worlds => Job::TrashWorld(World {
                        name: key.name,
                        enabled: key.on,
                    }),
                    Tab::ResourcePacks | Tab::Shaders => return Task::none(),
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
}
