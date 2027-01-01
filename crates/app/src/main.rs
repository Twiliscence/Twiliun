// 發行版在 Windows 上不開主控台視窗
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::fmt;

use iced::widget::{
    button, checkbox, column, container, pick_list, progress_bar, qr_code, row, rule, scrollable,
    space, text,
};
use iced::{Center, Color, Element, Font, Length, Task, Theme, clipboard, task};
use twiliun_core::auth::{self, Account, DeviceCode};
use twiliun_core::install::{self, Download};
use twiliun_core::versions::{self, Version};

fn main() -> iced::Result {
    iced::application(App::new, App::update, App::view)
        .title("Twiliun")
        .theme(App::theme)
        .window_size((720.0, 600.0))
        .run()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeChoice {
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
}

impl fmt::Display for ThemeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::System => "跟隨系統",
            Self::Light => "淺色",
            Self::Dark => "深色",
        })
    }
}

enum Versions {
    Loading,
    Loaded(Vec<Version>),
    Failed(String),
}

enum Login {
    SignedOut,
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
        _task: task::Handle,
    },
    Finished(String),
    Failed(String),
}

struct App {
    install: Install,
    login: Login,
    theme: ThemeChoice,
    versions: Versions,
    show_all: bool,
    selected: Option<String>,
}

#[derive(Debug, Clone)]
enum Message {
    Fetched(Result<Vec<Version>, String>),
    Retry,
    ThemePicked(ThemeChoice),
    ShowAll(bool),
    Selected(String),
    Login,
    CodeReceived(Result<DeviceCode, String>),
    LoggedIn(Result<Account, String>),
    BrowserLogin,
    CopyCode,
    OpenLink,
    CancelLogin,
    Logout,
    Install,
    Planned(Result<Vec<Download>, String>),
    Downloaded(Result<(), String>),
    CancelInstall,
}

fn prepare(version: Version) -> Result<Task<Message>, String> {
    let plan = install::plan(install::client()?, version, install::data_dir()?);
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
            login: Login::SignedOut,
            theme: ThemeChoice::System,
            versions: Versions::Loading,
            show_all: false,
            selected: None,
        };
        (app, fetch())
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Fetched(Ok(list)) => self.versions = Versions::Loaded(list),
            Message::Fetched(Err(error)) => self.versions = Versions::Failed(error),
            Message::Retry => {
                self.versions = Versions::Loading;
                return fetch();
            }
            Message::ThemePicked(theme) => self.theme = theme,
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
            Message::CancelLogin | Message::Logout => self.login = Login::SignedOut,
            Message::Install => {
                if let Some(version) = self.selected_version() {
                    match prepare(version) {
                        Ok(task) => {
                            let (task, handle) = task.abortable();
                            self.install = Install::Preparing {
                                _task: handle.abort_on_drop(),
                            };
                            return task;
                        }
                        Err(error) => self.install = Install::Failed(error),
                    }
                }
            }
            Message::Planned(Ok(files)) => match install::client() {
                Ok(client) => {
                    let total = files.len();
                    let (task, handle) =
                        Task::run(install::download_all(client, files), Message::Downloaded)
                            .abortable();
                    self.install = Install::Downloading {
                        done: 0,
                        total,
                        _task: handle.abort_on_drop(),
                    };
                    return task;
                }
                Err(error) => self.install = Install::Failed(error),
            },
            Message::Downloaded(Ok(())) => {
                if let Install::Downloading { done, total, .. } = &mut self.install {
                    *done += 1;
                    if done == total {
                        self.install = Install::Finished(format!("下載完成，共 {total} 個檔案"));
                    }
                }
            }
            // 第一個錯誤就停止，已下載的檔案保留，重試時跳過
            Message::Planned(Err(error)) | Message::Downloaded(Err(error)) => {
                self.install = Install::Failed(error);
            }
            Message::CancelInstall => self.install = Install::Idle,
        }
        Task::none()
    }

    // None 代表跟隨系統
    fn theme(&self) -> Option<Theme> {
        match self.theme {
            ThemeChoice::System => None,
            ThemeChoice::Light => Some(Theme::Light),
            ThemeChoice::Dark => Some(Theme::Dark),
        }
    }

    fn selected_version(&self) -> Option<Version> {
        let Versions::Loaded(list) = &self.versions else {
            return None;
        };
        list.iter()
            .find(|v| Some(&v.id) == self.selected.as_ref())
            .cloned()
    }

    fn install_view(&self) -> Element<'_, Message> {
        let button_row = |status: String| {
            let label = match &self.selected {
                Some(id) => format!("下載 {id}"),
                None => "先選一個版本".to_owned(),
            };
            let download = button(text(label))
                .on_press_maybe(self.selected.as_ref().map(|_| Message::Install));
            row![text(status).width(Length::Fill), download]
                .spacing(12)
                .align_y(Center)
        };
        let cancel = || button("取消").on_press(Message::CancelInstall);

        match &self.install {
            Install::Idle => button_row(String::new()).into(),
            Install::Finished(message) | Install::Failed(message) => {
                button_row(message.clone()).into()
            }
            Install::Preparing { .. } => {
                row![text("正在讀取版本資訊").width(Length::Fill), cancel()]
                    .spacing(12)
                    .align_y(Center)
                    .into()
            }
            Install::Downloading { done, total, .. } => row![
                progress_bar(0.0..=*total as f32, *done as f32),
                text(format!("{done} / {total}")),
                cancel(),
            ]
            .spacing(12)
            .align_y(Center)
            .into(),
        }
    }

    fn account_view(&self) -> Element<'_, Message> {
        match &self.login {
            Login::SignedIn(account) => row![
                text(format!("已登入：{}", account.name)).width(Length::Fill),
                button("登出").on_press(Message::Logout),
            ]
            .spacing(12)
            .into(),
            _ => button("新增 Microsoft 帳號")
                .on_press(Message::Login)
                .into(),
        }
    }

    fn view(&self) -> Element<'_, Message> {
        if let Login::Adding(adding) = &self.login {
            return add_account_view(adding);
        }

        let header = row![
            text("Twiliun").size(28),
            space().width(Length::Fill),
            pick_list(ThemeChoice::ALL, Some(self.theme), Message::ThemePicked),
        ]
        .spacing(12);

        let body: Element<_> = match &self.versions {
            Versions::Loading => text("正在取得版本清單").into(),
            Versions::Failed(error) => column![
                text(format!("無法取得版本清單：{error}")),
                button("重試").on_press(Message::Retry),
            ]
            .spacing(12)
            .into(),
            Versions::Loaded(list) => {
                let items = list
                    .iter()
                    .filter(|v| self.show_all || v.is_release())
                    .map(|v| {
                        let style = if self.selected.as_ref() == Some(&v.id) {
                            button::primary
                        } else {
                            button::text
                        };
                        button(text(&v.id))
                            .width(Length::Fill)
                            .style(style)
                            .on_press(Message::Selected(v.id.clone()))
                            .into()
                    });
                column![
                    checkbox(self.show_all)
                        .label("顯示快照和舊版本")
                        .on_toggle(Message::ShowAll),
                    scrollable(column(items)).height(Length::Fill),
                ]
                .spacing(12)
                .into()
            }
        };

        container(column![header, self.account_view(), body, self.install_view()].spacing(16))
            .padding(20)
            .into()
    }
}

fn add_account_view(adding: &Adding) -> Element<'_, Message> {
    let mut content = column![
        text("新增 Microsoft 帳號").size(22),
        button(text("使用 Microsoft 帳號登入").width(Length::Fill).center())
            .padding(12)
            .width(Length::Fill)
            .on_press(Message::BrowserLogin),
        row![rule::horizontal(1), text("或"), rule::horizontal(1)]
            .spacing(12)
            .align_y(Center),
    ]
    .spacing(14)
    .align_x(Center)
    .max_width(420);

    if let Some((code, qr)) = &adding.device {
        content = content
            // 部分手機掃不到反色的 QR 碼，深色主題也維持白底黑格
            .push(qr_code(qr).cell_size(5).style(|_| qr_code::Style {
                cell: Color::BLACK,
                background: Color::WHITE,
            }))
            .push(
                row![
                    text(&code.user_code).size(40).font(Font::MONOSPACE),
                    button("複製").on_press(Message::CopyCode),
                ]
                .spacing(12)
                .align_y(Center),
            )
            .push(
                button(text(&code.verification_uri))
                    .style(button::text)
                    .on_press(Message::OpenLink),
            )
            .push(text("開啟上面的網址或掃描 QR 碼，如果需要請輸入代碼。").size(13));
    } else if adding.error.is_none() {
        content = content.push(text("正在取得登入代碼"));
    }

    if let Some(error) = &adding.error {
        content = content.push(text(error).style(text::danger));
    }

    content = content.push(
        button("取消")
            .style(button::secondary)
            .on_press(Message::CancelLogin),
    );

    scrollable(container(content).center_x(Length::Fill).padding(20)).into()
}
