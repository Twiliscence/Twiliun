//! Vanilla 版本和 Java 執行環境下載。每個檔案都比對 SHA-1，已經正確的檔案跳過，
//! 所以重新執行一次就是修復。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use futures::stream::{self, Stream, StreamExt};
use reqwest::Client;
use serde::Deserialize;
use sha1::{Digest, Sha1};

use crate::launch::{Argument, Arguments, Launch, LegacyAssets};
use crate::loader::{Loader, merge_classpath};
use crate::versions::Version;
use crate::{fabric, java};

const RESOURCES_URL: &str = "https://resources.download.minecraft.net";
const PARALLEL: usize = 16;

#[derive(Debug, Clone)]
pub struct Download {
    pub(crate) url: String,
    pub(crate) sha1: String,
    pub(crate) path: PathBuf,
    pub(crate) executable: bool,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub files: Vec<Download>,
    pub launch: Launch,
    /// 下載完成後還要執行安裝程式的載入器
    pub installer: Option<Loader>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionFile {
    asset_index: Remote,
    downloads: ClientDownload,
    libraries: Vec<Library>,
    logging: Option<Logging>,
    main_class: String,
    arguments: Option<Arguments>,
    minecraft_arguments: Option<String>,
    java_version: Option<JavaVersion>,
}

#[derive(Deserialize)]
struct JavaVersion {
    component: String,
}

#[derive(Deserialize)]
struct ClientDownload {
    client: Remote,
}

#[derive(Deserialize)]
struct Remote {
    #[serde(default)]
    id: String,
    #[serde(default)]
    path: String,
    url: String,
    sha1: String,
}

#[derive(Deserialize)]
pub(crate) struct Library {
    downloads: LibraryDownloads,
    #[serde(default)]
    rules: Vec<Rule>,
    /// 舊版本用這個欄位指定各系統的原生函式庫
    #[serde(default)]
    natives: HashMap<String, String>,
}

#[derive(Deserialize)]
struct LibraryDownloads {
    artifact: Option<Remote>,
    #[serde(default)]
    classifiers: HashMap<String, Remote>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Rule {
    action: String,
    os: Option<OsRule>,
    /// 試玩版、自訂解析度這類條件，啟動器都沒有開啟
    features: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
struct OsRule {
    name: Option<String>,
    arch: Option<String>,
}

#[derive(Deserialize)]
struct Logging {
    client: Option<LoggingClient>,
}

#[derive(Deserialize)]
struct LoggingClient {
    argument: String,
    file: Remote,
}

#[derive(Deserialize)]
struct AssetIndex {
    objects: HashMap<String, Asset>,
    #[serde(default, rename = "virtual")]
    is_virtual: bool,
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Deserialize)]
struct Asset {
    hash: String,
}

pub fn data_dir() -> Result<PathBuf, String> {
    // 測試介面時指向暫存資料夾，不動到玩家的資料
    if let Some(dir) = std::env::var_os("TWILIUN_DATA_DIR").filter(|d| !d.is_empty()) {
        return Ok(dir.into());
    }
    dirs::data_dir()
        .map(|dir| dir.join("Twiliun"))
        .ok_or_else(|| "找不到使用者資料夾".to_owned())
}

pub fn client() -> Result<Client, String> {
    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}

/// Mojang 的系統名稱
pub(crate) fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "osx",
        other => other,
    }
}

pub(crate) fn allowed(rules: &[Rule]) -> bool {
    let mut allowed = rules.is_empty();
    for rule in rules {
        let matches = rule.features.is_none()
            && rule.os.as_ref().is_none_or(|os| {
                os.name.as_deref().is_none_or(|name| name == os_name())
                    && os
                        .arch
                        .as_deref()
                        .is_none_or(|arch| arch == std::env::consts::ARCH)
            });
        if matches {
            allowed = rule.action == "allow";
        }
    }
    allowed
}

/// 路徑來自網路上的 JSON，不可以跳出資料夾
pub(crate) fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    let safe = !relative.is_empty()
        && !relative.contains('\\')
        && !relative.contains(':')
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    if safe {
        Ok(base.join(path))
    } else {
        Err(format!("版本檔裡有不安全的路徑：{relative}"))
    }
}

pub(crate) struct Libraries {
    pub files: Vec<Download>,
    pub classpath: Vec<PathBuf>,
    /// 舊版本要解壓縮的原生函式庫
    natives: Vec<PathBuf>,
}

pub(crate) fn library_files(libraries: Vec<Library>, root: &Path) -> Result<Libraries, String> {
    let mut result = Libraries {
        files: Vec::new(),
        classpath: Vec::new(),
        natives: Vec::new(),
    };
    let bits = if cfg!(target_pointer_width = "64") {
        "64"
    } else {
        "32"
    };
    for mut library in libraries {
        if !allowed(&library.rules) {
            continue;
        }
        let native = library.natives.get(os_name()).and_then(|key| {
            library
                .downloads
                .classifiers
                .remove(&key.replace("${arch}", bits))
        });
        let artifact = library.downloads.artifact.map(|remote| (remote, false));
        for (remote, is_native) in artifact.into_iter().chain(native.map(|r| (r, true))) {
            let path = safe_join(root, &remote.path)?;
            if is_native {
                result.natives.push(path.clone());
            } else {
                result.classpath.push(path.clone());
            }
            // 網址空白代表檔案由安裝程式產生
            if !remote.url.is_empty() {
                result.files.push(Download {
                    path,
                    url: remote.url,
                    sha1: remote.sha1,
                    executable: false,
                });
            }
        }
    }
    Ok(result)
}

/// 下載版本檔、資源索引和 Java 清單，回傳需要的檔案和啟動方式。
pub async fn plan(
    client: Client,
    version: Version,
    dir: PathBuf,
    game_dir: PathBuf,
    loader: Option<Loader>,
) -> Result<Plan, String> {
    let version_dir = safe_join(&dir.join("versions"), &version.id)?;
    let json = Download {
        url: version.url,
        sha1: version.sha1,
        path: version_dir.join(format!("{}.json", version.id)),
        executable: false,
    };
    let file: VersionFile = fetch_json(&client, &json).await?;

    let assets = dir.join("assets");
    let index_id = file.asset_index.id;
    let index = Download {
        path: safe_join(&assets.join("indexes"), &format!("{index_id}.json"))?,
        url: file.asset_index.url,
        sha1: file.asset_index.sha1,
        executable: false,
    };
    let index: AssetIndex = fetch_json(&client, &index).await?;

    let libraries = library_files(file.libraries, &dir.join("libraries"))?;
    let mut files = libraries.files;
    let jar = version_dir.join(format!("{}.jar", version.id));
    files.push(Download {
        url: file.downloads.client.url,
        sha1: file.downloads.client.sha1,
        path: jar.clone(),
        executable: false,
    });
    let mut classpath = libraries.classpath;
    classpath.push(jar);

    let mut log_argument = None;
    if let Some(log) = file.logging.and_then(|l| l.client) {
        let path = safe_join(&assets.join("log_configs"), &log.file.id)?;
        log_argument = Some(log.argument.replace("${path}", &path.to_string_lossy()));
        files.push(Download {
            path,
            url: log.file.url,
            sha1: log.file.sha1,
            executable: false,
        });
    }

    let mut named_assets = Vec::new();
    let keep_names = index.is_virtual || index.map_to_resources;
    for (name, asset) in index.objects {
        // 雜湊值同時是檔名和網址，先確認格式
        if asset.hash.len() != 40 || !asset.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("資源索引裡有無效的雜湊值".to_owned());
        }
        let relative = format!("{}/{}", &asset.hash[..2], asset.hash);
        let path = assets.join("objects").join(&relative);
        if keep_names {
            named_assets.push((name, path.clone()));
        }
        files.push(Download {
            url: format!("{RESOURCES_URL}/{relative}"),
            path,
            sha1: asset.hash,
            executable: false,
        });
    }

    // 沒有指定 Java 版本的舊版本用 Java 8
    let component = file
        .java_version
        .map_or_else(|| "jre-legacy".to_owned(), |j| j.component);
    let java = java::plan(&client, &component, &dir).await?;
    files.extend(java.files);

    let mut main_class = file.main_class;
    let mut loader_jvm = Vec::new();
    let mut loader_game = Vec::new();
    let mut installer = None;
    match loader {
        Some(Loader::Fabric(loader)) => {
            let libraries = dir.join("libraries");
            let fabric = fabric::plan(&client, &version.id, &loader, &libraries).await?;
            files.extend(fabric.files);
            classpath = merge_classpath(fabric.classpath, classpath);
            main_class = fabric.main_class;
            loader_jvm = fabric.jvm;
            loader_game = fabric.game;
        }
        other => installer = other,
    }

    // 不同資源可能是同一個檔案，重複下載會互相覆寫
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);

    let legacy_assets = keep_names.then(|| LegacyAssets {
        target: if index.map_to_resources {
            game_dir.join("resources")
        } else {
            assets.join("virtual").join("legacy")
        },
        files: named_assets,
    });
    let arguments = file.arguments.unwrap_or_else(|| {
        Arguments::legacy(file.minecraft_arguments.as_deref().unwrap_or_default())
    });
    let arguments = Arguments {
        jvm: log_argument
            .map(Argument::Plain)
            .into_iter()
            .chain(arguments.jvm)
            .chain(loader_jvm.into_iter().map(Argument::Plain))
            .collect(),
        game: arguments
            .game
            .into_iter()
            .chain(loader_game.into_iter().map(Argument::Plain))
            .collect(),
    };

    Ok(Plan {
        installer,
        files,
        launch: Launch {
            java: java.executable,
            main_class,
            arguments,
            classpath,
            natives: libraries.natives,
            natives_dir: version_dir.join("natives"),
            libraries_dir: dir.join("libraries"),
            assets_dir: assets,
            asset_index: index_id,
            legacy_assets,
            game_dir,
            version: version.id,
            version_type: version.kind,
        },
    })
}

/// 同時下載多個檔案，每完成一個送出一筆結果。
pub fn download_all(
    client: Client,
    files: Vec<Download>,
) -> impl Stream<Item = Result<(), String>> {
    stream::iter(files)
        .map(move |file| {
            let client = client.clone();
            async move {
                fetch(&client, &file).await?;
                if file.executable {
                    make_executable(&file.path).await?;
                }
                Ok(())
            }
        })
        .buffer_unordered(PARALLEL)
}

pub(crate) async fn download_all_now(client: &Client, files: Vec<Download>) -> Result<(), String> {
    let mut results = download_all(client.clone(), files).boxed();
    while let Some(result) = results.next().await {
        result?;
    }
    Ok(())
}

pub(crate) async fn fetch_text(client: &Client, url: &str) -> Result<String, String> {
    if !url.starts_with("https://") {
        return Err("網址不是 https".to_owned());
    }
    client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())
}

pub(crate) async fn fetch_json<T: for<'de> Deserialize<'de>>(
    client: &Client,
    file: &Download,
) -> Result<T, String> {
    serde_json::from_slice(&fetch(client, file).await?)
        .map_err(|e| format!("無法解析 {}：{e}", file.url))
}

fn matches_sha1(bytes: &[u8], expected: &str) -> bool {
    let actual: String = Sha1::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    actual.eq_ignore_ascii_case(expected)
}

#[cfg(unix)]
async fn make_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .await
        .map_err(|e| e.to_string())
}

#[cfg(not(unix))]
async fn make_executable(_path: &Path) -> Result<(), String> {
    Ok(())
}

/// 回傳檔案內容。本機檔案雜湊值正確就不重新下載。
async fn fetch(client: &Client, file: &Download) -> Result<Vec<u8>, String> {
    if let Ok(bytes) = tokio::fs::read(&file.path).await
        && matches_sha1(&bytes, &file.sha1)
    {
        return Ok(bytes);
    }

    let mut last_error = String::new();
    for _ in 0..3 {
        match download(client, file).await {
            Ok(bytes) => return Ok(bytes),
            Err(error) => last_error = error,
        }
    }
    Err(format!("下載 {} 失敗：{last_error}", file.url))
}

async fn download(client: &Client, file: &Download) -> Result<Vec<u8>, String> {
    if !file.url.starts_with("https://") {
        return Err("網址不是 https".to_owned());
    }
    let bytes = client
        .get(&file.url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?
        .to_vec();
    if !matches_sha1(&bytes, &file.sha1) {
        return Err("SHA-1 不符".to_owned());
    }

    // 先寫到暫存檔再改名，中斷時不會留下寫到一半的檔案
    let mut partial = file.path.clone().into_os_string();
    partial.push(".part");
    let write = async {
        if let Some(parent) = file.path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(&partial, &bytes).await?;
        tokio::fs::rename(&partial, &file.path).await
    };
    write.await.map_err(|e: std::io::Error| e.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(action: &str, os: Option<&str>) -> Rule {
        Rule {
            action: action.to_owned(),
            features: None,
            os: os.map(|name| OsRule {
                name: Some(name.to_owned()),
                arch: None,
            }),
        }
    }

    #[test]
    fn library_rules() {
        assert!(allowed(&[]));
        assert!(allowed(&[rule("allow", Some(os_name()))]));
        assert!(!allowed(&[rule("allow", Some("other"))]));
        assert!(!allowed(&[
            rule("allow", None),
            rule("disallow", Some(os_name()))
        ]));
    }

    #[test]
    fn rejects_paths_outside_the_folder() {
        let base = Path::new("base");
        assert!(safe_join(base, "a/b.jar").is_ok());
        for bad in ["", "../x", "a/../../x", "/x", "C:/x", "a\\..\\x"] {
            assert!(safe_join(base, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn checks_sha1() {
        assert!(matches_sha1(
            b"abc",
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        ));
        assert!(!matches_sha1(
            b"abd",
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        ));
    }

    // 需要網路，手動執行：
    // TWILIUN_TEST_DIR=<資料夾> cargo test -p twiliun-core -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "會下載整個版本"]
    async fn installs_a_real_version() {
        let dir = PathBuf::from(std::env::var("TWILIUN_TEST_DIR").unwrap());
        let id = std::env::var("TWILIUN_TEST_VERSION").unwrap_or_else(|_| "1.12.2".into());
        let client = client().unwrap();
        let manifest = crate::versions::fetch_manifest().await.unwrap();
        let version = manifest.versions.into_iter().find(|v| v.id == id).unwrap();
        let game_dir = dir.join("instances").join(&id);
        let files = plan(client.clone(), version, dir, game_dir, None)
            .await
            .unwrap()
            .files;
        println!("{} 個檔案", files.len());
        let mut results = download_all(client, files.clone()).boxed();
        while let Some(result) = results.next().await {
            result.unwrap();
        }
        assert!(files.iter().all(|f| f.path.is_file()));
    }
}
