//! 帳號：還原、新增、切換、移除和頭像。

use std::collections::HashMap;

use iced::Subscription;
use iced::time::{Duration, Instant};
use iced::widget::{
    button, column, container, mouse_area, opaque, qr_code, row, rule, scrollable, space, text,
};
use iced::{Center, Color, Element, Font, Length, Task, clipboard, task};
use twiliun_core::accounts::{self, Accounts};
use twiliun_core::auth::{self, Account, DeviceCode};
use twiliun_core::avatar;

use crate::motion::Motion;
use crate::{App, Place, theme, view};

/// 保存的登入最近一次檢查的結果，沒檢查過的帳號沒有紀錄
#[derive(Clone, Copy, PartialEq)]
enum Status {
    Ok,
    /// 暫時連不上之類的，可以重試
    Failed,
    Expired,
}

#[derive(Default)]
pub struct State {
    status: HashMap<String, Status>,
    /// 正在還原的帳號
    checking: Option<String>,
    /// 正在轉的重新整理圖示：帳號、開始時間、轉到第幾格
    spin: Option<(String, Instant, u8)>,
    list: Accounts,
    pub current: Option<Account>,
    // 換下一個帳號時丟掉 Handle，前一次的還原跟著中止
    restoring: Option<task::Handle>,
    adding: Option<Box<Adding>>,
    faces: HashMap<String, Vec<u8>>,
    menu: bool,
    /// 保存的登入已經失效，要重新登入
    pub expired: bool,
    confirm_remove: Option<String>,
}

impl State {
    pub fn restoring(&self) -> bool {
        self.restoring.is_some()
    }

    pub fn adding(&self) -> bool {
        self.adding.is_some()
    }

    pub fn menu_open(&self) -> bool {
        self.menu
    }

    pub fn close_menu(&mut self) {
        self.menu = false;
        self.confirm_remove = None;
    }
}

// 離開這個畫面時 Handle 被丟棄，背景的登入工作跟著中止
#[derive(Default)]
struct Adding {
    device: Option<(DeviceCode, qr_code::Data)>,
    device_task: Option<task::Handle>,
    browser_task: Option<task::Handle>,
    error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    ToggleMenu,
    Add,
    CancelAdd,
    CodeReceived(Result<DeviceCode, String>),
    BrowserLogin,
    LoggedIn(Result<Account, String>),
    CopyCode,
    OpenLink,
    Switch(String),
    Restored(Result<Option<Account>, String>),
    Refresh(String),
    AskRemove(String),
    KeepAccount,
    Remove(String),
    Removed(Result<(), String>),
    Face(String, Option<Vec<u8>>),
    Spin,
}

const SPIN_STEP: Duration = Duration::from_millis(100);
const SPIN_MIN: Duration = Duration::from_millis(800);

fn wrap(message: Message) -> crate::Message {
    crate::Message::Account(message)
}

impl App {
    /// 啟動時讀帳號清單並還原上次的帳號
    pub fn start_account(&mut self) -> Task<crate::Message> {
        let faces = self.load_accounts();
        // 測試用資料夾沒有帳號時不還原，避免讀到本機舊版保存的權杖
        if std::env::var_os("TWILIUN_DATA_DIR").is_some() && self.account.list.accounts.is_empty() {
            return faces;
        }
        Task::batch([faces, self.restore(None)])
    }

    fn load_accounts(&mut self) -> Task<crate::Message> {
        match accounts::load(&self.data_dir) {
            Ok(list) => self.account.list = list,
            Err(error) => self.error = Some((Place::Account, error)),
        }
        let missing = self
            .account
            .list
            .accounts
            .iter()
            .filter(|a| !self.account.faces.contains_key(&a.uuid));
        Task::batch(missing.map(|a| {
            let uuid = a.uuid.clone();
            Task::perform(
                avatar::face(self.data_dir.clone(), uuid.clone()),
                move |face| wrap(Message::Face(uuid.clone(), face)),
            )
        }))
    }

    fn restore(&mut self, uuid: Option<String>) -> Task<crate::Message> {
        self.account.checking = uuid.clone().or_else(|| self.account.list.selected.clone());
        self.account.spin = self
            .account
            .checking
            .clone()
            .map(|uuid| (uuid, Instant::now(), 0));
        let restore = auth::restore_login(self.data_dir.clone(), uuid);
        let (task, handle) = Task::perform(restore, |r| wrap(Message::Restored(r))).abortable();
        self.account.restoring = Some(handle.abort_on_drop());
        task
    }

    pub fn update_account(&mut self, message: Message) -> Task<crate::Message> {
        match message {
            Message::Spin => {
                if let Some((uuid, started, turn)) = &mut self.account.spin {
                    *turn = (*turn + 1) % 4;
                    // 檢查很快結束時也至少轉滿兩圈
                    if self.account.checking.as_ref() != Some(uuid) && started.elapsed() >= SPIN_MIN
                    {
                        self.account.spin = None;
                    }
                }
            }
            Message::ToggleMenu => {
                self.account.menu = !self.account.menu;
                self.account.confirm_remove = None;
            }
            Message::Add => {
                self.account.close_menu();
                self.animate();
                let (task, handle) = Task::perform(auth::request_device_code(), |r| {
                    wrap(Message::CodeReceived(r))
                })
                .abortable();
                self.account.adding = Some(Box::new(Adding {
                    device_task: Some(handle.abort_on_drop()),
                    ..Adding::default()
                }));
                return task;
            }
            Message::CancelAdd => {
                self.account.adding = None;
                self.animate();
            }
            Message::CodeReceived(result) => {
                let data_dir = self.data_dir.clone();
                let Some(adding) = &mut self.account.adding else {
                    return Task::none();
                };
                match result {
                    Ok(code) => {
                        // otc 參數讓掃描 QR 碼後不用再輸入代碼
                        let link = format!("{}?otc={}", code.verification_uri, code.user_code);
                        match qr_code::Data::new(link) {
                            Ok(qr) => adding.device = Some((code.clone(), qr)),
                            Err(error) => adding.error = Some(error.to_string()),
                        }
                        let login = auth::finish_login(data_dir, code);
                        let (task, handle) =
                            Task::perform(login, |r| wrap(Message::LoggedIn(r))).abortable();
                        adding.device_task = Some(handle.abort_on_drop());
                        return task;
                    }
                    Err(error) => adding.error = Some(error),
                }
            }
            Message::BrowserLogin => {
                let data_dir = self.data_dir.clone();
                if let Some(adding) = &mut self.account.adding {
                    adding.error = None;
                    let login = auth::browser_login(data_dir, |url| {
                        // 開不起來時，仍可用下面的代碼登入
                        let _ = open::that_detached(url);
                    });
                    let (task, handle) =
                        Task::perform(login, |r| wrap(Message::LoggedIn(r))).abortable();
                    adding.browser_task = Some(handle.abort_on_drop());
                    return task;
                }
            }
            Message::LoggedIn(Ok(account)) => {
                self.account.adding = None;
                self.animate();
                self.account.status.insert(account.uuid.clone(), Status::Ok);
                self.account.expired = false;
                self.account.restoring = None;
                self.account.current = Some(account);
                self.error = None;
                return self.load_accounts();
            }
            Message::LoggedIn(Err(error)) => {
                if let Some(adding) = &mut self.account.adding {
                    adding.error = Some(error);
                }
            }
            Message::CopyCode => {
                if let Some((code, _)) =
                    self.account.adding.as_ref().and_then(|a| a.device.as_ref())
                {
                    return clipboard::write(code.user_code.clone());
                }
            }
            Message::OpenLink => {
                if let Some((code, _)) = self.account.adding.as_ref().and_then(|a| a.device.as_ref())
                    // 只開 https 網址，回應內容不直接交給系統執行
                    && code.verification_uri.starts_with("https://")
                {
                    // 開不起來時，畫面上仍有網址可以手動輸入
                    let _ = open::that_detached(&code.verification_uri);
                }
            }
            Message::Switch(uuid) => {
                self.account.close_menu();
                if self
                    .account
                    .current
                    .as_ref()
                    .is_some_and(|a| a.uuid == uuid)
                {
                    return Task::none();
                }
                self.error = accounts::select(&self.data_dir, &uuid)
                    .err()
                    .map(|e| (Place::Account, e));
                if self.error.is_none() {
                    self.account.expired = false;
                    self.account.current = None;
                    let faces = self.load_accounts();
                    return Task::batch([faces, self.restore(Some(uuid))]);
                }
            }
            Message::Restored(result) => {
                self.account.restoring = None;
                let target = self.account.checking.take();
                let status = match &result {
                    Ok(Some(_)) => Status::Ok,
                    Ok(None) => Status::Expired,
                    Err(_) => Status::Failed,
                };
                if let Some(uuid) = target.clone() {
                    self.account.status.insert(uuid, status);
                }
                match result {
                    Ok(Some(account)) => {
                        self.account.expired = false;
                        self.account.current = Some(account);
                    }
                    // 檢查別的帳號失效時，目前登入的帳號不受影響
                    Ok(None) if target == self.account.list.selected => {
                        self.account.expired = target.is_some();
                        self.account.current = None;
                    }
                    Ok(None) => {}
                    // 網路問題之類的，帳號留著可以重試
                    Err(error) => self.error = Some((Place::Account, error)),
                }
                return self.load_accounts();
            }
            Message::Refresh(uuid) => {
                self.error = None;
                return self.restore(Some(uuid));
            }
            Message::AskRemove(uuid) => self.account.confirm_remove = Some(uuid),
            Message::KeepAccount => self.account.confirm_remove = None,
            Message::Remove(uuid) => {
                self.account.close_menu();
                if self
                    .account
                    .current
                    .as_ref()
                    .is_some_and(|a| a.uuid == uuid)
                {
                    self.account.current = None;
                }
                self.account.restoring = None;
                self.account.status.remove(&uuid);
                let remove = accounts::remove(self.data_dir.clone(), uuid);
                return Task::perform(remove, |r| wrap(Message::Removed(r)));
            }
            Message::Removed(result) => {
                self.error = result.err().map(|e| (Place::Account, e));
                let faces = self.load_accounts();
                // 移除的是目前的帳號時，換成清單裡選到的下一個
                if self.account.current.is_none()
                    && !self.account.expired
                    && self.account.list.selected.is_some()
                {
                    return Task::batch([faces, self.restore(None)]);
                }
                return faces;
            }
            Message::Face(uuid, face) => {
                if let Some(face) = face {
                    self.account.faces.insert(uuid, face);
                }
            }
        }
        Task::none()
    }

    /// 清單裡目前選的帳號
    pub fn selected_account(&self) -> Option<&str> {
        let list = &self.account.list;
        list.accounts
            .iter()
            .map(|a| a.uuid.as_str())
            .find(|uuid| Some(*uuid) == list.selected.as_deref())
    }

    fn face<'a>(&self, uuid: Option<&str>, size: f32) -> Element<'a, crate::Message> {
        let face = uuid.and_then(|u| self.account.faces.get(u));
        theme::face(face.map(Vec::as_slice), size)
    }

    /// 狀態燈。顏色之外另有提示文字
    fn status_dot<'a>(&self, uuid: &str) -> Element<'a, crate::Message> {
        let t = self.t();
        let status = self.account.status.get(uuid).copied();
        let label = match status {
            Some(Status::Ok) => t.status_ok,
            Some(Status::Failed) => t.status_failed,
            Some(Status::Expired) => t.sign_in_again,
            None => t.status_unknown,
        };
        let dot = container(space())
            .width(12)
            .height(12)
            .style(move |theme: &iced::Theme| {
                let palette = theme.palette();
                let color = match status {
                    Some(Status::Ok) => palette.success,
                    Some(Status::Failed) => palette.warning,
                    Some(Status::Expired) => palette.danger,
                    None => palette.text.scale_alpha(0.4),
                };
                container::Style {
                    background: Some(color.into()),
                    ..container::Style::default()
                }
            });
        view::tip(dot, label)
    }

    /// 有圖示在轉時才定時更新畫面
    pub fn spin_ticks(&self) -> Subscription<crate::Message> {
        match self.account.spin {
            Some(_) => iced::time::every(SPIN_STEP).map(|_| wrap(Message::Spin)),
            None => Subscription::none(),
        }
    }

    fn reload_button<'a>(&'a self, uuid: &str) -> Element<'a, crate::Message> {
        let turn = match &self.account.spin {
            Some((spinning, _, turn)) if spinning == uuid => *turn,
            _ => 0,
        };
        view::tip(
            view::secondary(theme::spinning(theme::Icon::Reload, 24.0, theme::ink, turn))
                .padding(8)
                .on_press_maybe(
                    (!self.account.restoring()).then(|| wrap(Message::Refresh(uuid.to_owned()))),
                )
                .block(),
            self.t().refresh,
        )
    }

    /// 右上角的狀態燈、頭像、遊戲 ID 和重新整理
    pub fn account_button(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let current = self.account.current.as_ref();
        let selected = self
            .account
            .list
            .accounts
            .iter()
            .find(|a| Some(&a.uuid) == self.account.list.selected.as_ref());
        let name = match current {
            Some(account) => account.name.as_str(),
            None if self.account.restoring() => t.signing_in,
            None => selected.map_or(t.sign_in, |a| a.name.as_str()),
        };
        let uuid = current
            .map(|a| a.uuid.as_str())
            .or_else(|| selected.map(|a| a.uuid.as_str()));
        let menu = view::secondary(
            row![self.face(uuid, 24.0), text(name)]
                .spacing(8)
                .align_y(Center),
        )
        .on_press(wrap(Message::ToggleMenu))
        .block();
        row![uuid.map(|u| self.status_dot(u))]
            .push(menu)
            .push(uuid.map(|u| self.reload_button(u)))
            .spacing(8)
            .align_y(Center)
            .into()
    }

    /// 帳號清單浮在畫面右上角，點外面關閉
    pub fn account_menu(&self) -> Element<'_, crate::Message> {
        let t = self.t();
        let mut list = column![].spacing(8);
        for account in &self.account.list.accounts {
            let uuid = &account.uuid;
            let row: Element<_> = if self.account.confirm_remove.as_ref() == Some(uuid) {
                column![
                    text((t.confirm_remove)(&account.name)),
                    row![
                        button(t.remove)
                            .style(theme::danger_button)
                            .on_press(wrap(Message::Remove(uuid.clone())))
                            .block(),
                        view::secondary(t.keep)
                            .on_press(wrap(Message::KeepAccount))
                            .block(),
                    ]
                    .spacing(8),
                ]
                .spacing(8)
                .into()
            } else {
                let selected = self.account.list.selected.as_ref() == Some(uuid);
                row![
                    self.status_dot(uuid),
                    button(
                        row![self.face(Some(uuid), 24.0), text(&account.name)]
                            .spacing(8)
                            .align_y(Center)
                    )
                    .width(Length::Fill)
                    .style(theme::list_item(selected))
                    .on_press(wrap(Message::Switch(uuid.clone())))
                    .smooth(),
                    self.reload_button(uuid),
                    view::tip(
                        view::icon_button(theme::Icon::Trash)
                            .on_press(wrap(Message::AskRemove(uuid.clone())))
                            .block(),
                        t.remove,
                    ),
                ]
                .spacing(8)
                .align_y(Center)
                .into()
            };
            list = list.push(row);
        }
        list = list.push(
            view::secondary(
                row![
                    theme::icon(theme::Icon::Plus, 24.0, theme::ink),
                    t.add_account
                ]
                .spacing(8)
                .align_y(Center),
            )
            .width(Length::Fill)
            .on_press(wrap(Message::Add))
            .block(),
        );
        let panel = container(list)
            .padding(12)
            .width(420)
            .style(theme::slot)
            .appear();
        opaque(
            mouse_area(
                container(opaque(panel))
                    .align_right(Length::Fill)
                    .height(Length::Fill)
                    .padding(iced::Padding {
                        top: 76.0,
                        right: 24.0,
                        ..iced::Padding::ZERO
                    }),
            )
            .on_press(wrap(Message::ToggleMenu)),
        )
    }

    pub fn account_warning(&self) -> Option<&'static str> {
        self.account
            .current
            .as_ref()
            .filter(|a| !a.remembered)
            .map(|_| self.t().not_remembered)
    }

    pub fn add_account_view(&self) -> Option<Element<'_, crate::Message>> {
        let t = self.t();
        let adding = self.account.adding.as_ref()?;
        let mut content = column![
            text(t.add_account).size(theme::TEXT_TITLE),
            button(text(t.browser_login).width(Length::Fill).center())
                .padding(12)
                .width(Length::Fill)
                .style(theme::primary_button)
                .on_press(wrap(Message::BrowserLogin))
                .block(),
            row![
                rule::horizontal(1).style(theme::divider),
                text(t.or),
                rule::horizontal(1).style(theme::divider)
            ]
            .spacing(12)
            .align_y(Center),
        ]
        .spacing(16)
        .align_x(Center)
        .max_width(560);

        if let Some((code, qr)) = &adding.device {
            content = content
                // 部分手機掃不到反色的 QR 碼，深色主題也維持白底黑格
                .push(qr_code(qr).cell_size(5).style(|_| qr_code::Style {
                    cell: Color::BLACK,
                    background: Color::WHITE,
                }))
                .push(
                    row![
                        text(&code.user_code)
                            .size(theme::TEXT_HERO)
                            .font(Font::MONOSPACE),
                        view::secondary(t.copy)
                            .on_press(wrap(Message::CopyCode))
                            .block(),
                    ]
                    .spacing(12)
                    .align_y(Center),
                )
                .push(
                    button(text(&code.verification_uri))
                        .style(theme::link_button)
                        .on_press(wrap(Message::OpenLink))
                        .smooth(),
                )
                .push(text(t.device_hint).style(theme::muted));
        } else if adding.error.is_none() {
            content = content.push(text(t.getting_code).style(theme::muted));
        }
        if let Some(error) = &adding.error {
            content = content.push(view::error_box(error));
        }
        content = content
            .push(
                view::secondary(t.cancel)
                    .on_press(wrap(Message::CancelAdd))
                    .block(),
            )
            .push(space().height(8));

        Some(
            scrollable(container(content).center_x(Length::Fill).padding(24))
                .style(theme::scroll)
                .into(),
        )
    }
}
