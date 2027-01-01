//! 畫面。狀態和事件處理在 main.rs。

use super::*;
use iced::widget::column;

impl App {
    fn install_view(&self) -> Element<'_, Message> {
        let button_row = |status: String| {
            let signed_in = matches!(self.login, Login::SignedIn(_));
            let instance = self.selected_instance();
            let label = match instance {
                _ if !signed_in => "請先登入".to_owned(),
                Some(instance) => format!("啟動 {}", instance.name),
                None => "先新增實例".to_owned(),
            };
            let ready = signed_in && instance.is_some();
            let memory = instance.map(|i| Memory(i.memory_gb));
            row![text(status).width(Length::Fill)]
                .push(memory.map(|m| pick_list(Memory::ALL, Some(m), Message::MemoryPicked)))
                .push(button(text(label)).on_press_maybe(ready.then_some(Message::Play)))
                .spacing(12)
                .align_y(Center)
        };
        let cancel = || button("取消").on_press(Message::CancelInstall);

        match &self.install {
            Install::Idle => button_row(String::new()).into(),
            Install::Running => text("遊戲執行中").into(),
            Install::Finished(message) | Install::Failed(message) => {
                button_row(message.clone()).into()
            }
            Install::InstallingLoader { .. } => row![
                text("正在安裝模組載入器，第一次需要幾分鐘").width(Length::Fill),
                cancel()
            ]
            .spacing(12)
            .align_y(Center)
            .into(),
            Install::Syncing { .. } => row![
                text("正在同步 Twiliscence 模組").width(Length::Fill),
                cancel()
            ]
            .spacing(12)
            .align_y(Center)
            .into(),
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
                text(if account.remembered {
                    format!("已登入：{}", account.name)
                } else {
                    format!("已登入：{} (無法保存，下次要重新登入)", account.name)
                })
                .width(Length::Fill),
                button("登出").on_press(Message::Logout),
            ]
            .spacing(12)
            .into(),
            Login::Restoring { .. } => text("正在登入").into(),
            Login::SignedOut(error) => row![button("新增 Microsoft 帳號").on_press(Message::Login)]
                .push(error.as_deref().map(|e| text(e).width(Length::Fill)))
                .spacing(12)
                .align_y(Center)
                .into(),
            // 這個狀態由 add_account_view 顯示整個畫面
            Login::Adding(_) => space().into(),
        }
    }

    fn log_view(&self) -> Element<'_, Message> {
        let lines = column(self.log.iter().map(|line| text(line).size(12).into()));
        let mut content = column![
            scrollable(lines)
                .anchor_bottom()
                .width(Length::Fill)
                .height(Length::Fill)
        ]
        .spacing(12);
        if !matches!(self.install, Install::Running) {
            content = content.push(button("返回實例清單").on_press(Message::CloseLog));
        }
        content.into()
    }

    pub(super) fn view(&self) -> Element<'_, Message> {
        if let Login::Adding(adding) = &self.login {
            return add_account_view(adding);
        }

        let header = row![
            text("Twiliun").size(28),
            space().width(Length::Fill),
            pick_list(
                ThemeOption::ALL,
                Some(ThemeOption(self.settings.theme)),
                Message::ThemePicked
            ),
        ]
        .spacing(12);

        let show_log = !self.log.is_empty() || matches!(self.install, Install::Running);
        let body = if show_log {
            self.log_view()
        } else if let Some(name) = &self.new_name {
            self.new_instance_view(name)
        } else {
            self.instances_view()
        };

        let card = |content| {
            container(content)
                .padding(12)
                .width(Length::Fill)
                .style(theme::panel)
        };
        let mut content = column![
            header,
            card(self.account_view()),
            card(body).height(Length::Fill)
        ]
        .spacing(12);
        if let Some(notice) = &self.notice {
            content = content.push(text(notice).style(text::danger));
        }
        if self.new_name.is_none() {
            content = content.push(card(self.install_view()));
        }

        container(content).padding(20).into()
    }

    fn instances_view(&self) -> Element<'_, Message> {
        let items = self.instances.iter().map(|instance| {
            let style = if self.instance.as_ref() == Some(&instance.id) {
                button::primary
            } else {
                button::text
            };
            button(row![
                text(&instance.name).width(Length::Fill),
                text(match &instance.loader {
                    Some(loader) => format!("{} {}", instance.version, loader.kind()),
                    None => instance.version.clone(),
                }),
            ])
            .width(Length::Fill)
            .style(style)
            .on_press(Message::InstancePicked(instance.id.clone()))
            .into()
        });

        let selected = self.selected_instance();
        let has_twiliscence = self.instances.iter().any(|i| i.twiliscence);
        let mut actions = row![button("新增實例").on_press(Message::NewInstance)]
            .push(
                (!has_twiliscence)
                    .then(|| button("加入 Twiliscence").on_press(Message::AddTwiliscence)),
            )
            .push(space().width(Length::Fill))
            .spacing(12)
            .align_y(Center);
        match selected {
            Some(instance) if self.confirm_delete => {
                actions = actions
                    .push(text(format!(
                        "把 {} 和裡面的世界移到資源回收筒？",
                        instance.name
                    )))
                    .push(
                        button("刪除")
                            .style(button::danger)
                            .on_press(Message::Delete),
                    )
                    .push(button("保留").on_press(Message::CancelDelete));
            }
            Some(_) => {
                actions = actions
                    .push(
                        button("開啟資料夾")
                            .style(button::secondary)
                            .on_press(Message::OpenFolder),
                    )
                    .push(
                        button("刪除")
                            .style(button::secondary)
                            .on_press_maybe((!self.busy()).then_some(Message::AskDelete)),
                    );
            }
            None => {}
        }

        column![actions, scrollable(column(items)).height(Length::Fill)]
            .spacing(12)
            .into()
    }

    fn new_instance_view<'a>(&'a self, name: &'a str) -> Element<'a, Message> {
        let versions: Element<_> = match &self.versions {
            Versions::Loading => text("正在取得版本清單").height(Length::Fill).into(),
            Versions::Failed(error) => column![
                text(format!("無法取得版本清單：{error}")),
                button("重試").on_press(Message::Retry),
            ]
            .spacing(12)
            .height(Length::Fill)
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

        column![
            text_input("實例名稱，留空就用版本號", name).on_input(Message::NameChanged),
            versions,
            row![
                pick_list(
                    LoaderChoice::ALL,
                    Some(self.new_loader),
                    Message::LoaderPicked
                ),
                space().width(Length::Fill),
                button("取消")
                    .style(button::secondary)
                    .on_press(Message::CancelCreate),
                button("建立").on_press_maybe(
                    (self.selected.is_some() && !self.creating).then_some(Message::CreateInstance),
                ),
            ]
            .spacing(12)
            .align_y(Center),
        ]
        .spacing(12)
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
