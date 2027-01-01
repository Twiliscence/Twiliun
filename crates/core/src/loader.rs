//! 模組載入器。Fabric 直接取得設定檔，NeoForge 和 Forge 執行官方安裝程式
//! 修補遊戲本體，再合併安裝程式附的版本設定。

use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::fabric;
use crate::install::{Download, Library, download_all_now, fetch_text, library_files, safe_join};
use crate::launch::{Argument, Arguments, Launch};

const NEOFORGE_VERSIONS: &str =
    "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases/net/neoforged/neoforge";
const FORGE_PROMOTIONS: &str =
    "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Fabric,
    NeoForge,
    Forge,
}

impl Kind {
    pub const ALL: [Self; 3] = [Self::Fabric, Self::NeoForge, Self::Forge];
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Fabric => "Fabric",
            Self::NeoForge => "NeoForge",
            Self::Forge => "Forge",
        })
    }
}

/// 實例使用的載入器和版本，建立時固定下來
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "version", rename_all = "lowercase")]
pub enum Loader {
    Fabric(String),
    NeoForge(String),
    Forge(String),
}

impl Loader {
    pub fn kind(&self) -> Kind {
        match self {
            Self::Fabric(_) => Kind::Fabric,
            Self::NeoForge(_) => Kind::NeoForge,
            Self::Forge(_) => Kind::Forge,
        }
    }
}

/// NeoForge 版本號開頭對應 Minecraft 版本：1.21.1 是 21.1.，26.4 是 26.4.0.
fn neoforge_prefix(game: &str) -> String {
    match game.strip_prefix("1.") {
        Some(rest) if rest.contains('.') => format!("{rest}."),
        Some(rest) => format!("{rest}.0."),
        None if game.matches('.').count() == 1 => format!("{game}.0."),
        None => format!("{game}."),
    }
}

/// 清單由舊到新排列，優先挑正式版
fn pick_neoforge(versions: &[String], game: &str) -> Option<String> {
    let prefix = neoforge_prefix(game);
    let mut matching = versions.iter().rev().filter(|v| v.starts_with(&prefix));
    matching
        .clone()
        .find(|v| !v.contains('-'))
        .or_else(|| matching.next())
        .cloned()
}

/// 1.12 以前的安裝程式不能在沒有介面的情況下安裝用戶端
fn forge_supported(game: &str) -> bool {
    game.split('.')
        .nth(1)
        .and_then(|minor| minor.parse::<u32>().ok())
        .is_none_or(|minor| !game.starts_with("1.") || minor >= 12)
}

/// 查詢這個 Minecraft 版本要用哪個載入器版本。
pub async fn latest(client: Client, kind: Kind, game: String) -> Result<Loader, String> {
    let unsupported = || format!("{kind} 不支援 {game}");
    match kind {
        Kind::Fabric => fabric::latest_loader(client, game.clone())
            .await
            .map(Loader::Fabric),
        Kind::NeoForge => {
            #[derive(Deserialize)]
            struct Versions {
                versions: Vec<String>,
            }
            let text = fetch_text(&client, NEOFORGE_VERSIONS).await?;
            let list: Versions = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            pick_neoforge(&list.versions, &game)
                .map(Loader::NeoForge)
                .ok_or_else(unsupported)
        }
        Kind::Forge => {
            if !forge_supported(&game) {
                return Err(unsupported());
            }
            let text = fetch_text(&client, FORGE_PROMOTIONS).await?;
            let json: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            ["recommended", "latest"]
                .iter()
                .find_map(|channel| json["promos"][format!("{game}-{channel}")].as_str())
                .map(|version| Loader::Forge(version.to_owned()))
                .ok_or_else(unsupported)
        }
    }
}

/// 安裝程式附的版本設定
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    id: String,
    main_class: String,
    arguments: Option<Arguments>,
    minecraft_arguments: Option<String>,
    libraries: Vec<Library>,
}

fn read_profile(installer: &Path) -> Result<Profile, String> {
    let error = |e: &dyn fmt::Display| format!("無法讀取安裝程式：{e}");
    let file = std::fs::File::open(installer).map_err(|e| error(&e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| error(&e))?;
    let mut json = String::new();
    archive
        .by_name("version.json")
        .map_err(|e| error(&e))?
        .read_to_string(&mut json)
        .map_err(|e| error(&e))?;
    serde_json::from_str(&json).map_err(|e| error(&e))
}

async fn run_installer(java: &Path, installer: &Path, data_dir: &Path) -> Result<(), String> {
    // 安裝程式要求目標資料夾有官方啟動器的設定檔
    let profiles = data_dir.join("launcher_profiles.json");
    if !profiles.is_file() {
        tokio::fs::write(&profiles, r#"{"profiles":{}}"#)
            .await
            .map_err(|e| e.to_string())?;
    }
    let output = Command::new(java)
        .arg("-Djava.awt.headless=true")
        .arg("-jar")
        .arg(installer)
        .arg("--installClient")
        .arg(data_dir)
        // 安裝程式把日誌寫在工作目錄
        .current_dir(installer.parent().unwrap_or(data_dir))
        .stdin(Stdio::null())
        // 取消時一併停止安裝程式
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("無法執行安裝程式：{e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let text = [output.stdout, output.stderr].concat();
    let text = String::from_utf8_lossy(&text);
    let mut tail: Vec<&str> = text.lines().rev().take(5).collect();
    tail.reverse();
    Err(format!("安裝程式失敗：{}", tail.join("\n")))
}

/// 同一個函式庫 (含 classifier) 不論版本都得到相同的值
fn library_key(path: &Path) -> Option<(PathBuf, String)> {
    let version_dir = path.parent()?;
    let artifact_dir = version_dir.parent()?;
    let prefix = format!(
        "{}-{}",
        artifact_dir.file_name()?.to_str()?,
        version_dir.file_name()?.to_str()?
    );
    let classifier = path.file_name()?.to_str()?.strip_prefix(&prefix)?;
    Some((artifact_dir.to_owned(), classifier.to_owned()))
}

/// 載入器的函式庫放在前面，原版的同名函式庫移除
pub(crate) fn merge_classpath(loader: Vec<PathBuf>, vanilla: Vec<PathBuf>) -> Vec<PathBuf> {
    let keys: Vec<_> = loader.iter().filter_map(|p| library_key(p)).collect();
    let mut merged = loader;
    merged.extend(
        vanilla
            .into_iter()
            .filter(|p| library_key(p).is_none_or(|key| !keys.contains(&key))),
    );
    merged
}

/// 安裝 NeoForge 或 Forge 並改寫啟動方式。原版檔案要先下載完成。
pub async fn install(client: Client, mut launch: Launch, loader: Loader) -> Result<Launch, String> {
    let game = launch.version.clone();
    let (url, name) = match &loader {
        Loader::NeoForge(v) => {
            let v = fabric::checked(v)?;
            let name = format!("neoforge-{v}-installer.jar");
            (format!("{NEOFORGE_MAVEN}/{v}/{name}"), name)
        }
        Loader::Forge(v) => {
            let full = format!("{}-{}", fabric::checked(&game)?, fabric::checked(v)?);
            let name = format!("forge-{full}-installer.jar");
            (format!("{FORGE_MAVEN}/{full}/{name}"), name)
        }
        // Fabric 在 install::plan 裡處理
        Loader::Fabric(_) => return Ok(launch),
    };

    let data_dir = launch
        .libraries_dir
        .parent()
        .ok_or_else(|| "資料夾路徑無效".to_owned())?
        .to_owned();
    let installer = safe_join(&data_dir.join("installers"), &name)?;
    let sha1 = fetch_text(&client, &format!("{url}.sha1")).await?;
    let file = Download {
        url,
        sha1: sha1.trim().to_owned(),
        path: installer.clone(),
        executable: false,
    };
    download_all_now(&client, vec![file]).await?;

    let profile = read_profile(&installer)?;
    let version_dir = safe_join(&data_dir.join("versions"), &profile.id)?;
    // 安裝程式中途失敗會留下部分檔案，全部成功才寫入標記
    let marker = version_dir.join(".installed");
    if !marker.is_file() {
        run_installer(&launch.java, &installer, &data_dir).await?;
        tokio::fs::create_dir_all(&version_dir)
            .await
            .map_err(|e| e.to_string())?;
        tokio::fs::write(&marker, b"")
            .await
            .map_err(|e| e.to_string())?;
    }

    // 官方啟動器把原版本體複製成載入器版本的檔名，啟動參數依賴這個檔名
    let vanilla_jar = data_dir
        .join("versions")
        .join(&game)
        .join(format!("{game}.jar"));
    let loader_jar = version_dir.join(format!("{}.jar", profile.id));
    tokio::fs::copy(&vanilla_jar, &loader_jar)
        .await
        .map_err(|e| format!("無法準備遊戲本體：{e}"))?;
    launch.classpath.retain(|p| p != &vanilla_jar);
    launch.classpath.push(loader_jar);

    let libraries = library_files(profile.libraries, &launch.libraries_dir)?;
    download_all_now(&client, libraries.files).await?;
    launch.classpath = merge_classpath(libraries.classpath, launch.classpath);
    if let Some(missing) = launch.classpath.iter().find(|p| !p.is_file()) {
        // 刪掉標記，下次重新安裝
        let _ = tokio::fs::remove_file(&marker).await;
        return Err(format!("安裝後缺少檔案：{}", missing.display()));
    }

    // 舊版 Forge 給完整的遊戲參數字串，取代原版的；新版只給額外的部分
    if let Some(game_arguments) = profile.minecraft_arguments {
        launch.arguments.game = game_arguments
            .split_whitespace()
            .map(|s| Argument::Plain(s.to_owned()))
            .collect();
    }
    if let Some(extra) = profile.arguments {
        launch.arguments.jvm.extend(extra.jvm);
        launch.arguments.game.extend(extra.game);
    }
    launch.main_class = profile.main_class;
    launch.version = profile.id;
    Ok(launch)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neoforge_versions() {
        assert_eq!(neoforge_prefix("1.21.11"), "21.11.");
        assert_eq!(neoforge_prefix("1.21"), "21.0.");
        assert_eq!(neoforge_prefix("26.4"), "26.4.0.");
        assert_eq!(neoforge_prefix("26.4.1"), "26.4.1.");
        let list = ["21.1.1", "21.1.2", "21.1.3-beta", "21.10.1"].map(String::from);
        assert_eq!(pick_neoforge(&list, "1.21.1").as_deref(), Some("21.1.2"));
        assert_eq!(pick_neoforge(&list, "1.20.1"), None);
    }

    #[test]
    fn forge_support() {
        assert!(!forge_supported("1.7.10"));
        assert!(forge_supported("1.12.2"));
        assert!(forge_supported("26.4"));
    }

    #[test]
    fn loader_libraries_replace_vanilla_ones() {
        let path = PathBuf::from;
        let merged = merge_classpath(
            vec![path("l/g/a/2/a-2.jar")],
            vec![
                path("l/g/a/1/a-1.jar"),
                path("l/g/a/1/a-1-natives.jar"),
                path("v/1.0/1.0.jar"),
            ],
        );
        assert_eq!(
            merged,
            [
                path("l/g/a/2/a-2.jar"),
                path("l/g/a/1/a-1-natives.jar"),
                path("v/1.0/1.0.jar"),
            ]
        );
    }
}
