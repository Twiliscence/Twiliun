//! 設定畫面的資源限制：記憶體硬上限、CPU 上限和磁碟用量警告。

use iced::widget::pick_list;
use iced::{Element, Task};
use twiliun_core::instances::{self, Instance};
use twiliun_core::limits;

use crate::browse::Choice;
use crate::motion::Motion;
use crate::view;
use crate::{App, Message as Root, Place, blocking, theme};

pub struct State {
    support: limits::Support,
    /// 遊戲資料夾的大小（位元組），背景算完才有
    used: Option<u64>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            support: limits::support(),
            used: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Memory(Option<u64>),
    Cpu(Option<u32>),
    Disk(Option<u64>),
    Measured(Result<u64, String>),
}

fn gb(mb: u64) -> String {
    format!("{} GB", (mb as f64 / 1024.0 * 10.0).round() / 10.0)
}

/// 下限、往上幾個級距，再加上目前存的值
fn memory_options(heap_gb: u32, current: Option<u64>) -> Vec<u64> {
    let min = limits::min_memory_mb(heap_gb);
    let mut options: Vec<u64> = [0, 1, 2, 4, 8].map(|extra| min + extra * 1024).to_vec();
    options.extend(current);
    options.sort_unstable();
    options.dedup();
    options
}

fn cpu_options(current: Option<u32>) -> Vec<u32> {
    let min = limits::min_cpu_percent();
    let mut options: Vec<u32> = [min, 25, 50, 75, 90]
        .into_iter()
        .filter(|p| *p >= min)
        .chain(current)
        .collect();
    options.sort_unstable();
    options.dedup();
    options
}

/// 遊戲記憶體調高後，原本的硬上限可能低於下限
pub fn raise_memory_limit(instance: &mut Instance) {
    let min = limits::min_memory_mb(instance.memory_gb);
    if let Some(mb) = &mut instance.limits.memory_mb {
        *mb = (*mb).max(min);
    }
}

fn picker<'a, T: Copy + PartialEq + 'static>(
    none: &str,
    values: Vec<T>,
    current: Option<T>,
    label: impl Fn(T) -> String,
    message: fn(Option<T>) -> Message,
) -> Element<'a, Root> {
    let choice = |value: Option<T>| Choice(value, value.map_or_else(|| none.to_owned(), &label));
    let options: Vec<_> = std::iter::once(None)
        .chain(values.into_iter().map(Some))
        .map(choice)
        .collect();
    pick_list(options, Some(choice(current)), move |c| {
        Root::Resources(message(c.0))
    })
    .width(300)
    .style(theme::dropdown)
    .menu_style(theme::dropdown_menu)
    .block()
}

impl App {
    pub fn memory_limit_row(&self) -> Element<'_, Root> {
        let t = self.t();
        if let Err(reason) = &self.resources.support.memory {
            return view::unsupported(t.unsupported, reason);
        }
        let Some(instance) = &self.instance else {
            return view::unsupported(t.unsupported, "");
        };
        let current = instance.limits.memory_mb;
        picker(
            t.unlimited,
            memory_options(instance.memory_gb, current),
            current,
            gb,
            Message::Memory,
        )
    }

    pub fn cpu_limit_row(&self) -> Element<'_, Root> {
        let t = self.t();
        if let Err(reason) = &self.resources.support.cpu {
            return view::unsupported(t.unsupported, reason);
        }
        let current = self.instance.as_ref().and_then(|i| i.limits.cpu_percent);
        picker(
            t.unlimited,
            cpu_options(current),
            current,
            |p| format!("{p}%"),
            Message::Cpu,
        )
    }

    pub fn disk_limit_row(&self) -> Element<'_, Root> {
        let current = self.instance.as_ref().and_then(|i| i.disk_warning_mb);
        let mut values: Vec<u64> = [5, 10, 20, 50].map(|n| n * 1024).to_vec();
        if let Some(mb) = current
            && !values.contains(&mb)
        {
            values.push(mb);
        }
        picker(self.t().unlimited, values, current, gb, Message::Disk)
    }

    pub fn disk_used(&self) -> Option<String> {
        let used = self.resources.used?;
        Some((self.t().disk_used)(&gb(used >> 20)))
    }

    pub fn disk_warning(&self) -> Option<String> {
        let limit = self.instance.as_ref()?.disk_warning_mb?;
        let used = self.resources.used?;
        limits::disk_over_limit(used, limit)?;
        Some((self.t().disk_over)(&gb(used >> 20), &gb(limit)))
    }

    /// 在背景計算遊戲資料夾的大小
    pub fn measure_disk(&self) -> Task<Root> {
        let Ok(game_dir) = self.game_dir() else {
            return Task::none();
        };
        Task::perform(blocking(move || limits::disk_usage(&game_dir)), |result| {
            Root::Resources(Message::Measured(result))
        })
    }

    pub fn update_resources(&mut self, message: Message) -> Task<Root> {
        if let Message::Measured(result) = message {
            match result {
                Ok(used) => self.resources.used = Some(used),
                Err(error) => self.error = Some((Place::Settings, error)),
            }
            return Task::none();
        }
        // 同步完成時會換掉 instance，期間的修改會遺失
        if self.game.preparing() {
            return Task::none();
        }
        let Some(instance) = &mut self.instance else {
            return Task::none();
        };
        match message {
            Message::Memory(mb) => instance.limits.memory_mb = mb,
            Message::Cpu(percent) => instance.limits.cpu_percent = percent,
            Message::Disk(mb) => instance.disk_warning_mb = mb,
            Message::Measured(_) => {}
        }
        self.error = instances::save(&self.data_dir, instance)
            .err()
            .map(|e| (Place::Settings, e));
        Task::none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_respect_minimums() {
        let memory = memory_options(4, None);
        assert_eq!(memory[0], limits::min_memory_mb(4));
        assert!(memory_options(4, Some(6000)).contains(&6000));
        assert!(
            cpu_options(None)
                .iter()
                .all(|p| *p >= limits::min_cpu_percent())
        );
        assert_eq!(gb(7680), "7.5 GB");
    }
}
