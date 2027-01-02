//! 版面、主頁、紀錄、設定和共用的小元件。樣式在 theme.rs。

use iced::widget::{
    Button, button, column, container, pick_list, progress_bar, row, scrollable, space, stack,
    text, text_input, tooltip,
};
use iced::{Center, Element, Length};
use twiliun_core::settings::{LanguageChoice, ThemeChoice};

use crate::browse::Choice;
use crate::game::{self, Restart, Stage};
use crate::i18n::Strings;
use crate::motion::Motion;
use crate::theme::{self, Icon};
use crate::{App, Message, Place, Screen, account, logs, pictures};

pub fn secondary<'a>(content: impl Into<Element<'a, Message>>) -> Button<'a, Message> {
    button(content).style(theme::secondary_button)
}

pub fn icon_button<'a>(icon: Icon) -> Button<'a, Message> {
    secondary(theme::icon(icon, 24.0, theme::ink)).padding(8)
}

/// 只有圖示的按鈕要說明它做什麼
pub fn tip<'a>(content: impl Into<Element<'a, Message>>, label: &'a str) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(label)).padding([4, 8]).style(theme::slot),
        tooltip::Position::Top,
    )
    .into()
}

/// 圖示加短字
pub fn labeled<'a>(icon: Icon, label: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    row![theme::icon(icon, 24.0, theme::ink), text(label)]
        .spacing(8)
        .align_y(Center)
        .into()
}

pub fn tab<'a>(
    icon: Icon,
    label: &'a str,
    selected: bool,
    message: Message,
) -> Element<'a, Message> {
    button(labeled(icon, label))
        .padding([6, 12])
        .style(theme::list_item(selected))
        .on_press(message)
        .block()
}

fn notice<'a>(
    message: impl text::IntoFragment<'a>,
    style: fn(&iced::Theme) -> container::Style,
    ink: fn(&iced::Theme) -> iced::Color,
) -> Element<'a, Message> {
    container(
        row![
            theme::icon(Icon::Alert, 24.0, ink),
            text(message).width(Length::Fill)
        ]
        .spacing(8)
        .align_y(Center),
    )
    .padding(8)
    .max_width(800)
    .style(style)
    .appear()
}

pub fn error_box(message: &str) -> Element<'_, Message> {
    notice(message, theme::error_box, theme::ink_danger)
}

pub fn warning(message: &str) -> Element<'_, Message> {
    notice(message, theme::warning_box, theme::ink)
}

/// 這台電腦用不了的限制，顯示停用的控制項和原因
pub fn unsupported<'a>(label: &'a str, reason: &'a str) -> Element<'a, Message> {
    column![
        secondary(label).width(300).block(),
        text(reason).style(theme::muted)
    ]
    .spacing(8)
    .into()
}

pub fn center_note(message: &str) -> Element<'_, Message> {
    container(text(message).style(theme::muted))
        .center(Length::Fill)
        .into()
}

/// 空狀態：圖示、一句話、一個動作
pub fn empty<'a>(
    icon: Icon,
    sentence: &'a str,
    action: &'a str,
    message: Message,
) -> Element<'a, Message> {
    container(
        column![
            theme::icon(icon, 48.0, theme::ink_accent),
            text(sentence),
            secondary(action).on_press(message).block(),
        ]
        .spacing(16)
        .align_x(Center),
    )
    .center(Length::Fill)
    .into()
}

impl App {
    pub fn error_at(&self, place: Place) -> Option<Element<'_, Message>> {
        self.error
            .as_ref()
            .filter(|(at, _)| *at == place)
            .map(|(_, message)| error_box(message))
    }

    /// 遊戲執行中有模組變更時出現
    pub fn restart_bar(&self) -> Option<Element<'_, Message>> {
        let t = self.t();
        if !self.game.running() || self.pending.is_empty() {
            return None;
        }
        let cancel = || {
            secondary(t.cancel)
                .on_press(Message::Game(game::Message::Cancel))
                .block()
        };
        Some(match self.game.restart {
            Restart::No => row![
                text(t.pending).width(Length::Fill),
                button(t.apply_restart)
                    .padding([8, 16])
                    .style(theme::primary_button)
                    .on_press_maybe(
                        matches!(self.game.stage, Stage::Running { pid: Some(_) })
                            .then_some(Message::Game(game::Message::Restart))
                    )
                    .block(),
            ]
            .spacing(12)
            .align_y(Center)
            .into(),
            Restart::Closing | Restart::Applying => {
                row![text(t.closing).width(Length::Fill), cancel()]
                    .spacing(12)
                    .align_y(Center)
                    .into()
            }
            Restart::Stuck => row![warning(t.close_manually), cancel()]
                .spacing(12)
                .align_y(Center)
                .into(),
        })
    }

    /// 主視覺上只放狀態，動作都在底部的操作列
    fn home_view(&self) -> Element<'_, Message> {
        let t = self.t();
        let cancel = || {
            secondary(t.cancel)
                .on_press(Message::Game(game::Message::Cancel))
                .block()
        };
        let line = |label: String| container(text(label)).padding([8, 16]).style(theme::bar);
        let mut status = column![].spacing(12).width(Length::Fill).align_x(Center);
        match &self.game.stage {
            Stage::Idle if self.game.closed => status = status.push(line(t.game_closed.into())),
            Stage::Idle => {}
            Stage::Preparing { .. } => {
                status = status.push(line(t.preparing.into())).push(cancel());
            }
            Stage::Downloading { done, total, .. } => {
                status = status
                    .push(
                        container(
                            progress_bar(0.0..=*total as f32, *done as f32)
                                .girth(24)
                                .style(theme::progress),
                        )
                        .width(480),
                    )
                    .push(line((t.downloading)(*done, *total)))
                    .push(cancel());
            }
            Stage::InstallingLoader { .. } => {
                status = status.push(line(t.installing_loader.into())).push(cancel());
            }
            Stage::Starting => status = status.push(line(t.starting.into())),
            Stage::Running { .. } => status = status.push(line(t.running.into())),
        }
        if self.account.expired {
            status = status.push(error_box(t.session_expired));
        }
        if let Some(warning_text) = self.account_warning() {
            status = status.push(warning(warning_text));
        }
        if let Some(over) = self.disk_warning() {
            status = status.push(notice(over, theme::warning_box, theme::ink));
        }
        // 遊戲結束後套用變更失敗時，玩家可能停在主頁
        for place in [Place::Account, Place::Home, Place::Content] {
            if let Some(error) = self.error_at(place) {
                status = status.push(error);
            }
        }
        if let Some(bar) = self.restart_bar() {
            status = status.push(container(bar).padding(12).max_width(800).style(theme::bar));
        }

        column![space().height(Length::Fill), status, self.action_bar()]
            .spacing(16)
            .into()
    }

    fn action_bar(&self) -> Element<'_, Message> {
        let t = self.t();
        let mut versions = row![].spacing(16).align_y(Center);
        if let Some(version) = self.version() {
            versions = versions.push(labeled(Icon::Block, version));
        }
        if let Some(loader) = self.loader() {
            let name = row![pictures::loader(loader, 24), text(loader.to_string())];
            versions = versions.push(name.spacing(8).align_y(Center));
        }
        let server = column![text(self.server()), versions]
            .spacing(8)
            .width(Length::Fill);

        let entry = |icon, label, screen| {
            button(labeled(icon, label))
                .padding([12, 16])
                .style(theme::secondary_button)
                .on_press(Message::Open(screen))
                .block()
        };

        let signed_in = self.account.current.is_some();
        let (label, message) = if !self.game.idle() {
            let label = if self.game.running() {
                t.running
            } else {
                t.preparing_short
            };
            (label, None)
        } else if signed_in || self.account.restoring() {
            let play = (signed_in && !self.working && self.instance.is_some())
                .then_some(Message::Game(game::Message::Play));
            (t.enter_server, play)
        } else {
            // 帳號還在但沒連上時重試，其他情況登入
            let (label, message) = match self.selected_account() {
                Some(uuid) if !self.account.expired => {
                    (t.refresh, account::Message::Refresh(uuid.to_owned()))
                }
                _ if self.account.expired => (t.sign_in_again, account::Message::Add),
                _ => (t.sign_in, account::Message::Add),
            };
            (label, Some(Message::Account(message)))
        };
        let main = button(
            row![
                theme::icon(Icon::Play, 24.0, theme::ink_on_fill),
                text(label).size(theme::TEXT_TITLE)
            ]
            .spacing(12)
            .align_y(Center),
        )
        .padding([16, 32])
        .style(theme::launch_button)
        .on_press_maybe(message)
        .block();

        container(
            row![
                server,
                entry(Icon::Stack, t.chest, Screen::Chest),
                entry(Icon::Phone, t.phone, Screen::Phone),
                entry(Icon::Search, t.browse, Screen::Browse),
                main,
            ]
            .spacing(12)
            .align_y(Center),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::bar)
        .into()
    }

    fn ago(&self, t: &Strings, started: u64) -> String {
        let seconds = logs::now().saturating_sub(started);
        match seconds {
            0..60 => t.just_now.to_owned(),
            60..3600 => (t.minutes_ago)(seconds / 60),
            3600..86400 => (t.hours_ago)(seconds / 3600),
            _ => (t.days_ago)(seconds / 86400),
        }
    }

    fn logs_view(&self) -> Element<'_, Message> {
        let t = self.t();
        let Some((shown, saved)) = &self.game.viewing else {
            let mut content = column![empty(
                Icon::Log,
                t.no_logs,
                t.back,
                Message::Open(Screen::Home)
            )];
            if let Some(error) = self.error_at(Place::Content) {
                content = content.push(error);
            }
            return content.into();
        };
        let runs = self.game.runs.iter().map(|&started| {
            button(text(self.ago(t, started)))
                .width(Length::Fill)
                .style(theme::list_item(started == *shown))
                .on_press(Message::Game(game::Message::ViewLog(started)))
                .smooth()
        });
        // 執行中的那一次直接顯示記憶體裡最新的內容
        let lines = if self.game.running() && self.game.started == Some(*shown) {
            &self.game.lines
        } else {
            saved
        };
        // 不分大小寫
        let search = self.game.search.to_lowercase();
        let found: Vec<&String> = lines
            .iter()
            .filter(|line| search.is_empty() || line.to_lowercase().contains(&search))
            .collect();
        let count = (!search.is_empty()).then(|| (t.log_matches)(found.len()));
        let lines = column(
            found
                .into_iter()
                .map(|line| text(line).size(theme::TEXT_SMALL).into()),
        );
        let search_row = row![
            text_input(t.log_search, &self.game.search)
                .on_input(|v| Message::Game(game::Message::SearchLog(v)))
                .style(theme::input)
                .width(Length::Fill),
        ]
        .push(count.map(|c| text(c).style(theme::muted)))
        .spacing(12)
        .align_y(Center);
        let body = row![
            scrollable(column(runs).spacing(4))
                .spacing(4)
                .style(theme::scroll)
                .width(220),
            container(
                scrollable(lines)
                    .anchor_bottom()
                    .style(theme::scroll)
                    .width(Length::Fill)
                    .height(Length::Fill)
            )
            .padding(12)
            .style(theme::well),
        ]
        .spacing(16);
        column![search_row, body].spacing(12).into()
    }

    fn settings_view(&self) -> Element<'_, Message> {
        let t = self.t();
        fn line<'a>(
            label: &'a str,
            control: Element<'a, Message>,
        ) -> iced::widget::Row<'a, Message> {
            row![text(label).width(240), control]
                .spacing(12)
                .align_y(Center)
        }

        let memory = |gb: u32| Choice(gb, format!("{gb} GB"));
        let memory_list = pick_list(
            [2, 4, 6, 8].map(memory).to_vec(),
            self.instance.as_ref().map(|i| memory(i.memory_gb)),
            |c| Message::MemoryPicked(c.0),
        )
        .width(300)
        .style(theme::dropdown)
        .menu_style(theme::dropdown_menu)
        .block();

        let theme_choice = |choice| {
            let label = match choice {
                ThemeChoice::System => t.follow_system,
                ThemeChoice::Light => t.light,
                ThemeChoice::Dark => t.dark,
            };
            Choice(choice, label.to_owned())
        };
        let theme_list = pick_list(
            [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark]
                .map(theme_choice)
                .to_vec(),
            Some(theme_choice(self.settings.theme)),
            |c| Message::ThemePicked(c.0),
        )
        .width(300)
        .style(theme::dropdown)
        .menu_style(theme::dropdown_menu)
        .block();

        let language_choice = |choice| {
            let label = match choice {
                LanguageChoice::System => t.follow_system,
                LanguageChoice::ZhTw => "繁體中文",
                LanguageChoice::En => "English",
            };
            Choice(choice, label.to_owned())
        };
        let language_list = pick_list(
            [
                LanguageChoice::System,
                LanguageChoice::ZhTw,
                LanguageChoice::En,
            ]
            .map(language_choice)
            .to_vec(),
            Some(language_choice(self.settings.language)),
            |c| Message::LanguagePicked(c.0),
        )
        .width(300)
        .style(theme::dropdown)
        .menu_style(theme::dropdown_menu)
        .block();

        let mut content = column![
            line(t.memory, memory_list),
            line(t.memory_limit, self.memory_limit_row()),
            line(t.cpu_limit, self.cpu_limit_row()),
            line(t.disk_limit, self.disk_limit_row()),
            line(t.theme, theme_list),
            line(t.language, language_list),
            line(
                t.data_folder,
                secondary(t.open_folder)
                    .on_press(Message::OpenDataFolder)
                    .block()
            ),
        ]
        .spacing(16);
        if let Some(used) = self.disk_used() {
            content = content.push(text(used).style(theme::muted));
        }
        if let Some(over) = self.disk_warning() {
            content = content.push(notice(over, theme::warning_box, theme::ink));
        }
        if let Some(error) = self.error_at(Place::Settings) {
            content = content.push(error);
        }
        container(content).padding(24).style(theme::panel).into()
    }

    fn header_view(&self) -> Element<'_, Message> {
        let t = self.t();
        let mut header = row![].spacing(12).align_y(Center);
        let title = match self.screen {
            Screen::Home => "Twiliun",
            Screen::Phone => t.phone,
            Screen::Chest => t.chest,
            Screen::Browse => t.browse,
            Screen::Logs => t.logs,
            Screen::Settings => t.settings,
        };
        if self.screen != Screen::Home {
            header = header.push(
                secondary(t.back)
                    .on_press(Message::Open(Screen::Home))
                    .block(),
            );
        }
        if self.screen == Screen::Home {
            header = header.push(pictures::header());
        }
        header = header
            .push(text(title).size(theme::TEXT_TITLE))
            .push(space().width(Length::Fill));
        if self.screen == Screen::Home {
            for (screen, icon, label) in [
                (Screen::Logs, Icon::Log, t.logs),
                (Screen::Settings, Icon::Gear, t.settings),
            ] {
                header = header.push(
                    button(labeled(icon, label))
                        .style(theme::secondary_button)
                        .on_press(Message::Open(screen))
                        .block(),
                );
            }
        }
        // 主頁還沒有帳號時，只留中下方的登入按鈕
        if self.screen != Screen::Home
            || self.account.current.is_some()
            || self.selected_account().is_some()
        {
            header = header.push(self.account_button());
        }
        container(header).style(theme::header).into()
    }

    /// 轉場：內容往上滑進來，同時淡入。位移取整數像素，字不會糊
    fn enter<'a>(&self, body: Element<'a, Message>) -> Element<'a, Message> {
        let left = self.transition.map_or(0.0, |(_, progress)| {
            let rest = 1.0 - progress.clamp(0.0, 1.0);
            rest * rest
        });
        let moved = container(body)
            .padding(iced::Padding {
                top: (32.0 * left).round(),
                ..iced::Padding::ZERO
            })
            .width(Length::Fill)
            .height(Length::Fill);
        // 沒在轉場時也留著這一層，元件樹的形狀不變，捲動位置才不會重設
        let veil = container(space())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::veil(left));
        stack![moved, veil].into()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let page = |content| {
            container(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::page)
        };
        if let Some(adding) = self.add_account_view() {
            return page(self.enter(adding)).into();
        }
        let body = match self.screen {
            Screen::Home => self.home_view(),
            Screen::Phone => self.phone_view(),
            Screen::Chest => self.chest_view(),
            Screen::Browse => self.browse_view(),
            Screen::Logs => self.logs_view(),
            Screen::Settings => self.settings_view(),
        };
        let home = self.screen == Screen::Home;
        let layout = column![self.header_view(), body]
            .spacing(20)
            .padding(24)
            .width(Length::Fill)
            .height(Length::Fill);
        let mut layers = if home {
            let scrim = container(space())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(theme::scrim);
            let art = stack![pictures::background(), scrim, layout];
            stack![self.enter(art.into())]
        } else {
            stack![self.enter(layout.into())]
        };
        if self.account.menu_open() {
            layers = layers.push(self.account_menu());
        }
        if home {
            page(Element::from(layers)).into()
        } else {
            layers.into()
        }
    }
}
