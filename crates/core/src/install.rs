//! Vanilla 版本下載。每個檔案都比對 SHA-1，已經正確的檔案跳過，
//! 所以重新執行一次就是修復。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use futures::stream::{self, Stream, StreamExt};
use reqwest::Client;
use serde::Deserialize;
use sha1::{Digest, Sha1};

use crate::versions::Version;

const RESOURCES_URL: &str = "https://resources.download.minecraft.net";
const PARALLEL: usize = 16;

#[derive(Debug, Clone)]
pub struct Download {
    url: String,
    sha1: String,
    path: PathBuf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionFile {
    asset_index: Remote,
    downloads: ClientDownload,
    libraries: Vec<Library>,
    logging: Option<Logging>,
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
struct Library {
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

#[derive(Deserialize)]
struct Rule {
    action: String,
    os: Option<OsRule>,
}

#[derive(Deserialize)]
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
    file: Remote,
}

#[derive(Deserialize)]
struct AssetIndex {
    objects: HashMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    hash: String,
}

pub fn data_dir() -> Result<PathBuf, String> {
    dirs::data_dir()
        .map(|dir| dir.join("Twiliun"))
        .ok_or_else(|| "找不到使用者資料夾".to_owned())
}

pub fn client() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())
}

/// Mojang 的系統名稱
fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "osx",
        other => other,
    }
}

fn allowed(rules: &[Rule]) -> bool {
    let mut allowed = rules.is_empty();
    for rule in rules {
        let matches = rule.os.as_ref().is_none_or(|os| {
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
fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, String> {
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

fn library_files(libraries: Vec<Library>, root: &Path) -> Result<Vec<Download>, String> {
    let mut files = Vec::new();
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
        for remote in library.downloads.artifact.into_iter().chain(native) {
            files.push(Download {
                path: safe_join(root, &remote.path)?,
                url: remote.url,
                sha1: remote.sha1,
            });
        }
    }
    Ok(files)
}

/// 下載版本檔和資源索引，回傳這個版本需要的所有檔案。
pub async fn plan(client: Client, version: Version, dir: PathBuf) -> Result<Vec<Download>, String> {
    let version_dir = safe_join(&dir.join("versions"), &version.id)?;
    let json = Download {
        url: version.url,
        sha1: version.sha1,
        path: version_dir.join(format!("{}.json", version.id)),
    };
    let file: VersionFile = fetch_json(&client, &json).await?;

    let assets = dir.join("assets");
    let index = Download {
        path: safe_join(
            &assets.join("indexes"),
            &format!("{}.json", file.asset_index.id),
        )?,
        url: file.asset_index.url,
        sha1: file.asset_index.sha1,
    };
    let index: AssetIndex = fetch_json(&client, &index).await?;

    let mut files = library_files(file.libraries, &dir.join("libraries"))?;
    files.push(Download {
        url: file.downloads.client.url,
        sha1: file.downloads.client.sha1,
        path: version_dir.join(format!("{}.jar", version.id)),
    });
    if let Some(log) = file.logging.and_then(|l| l.client) {
        files.push(Download {
            path: safe_join(&assets.join("log_configs"), &log.file.id)?,
            url: log.file.url,
            sha1: log.file.sha1,
        });
    }
    for asset in index.objects.into_values() {
        // 雜湊值同時是檔名和網址，先確認格式
        if asset.hash.len() != 40 || !asset.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("資源索引裡有無效的雜湊值".to_owned());
        }
        let name = format!("{}/{}", &asset.hash[..2], asset.hash);
        files.push(Download {
            url: format!("{RESOURCES_URL}/{name}"),
            path: assets.join("objects").join(name),
            sha1: asset.hash,
        });
    }

    // 不同資源可能是同一個檔案，重複下載會互相覆寫
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    Ok(files)
}

/// 同時下載多個檔案，每完成一個送出一筆結果。
pub fn download_all(
    client: Client,
    files: Vec<Download>,
) -> impl Stream<Item = Result<(), String>> {
    stream::iter(files)
        .map(move |file| {
            let client = client.clone();
            async move { fetch(&client, &file).await.map(drop) }
        })
        .buffer_unordered(PARALLEL)
}

async fn fetch_json<T: for<'de> Deserialize<'de>>(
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
        let files = plan(client.clone(), version, dir).await.unwrap();
        println!("{} 個檔案", files.len());
        let mut results = download_all(client, files.clone()).boxed();
        while let Some(result) = results.next().await {
            result.unwrap();
        }
        assert!(files.iter().all(|f| f.path.is_file()));
    }
}
