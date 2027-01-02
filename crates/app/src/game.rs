//! 同步、下載、啟動、關閉和日誌。

use std::fs::File;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::{Task, task};
use tokio::process::Child;
use twiliun_core::auth::{self, Account};
use twiliun_core::install::{self, Plan};
use twiliun_core::instances::Instance;
use twiliun_core::launch::{self, GameEvent, Launch};
use twiliun_core::limits::Limits;
use twiliun_core::loader::{self, Loader};
use twiliun_core::{pack, versions};

use crate::{App, Place, account, blocking, logs};

/// 送出關閉要求後等這麼久，還沒結束就請玩家自己關
const CLOSE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
pub enum Stage {
    #[default]
    Idle,
    Preparing {
        _task: task::Handle,
    },
    Downloading {
        done: usize,
        total: usize,
        launch: Box<Launch>,
        installer: Option<Loader>,
        _task: task::Handle,
    },
    InstallingLoader {
        _task: task::Handle,
    },
    Starting,
    Running {
        pid: Option<u32>,
    },
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Restart {
    #[default]
    No,
    /// 已經要求遊戲關閉
    Closing,
    /// 遊戲沒有在時限內結束
    Stuck,
    /// 遊戲結束了，套用完變更就重新啟動
    Applying,
}

#[derive(Default)]
pub struct State {
    pub stage: Stage,
    pub restart: Restart,
    /// 第幾次要求關閉，過期的逾時通知忽略
    attempt: u32,
    /// 上次遊戲正常結束
    pub closed: bool,
    /// 目前或剛結束的那次遊戲
    pub started: Option<u64>,
    log: Option<File>,
    /// 這次遊戲有設資源上限
    limited: bool,
    pub lines: Vec<String>,
    /// 紀錄畫面的搜尋字串
    pub search: String,
    /// 紀錄畫面選的那次遊戲和內容
    pub viewing: Option<(u64, Vec<String>)>,
    /// 有紀錄的各次遊戲，新的在前
    pub runs: Vec<u64>,
}

impl State {
    pub fn running(&self) -> bool {
        matches!(self.stage, Stage::Starting | Stage::Running { .. })
    }

    /// 正在改動遊戲資料夾
    pub fn preparing(&self) -> bool {
        matches!(
            self.stage,
            Stage::Preparing { .. } | Stage::Downloading { .. } | Stage::InstallingLoader { .. }
        )
    }

    pub fn idle(&self) -> bool {
        matches!(self.stage, Stage::Idle)
    }

    fn line(&mut self, line: String) {
        if let Some(file) = &mut self.log
            && writeln!(file, "{line}").is_err()
        {
            // 磁碟滿了之類的情況，之後的行只留在畫面上
            self.log = None;
        }
        self.lines.push(line);
        if self.lines.len() > logs::LINES {
            self.lines.remove(0);
        }
    }
}

type Spawned = (Arc<Mutex<Option<Child>>>, Account);

#[derive(Debug, Clone)]
pub enum Message {
    Play,
    /// 啟動前換發存取權杖的結果
    Renewed(Result<Option<Account>, String>),
    Cancel,
    Planned(Result<Box<(Instance, Plan)>, String>),
    Downloaded(Result<(), String>),
    LoaderInstalled(Result<Box<Launch>, String>),
    Spawned(Result<Spawned, String>),
    Event(GameEvent),
    Restart,
    CloseFailed(Result<(), String>),
    CloseTimeout(u32),
    ViewLog(u64),
    SearchLog(String),
    /// 清單和選到那一次的內容
    LogsLoaded(Vec<u64>, Option<(u64, Result<Vec<String>, String>)>),
}

fn wrap(message: Message) -> crate::Message {
    crate::Message::Game(message)
}

impl App {
    fn fail(&mut self, error: String) -> Task<crate::Message> {
        self.game.stage = Stage::Idle;
        self.game.restart = Restart::No;
        self.error = Some((Place::Home, error));
        Task::none()
    }

    /// 存取權杖沒有期限欄位，可能已經過期，保存的帳號每次啟動前都換一張
    fn play(&mut self) -> Task<crate::Message> {
        if !self.game.idle() || self.working {
            return Task::none();
        }
        let Some(account) = &self.account.current else {
            return Task::none();
        };
        // 沒保存的帳號換不了，直接用手上的
        if !account.remembered {
            return self.prepare();
        }
        self.error = None;
        self.game.closed = false;
        let renew = auth::restore_login(self.data_dir.clone(), Some(account.uuid.clone()));
        let (task, handle) = Task::perform(renew, |r| wrap(Message::Renewed(r))).abortable();
        self.game.stage = Stage::Preparing {
            _task: handle.abort_on_drop(),
        };
        task
    }

    fn prepare(&mut self) -> Task<crate::Message> {
        let Some(instance) = self.instance.clone() else {
            return Task::none();
        };
        let game_dir = match self.game_dir() {
            Ok(dir) => dir,
            Err(error) => return self.fail(error),
        };
        self.error = None;
        self.game.closed = false;
        let data_dir = self.data_dir.clone();
        let missing = self.t().version_missing;
        let prepare = async move {
            let client = install::client()?;
            // 玩家選的其他版本不套伺服器設定
            let instance = if instance.twiliscence {
                pack::sync(client.clone(), data_dir.clone(), instance).await?
            } else {
                instance
            };
            let manifest = versions::fetch_manifest()
                .await
                .map_err(|e| e.to_string())?;
            let version = manifest
                .versions
                .into_iter()
                .find(|v| v.id == instance.version)
                .ok_or_else(|| missing(&instance.version))?;
            let loader = instance.loader.clone();
            let plan = install::plan(client, version, data_dir, game_dir, loader).await?;
            Ok(Box::new((instance, plan)))
        };
        let (task, handle) = Task::perform(prepare, |r| wrap(Message::Planned(r))).abortable();
        self.game.stage = Stage::Preparing {
            _task: handle.abort_on_drop(),
        };
        task
    }

    fn install_loader(&mut self, launch: Launch, loader: Loader) -> Task<crate::Message> {
        let client = match install::client() {
            Ok(client) => client,
            Err(error) => return self.fail(error),
        };
        let install = loader::install(client, launch, loader);
        let install = async move { install.await.map(Box::new) };
        let (task, handle) =
            Task::perform(install, |r| wrap(Message::LoaderInstalled(r))).abortable();
        self.game.stage = Stage::InstallingLoader {
            _task: handle.abort_on_drop(),
        };
        task
    }

    fn spawn(&mut self, mut launch: Launch) -> Task<crate::Message> {
        let Some(account) = self.account.current.clone() else {
            self.game.stage = Stage::Idle;
            return Task::none();
        };
        let memory = self
            .instance
            .as_ref()
            .map_or(twiliun_core::instances::DEFAULT_MEMORY_GB, |i| i.memory_gb);
        launch.join_server(self.server());
        let limits = self.instance.as_ref().map(|i| i.limits).unwrap_or_default();
        self.game.limited = limits != Limits::default();
        self.game.stage = Stage::Starting;
        let spawn = blocking(move || {
            let child = launch::spawn(&launch, &account, memory, &limits)?;
            Ok((Arc::new(Mutex::new(Some(child))), account))
        });
        Task::perform(spawn, |r| wrap(Message::Spawned(r)))
    }

    pub fn update_game(&mut self, message: Message) -> Task<crate::Message> {
        match message {
            Message::Play => return self.play(),
            Message::Renewed(result) => {
                // 取消後才到的結果忽略
                if !matches!(self.game.stage, Stage::Preparing { .. }) {
                    return Task::none();
                }
                match result {
                    Ok(Some(account)) => {
                        self.account.current = Some(account);
                        return self.prepare();
                    }
                    Ok(None) => {
                        self.game.stage = Stage::Idle;
                        self.account.current = None;
                        self.account.expired = true;
                        // 帳號已經從清單移除
                        return self.update_account(account::Message::Removed(Ok(())));
                    }
                    Err(error) => return self.fail(error),
                }
            }
            Message::SearchLog(search) => self.game.search = search,
            Message::Cancel => {
                if self.game.preparing() {
                    self.game.stage = Stage::Idle;
                }
                // 取消重新啟動，遊戲照常執行
                if self.game.restart != Restart::Applying {
                    self.game.restart = Restart::No;
                }
            }
            Message::Planned(result) => {
                // 取消後才到的結果忽略
                if !matches!(self.game.stage, Stage::Preparing { .. }) {
                    return Task::none();
                }
                let (instance, plan) = match result {
                    Ok(planned) => *planned,
                    Err(error) => return self.fail(error),
                };
                self.instance = Some(instance);
                let reload = self.reload();
                let client = match install::client() {
                    Ok(client) => client,
                    Err(error) => return self.fail(error),
                };
                let total = plan.files.len();
                let download = install::download_all(client, plan.files);
                let (task, handle) =
                    Task::run(download, |r| wrap(Message::Downloaded(r))).abortable();
                self.game.stage = Stage::Downloading {
                    done: 0,
                    total,
                    launch: Box::new(plan.launch),
                    installer: plan.installer,
                    _task: handle.abort_on_drop(),
                };
                // 同步後伺服器設定可能更新了
                return Task::batch([reload, task, self.fetch_pack()]);
            }
            // 第一個錯誤就停止，已下載的檔案保留，重試時跳過
            Message::Downloaded(Err(error)) => {
                if self.game.preparing() {
                    return self.fail(error);
                }
            }
            Message::Downloaded(Ok(())) => {
                if let Stage::Downloading {
                    done,
                    total,
                    launch,
                    installer,
                    ..
                } = &mut self.game.stage
                {
                    *done += 1;
                    if done == total {
                        let launch = launch.clone();
                        return match installer.take() {
                            Some(loader) => self.install_loader(*launch, loader),
                            None => self.spawn(*launch),
                        };
                    }
                }
            }
            Message::LoaderInstalled(result) => {
                if matches!(self.game.stage, Stage::InstallingLoader { .. }) {
                    return match result {
                        Ok(launch) => self.spawn(*launch),
                        Err(error) => self.fail(error),
                    };
                }
            }
            Message::Spawned(Err(error)) => return self.fail(error),
            Message::Spawned(Ok((child, account))) => {
                let Some(child) = child.lock().ok().and_then(|mut c| c.take()) else {
                    return Task::none();
                };
                self.game.stage = Stage::Running { pid: child.id() };
                self.game.lines.clear();
                let started = logs::now();
                self.game.started = Some(started);
                match logs::create(&self.data_dir, started) {
                    Ok(file) => self.game.log = Some(file),
                    Err(error) => self.error = Some((Place::Home, error.to_string())),
                }
                return Task::run(launch::events(child, &account), |e| wrap(Message::Event(e)));
            }
            Message::Event(GameEvent::Line(line)) => self.game.line(line),
            Message::Event(GameEvent::Exited(result)) => return self.exited(result),
            Message::Restart => {
                let Stage::Running { pid: Some(pid) } = self.game.stage else {
                    return Task::none();
                };
                self.error = None;
                self.game.restart = Restart::Closing;
                self.game.attempt += 1;
                let attempt = self.game.attempt;
                let close = blocking(move || launch::request_close(pid));
                let timeout = async move { tokio::time::sleep(CLOSE_TIMEOUT).await };
                return Task::batch([
                    Task::perform(close, |r| wrap(Message::CloseFailed(r))),
                    Task::perform(timeout, move |()| wrap(Message::CloseTimeout(attempt))),
                ]);
            }
            Message::CloseFailed(result) => {
                if result.is_err() && self.game.restart == Restart::Closing {
                    self.game.restart = Restart::Stuck;
                }
            }
            Message::CloseTimeout(attempt) => {
                if attempt == self.game.attempt && self.game.restart == Restart::Closing {
                    self.game.restart = Restart::Stuck;
                }
            }
            Message::ViewLog(started) => return self.load_logs(Some(started)),
            Message::LogsLoaded(runs, viewing) => {
                self.game.runs = runs;
                self.game.viewing = match viewing {
                    Some((started, Ok(lines))) => Some((started, lines)),
                    Some((_, Err(error))) => {
                        self.error = Some((Place::Content, error));
                        None
                    }
                    None => None,
                };
            }
        }
        Task::none()
    }

    fn exited(&mut self, result: Result<Option<i32>, String>) -> Task<crate::Message> {
        let t = self.t();
        self.game.stage = Stage::Idle;
        let restarting = self.game.restart != Restart::No;
        let failure = match result {
            Ok(Some(0)) => None,
            // 要求關閉後，Linux 和 macOS 的 Java 以 143 結束
            Ok(Some(143)) if restarting => None,
            Ok(Some(code)) => Some((t.exit_code)(code)),
            Ok(None) if restarting => None,
            Ok(None) => Some(t.game_killed.to_owned()),
            Err(error) => Some(error),
        };
        self.game
            .line(failure.clone().unwrap_or_else(|| t.game_closed.to_owned()));
        self.game.log = None;
        self.game.closed = failure.is_none();
        if let Some(mut failure) = failure {
            if self.game.limited {
                failure = format!("{failure}\n{}", t.limit_hint);
            }
            self.error = Some((Place::Home, failure));
        }
        if restarting {
            self.game.restart = Restart::Applying;
        }
        let jobs = std::mem::take(&mut self.pending);
        let run = self.run(jobs);
        // 有工作在跑時，做完會一起重讀
        let reload = if self.working {
            Task::none()
        } else {
            self.reload()
        };
        Task::batch([run, reload, self.after_jobs(), self.measure_disk()])
    }

    /// 變更套用完才重新啟動
    pub fn after_jobs(&mut self) -> Task<crate::Message> {
        if self.game.restart != Restart::Applying || self.working {
            return Task::none();
        }
        self.game.restart = Restart::No;
        // 套用失敗時停下來，讓玩家看錯誤
        if matches!(self.error, Some((Place::Content, _))) {
            self.screen = crate::Screen::Chest;
            return Task::none();
        }
        self.play()
    }

    pub fn open_logs(&mut self) -> Task<crate::Message> {
        self.load_logs(self.game.viewing.as_ref().map(|v| v.0))
    }

    /// 在背景讀清單和其中一次的內容，沒指定就讀最新的
    fn load_logs(&self, shown: Option<u64>) -> Task<crate::Message> {
        let data_dir = self.data_dir.clone();
        let load = blocking(move || {
            let runs = logs::list(&data_dir);
            let viewing = shown
                .or_else(|| runs.first().copied())
                .map(|started| (started, logs::read(&data_dir, started)));
            Ok((runs, viewing))
        });
        Task::perform(load, |result| {
            let (runs, viewing) = result.unwrap_or_default();
            wrap(Message::LogsLoaded(runs, viewing))
        })
    }
}
