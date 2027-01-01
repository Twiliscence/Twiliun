//! 組出啟動參數並執行遊戲。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use futures::stream::{self, Stream, StreamExt};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Child;

use crate::auth::Account;
use crate::install::{Rule, allowed};
use crate::limits::{self, Limits};

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Arguments {
    pub game: Vec<Argument>,
    pub jvm: Vec<Argument>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Argument {
    Plain(String),
    Conditional { rules: Vec<Rule>, value: Value },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(crate) enum Value {
    One(String),
    Many(Vec<String>),
}

impl Arguments {
    /// 1.12 以前的版本只提供遊戲參數字串
    pub(crate) fn legacy(game: &str) -> Self {
        let plain = |s: &str| Argument::Plain(s.to_owned());
        let mut jvm = vec![
            plain("-Djava.library.path=${natives_directory}"),
            plain("-cp"),
            plain("${classpath}"),
        ];
        if cfg!(target_os = "macos") {
            jvm.push(plain("-XstartOnFirstThread"));
        }
        Self {
            game: game.split_whitespace().map(plain).collect(),
            jvm,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct LegacyAssets {
    pub target: PathBuf,
    /// (原始檔名, 雜湊檔路徑)
    pub files: Vec<(String, PathBuf)>,
}

#[derive(Debug, Clone)]
pub struct Launch {
    pub(crate) java: PathBuf,
    pub(crate) main_class: String,
    pub(crate) arguments: Arguments,
    pub(crate) classpath: Vec<PathBuf>,
    pub(crate) natives: Vec<PathBuf>,
    pub(crate) natives_dir: PathBuf,
    pub(crate) libraries_dir: PathBuf,
    pub(crate) assets_dir: PathBuf,
    pub(crate) asset_index: String,
    pub(crate) legacy_assets: Option<LegacyAssets>,
    pub(crate) game_dir: PathBuf,
    pub(crate) version: String,
    pub(crate) version_type: String,
}

impl Launch {
    /// 啟動後直接連進伺服器
    pub fn join_server(&mut self, server: &str) {
        // 1.20 起用 --quickPlayMultiplayer，之前的版本用 --server
        let arguments = if self.asset_index.parse::<u32>().is_ok_and(|id| id >= 5) {
            vec!["--quickPlayMultiplayer".to_owned(), server.to_owned()]
        } else {
            let (host, port) = server.rsplit_once(':').unwrap_or((server, "25565"));
            ["--server", host, "--port", port]
                .map(str::to_owned)
                .to_vec()
        };
        self.arguments
            .game
            .extend(arguments.into_iter().map(Argument::Plain));
    }
}

#[derive(Debug, Clone)]
pub enum GameEvent {
    Line(String),
    Exited(Result<Option<i32>, String>),
}

/// 把 ${名稱} 換成實際的值，沒有對應值的換成空字串。
fn substitute(argument: &str, values: &HashMap<&str, String>) -> String {
    let mut result = String::new();
    let mut rest = argument;
    while let Some(start) = rest.find("${") {
        let Some(length) = rest[start..].find('}') else {
            break;
        };
        result.push_str(&rest[..start]);
        if let Some(value) = values.get(&rest[start + 2..start + length]) {
            result.push_str(value);
        }
        rest = &rest[start + length + 1..];
    }
    result.push_str(rest);
    result
}

fn expand(arguments: &[Argument], values: &HashMap<&str, String>) -> Vec<String> {
    let mut result = Vec::new();
    for argument in arguments {
        match argument {
            Argument::Plain(text) => result.push(substitute(text, values)),
            Argument::Conditional { rules, value } if allowed(rules) => match value {
                Value::One(text) => result.push(substitute(text, values)),
                Value::Many(list) => {
                    result.extend(list.iter().map(|text| substitute(text, values)));
                }
            },
            Argument::Conditional { .. } => {}
        }
    }
    result
}

fn command_line(launch: &Launch, account: &Account, memory_gb: u32) -> Result<Vec<String>, String> {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let classpath = std::env::join_paths(&launch.classpath)
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .into_owned();
    let text = |path: &Path| path.to_string_lossy().into_owned();
    let assets = launch
        .legacy_assets
        .as_ref()
        .map_or(&launch.assets_dir, |legacy| &legacy.target);

    let values = HashMap::from([
        ("auth_player_name", account.name.clone()),
        ("auth_uuid", account.uuid.clone()),
        ("auth_access_token", account.access_token.clone()),
        (
            "auth_session",
            format!("token:{}:{}", account.access_token, account.uuid),
        ),
        ("user_type", "msa".to_owned()),
        ("user_properties", "{}".to_owned()),
        ("version_name", launch.version.clone()),
        ("version_type", launch.version_type.clone()),
        ("game_directory", text(&launch.game_dir)),
        ("game_assets", text(assets)),
        ("assets_root", text(&launch.assets_dir)),
        ("assets_index_name", launch.asset_index.clone()),
        ("natives_directory", text(&launch.natives_dir)),
        ("library_directory", text(&launch.libraries_dir)),
        ("classpath", classpath),
        ("classpath_separator", separator.to_owned()),
        ("launcher_name", "Twiliun".to_owned()),
        ("launcher_version", env!("CARGO_PKG_VERSION").to_owned()),
    ]);

    let mut line = vec![format!("-Xmx{memory_gb}G")];
    line.extend(expand(&launch.arguments.jvm, &values));
    line.push(launch.main_class.clone());
    line.extend(expand(&launch.arguments.game, &values));
    Ok(line)
}

fn prepare_files(launch: &Launch) -> Result<(), String> {
    let error = |e: &dyn std::fmt::Display| format!("準備遊戲檔案失敗：{e}");
    std::fs::create_dir_all(&launch.game_dir).map_err(|e| error(&e))?;
    std::fs::create_dir_all(&launch.natives_dir).map_err(|e| error(&e))?;
    for jar in &launch.natives {
        let file = std::fs::File::open(jar).map_err(|e| error(&e))?;
        // extract 會拒絕跳出目的資料夾的路徑
        zip::ZipArchive::new(file)
            .and_then(|mut archive| archive.extract(&launch.natives_dir))
            .map_err(|e| error(&e))?;
    }
    if let Some(legacy) = &launch.legacy_assets {
        for (name, source) in &legacy.files {
            let target = crate::install::safe_join(&legacy.target, name)?;
            if target.is_file() {
                continue;
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| error(&e))?;
            }
            std::fs::copy(source, target).map_err(|e| error(&e))?;
        }
    }
    Ok(())
}

/// 啟動遊戲。所有檔案要先下載完成。
/// 限制套用失敗時回傳錯誤，不會讓遊戲在沒有限制的狀態下執行。
pub fn spawn(
    launch: &Launch,
    account: &Account,
    memory_gb: u32,
    limits: &Limits,
) -> Result<Child, String> {
    prepare_files(launch)?;
    let args = command_line(launch, account, memory_gb)?;
    limits::spawn(&launch.java, &args, &launch.game_dir, memory_gb, limits)
}

/// 請遊戲自己關閉，讓它有機會存檔。成功只代表要求送出了，是否結束要看 [`events`]。
/// 不可改成強制結束，存檔可能損壞。
pub fn request_close(pid: u32) -> Result<(), String> {
    let pid = pid.to_string();
    let mut command;
    if cfg!(windows) {
        // 不帶 /F 時送出關閉視窗的訊息
        command = std::process::Command::new("taskkill");
        command.args(["/PID", &pid]);
    } else {
        command = std::process::Command::new("kill");
        command.args(["-TERM", &pid]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|e| format!("無法要求遊戲關閉：{e}"))?;
    output
        .status
        .success()
        .then_some(())
        .ok_or_else(|| "無法要求遊戲關閉".to_owned())
}

/// log4j 的 XML 輸出只留下訊息內容
fn clean_line(line: &str) -> Option<String> {
    let line = line.trim_end();
    let tag = line.trim_start();
    if let Some((_, message)) = line.split_once("<![CDATA[") {
        return Some(message.split("]]>").next().unwrap_or(message).to_owned());
    }
    if tag.starts_with("<log4j:") || tag.starts_with("</log4j:") {
        return None;
    }
    Some(line.split("]]>").next().unwrap_or(line).to_owned())
}

fn lines(
    source: Option<impl AsyncRead + Unpin + Send>,
    token: String,
) -> impl Stream<Item = String> {
    let reader = source.map(BufReader::new);
    stream::unfold((reader, token), |(mut reader, token)| async move {
        loop {
            let mut bytes = Vec::new();
            // Windows 主控台的編碼不一定是 UTF-8，無法解讀的字元直接替換
            let read = reader.as_mut()?.read_until(b'\n', &mut bytes).await.ok()?;
            if read == 0 {
                return None;
            }
            if let Some(line) = clean_line(&String::from_utf8_lossy(&bytes)) {
                // 舊版本會把存取權杖印進日誌
                let line = line.replace(&token, "***");
                return Some((line, (reader, token)));
            }
        }
    })
}

/// 遊戲的輸出，最後一筆是結束狀態。丟棄這個 Stream 不會關閉遊戲。
pub fn events(mut child: Child, account: &Account) -> impl Stream<Item = GameEvent> + use<> {
    let token = account.access_token.clone();
    let stdout = lines(child.stdout.take(), token.clone()).boxed();
    let stderr = lines(child.stderr.take(), token).boxed();
    let exit = stream::once(async move {
        let status = child.wait().await;
        GameEvent::Exited(status.map(|s| s.code()).map_err(|e| e.to_string()))
    });
    stream::select(stdout, stderr)
        .map(GameEvent::Line)
        .chain(exit)
}

#[cfg(test)]
mod tests {
    use tokio::process::Command;

    use super::*;

    #[test]
    fn substitutes_placeholders() {
        let values = HashMap::from([("a", "1".to_owned())]);
        assert_eq!(substitute("x=${a}${missing}y", &values), "x=1y");
        assert_eq!(substitute("${broken", &values), "${broken");
    }

    #[test]
    fn demo_mode_is_not_enabled() {
        let json = r#"[{"rules":[{"action":"allow","features":{"is_demo_user":true}}],"value":"--demo"},"--keep"]"#;
        let arguments: Vec<Argument> = serde_json::from_str(json).unwrap();
        assert_eq!(expand(&arguments, &HashMap::new()), ["--keep"]);
    }

    #[cfg(unix)]
    #[test]
    fn close_request_ends_process() {
        use std::os::unix::process::ExitStatusExt;
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        request_close(child.id()).unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(15));
    }

    #[test]
    fn strips_log4j_xml() {
        assert_eq!(clean_line("<log4j:Event logger=\"x\">"), None);
        assert_eq!(
            clean_line("  <log4j:Message><![CDATA[Setting user]]></log4j:Message>").as_deref(),
            Some("Setting user")
        );
        assert_eq!(clean_line("plain\r\n").as_deref(), Some("plain"));
    }

    // 會開啟遊戲視窗再關掉，手動執行：
    // TWILIUN_TEST_DIR=<資料夾> cargo test -p twiliun-core starts_a_real_game -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "會下載並開啟遊戲"]
    async fn starts_a_real_game() {
        use std::time::Duration;

        use crate::install;

        let dir = PathBuf::from(std::env::var("TWILIUN_TEST_DIR").unwrap());
        let id = std::env::var("TWILIUN_TEST_VERSION").unwrap_or_else(|_| "1.12.2".into());
        let client = install::client().unwrap();
        let manifest = crate::versions::fetch_manifest().await.unwrap();
        let version = manifest.versions.into_iter().find(|v| v.id == id).unwrap();
        let game_dir = dir.join("instances").join(&id);
        use crate::loader::{self, Kind};
        let loader = match std::env::var("TWILIUN_TEST_LOADER") {
            Ok(name) => {
                let kind = Kind::ALL
                    .into_iter()
                    .find(|k| k.to_string() == name)
                    .unwrap();
                Some(
                    loader::latest(client.clone(), kind, id.clone())
                        .await
                        .unwrap(),
                )
            }
            Err(_) => None,
        };
        let plan = install::plan(client.clone(), version, dir, game_dir, loader)
            .await
            .unwrap();
        let mut results = install::download_all(client.clone(), plan.files).boxed();
        while let Some(result) = results.next().await {
            result.unwrap();
        }

        let mut launch = plan.launch;
        if let Some(loader) = plan.installer {
            println!("{loader:?}");
            launch = loader::install(client, launch, loader).await.unwrap();
        }

        if let Ok(server) = std::env::var("TWILIUN_TEST_SERVER") {
            launch.join_server(&server);
        }

        // 假的權杖：只確認遊戲開得起來，不能登入伺服器
        let account = Account {
            uuid: "0".repeat(32),
            name: "Test".into(),
            access_token: "test-token".into(),
            remembered: false,
        };
        let child = spawn(&launch, &account, 2, &Limits::default()).unwrap();
        let pid = child.id().unwrap().to_string();
        let mut events = events(child, &account).boxed();
        let mut seen = Vec::new();
        let started = tokio::time::timeout(Duration::from_secs(120), async {
            while let Some(GameEvent::Line(line)) = events.next().await {
                let marker = std::env::var("TWILIUN_TEST_MARKER");
                let done = line.contains(marker.as_deref().unwrap_or("Sound engine started"));
                seen.push(line);
                if done {
                    return true;
                }
            }
            false
        })
        .await;
        for line in seen.iter().rev().take(15).rev() {
            println!("{line}");
        }
        // 只關掉這次測試開的遊戲
        let kill = if cfg!(windows) {
            Command::new("taskkill")
                .args(["/F", "/PID", &pid])
                .status()
                .await
        } else {
            Command::new("kill").arg(&pid).status().await
        };
        drop(kill);
        assert_eq!(started, Ok(true), "遊戲沒有啟動完成");
    }
}
