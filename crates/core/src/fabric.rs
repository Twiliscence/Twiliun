//! Fabric Loader。版本設定來自 Fabric 官方的 meta API。

use std::path::{Path, PathBuf};

use reqwest::Client;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::install::{Download, safe_join};

const META_URL: &str = "https://meta.fabricmc.net/v2/versions/loader";

pub(crate) struct Fabric {
    pub files: Vec<Download>,
    pub classpath: Vec<PathBuf>,
    pub main_class: String,
    pub jvm: Vec<String>,
    pub game: Vec<String>,
}

#[derive(Deserialize)]
struct LoaderEntry {
    loader: LoaderVersion,
}

#[derive(Deserialize)]
struct LoaderVersion {
    version: String,
    stable: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Profile {
    main_class: String,
    arguments: ProfileArguments,
    libraries: Vec<Library>,
}

#[derive(Deserialize)]
struct ProfileArguments {
    #[serde(default)]
    jvm: Vec<String>,
    #[serde(default)]
    game: Vec<String>,
}

#[derive(Deserialize)]
struct Library {
    name: String,
    url: String,
    sha1: Option<String>,
}

async fn get(client: &Client, url: &str) -> Result<reqwest::Response, String> {
    client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("無法連到 Fabric：{e}"))
}

async fn get_json<T: DeserializeOwned>(client: &Client, url: &str) -> Result<T, String> {
    get(client, url)
        .await?
        .json()
        .await
        .map_err(|e| format!("無法解析 Fabric 的回應：{e}"))
}

/// 版本號會放進網址和路徑，只接受常見字元
pub(crate) fn checked(version: &str) -> Result<&str, String> {
    let ok = !version.is_empty()
        && !version.contains("..")
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_+".contains(c));
    ok.then_some(version)
        .ok_or_else(|| format!("無效的版本號：{version}"))
}

/// 這個 Minecraft 版本最新的穩定版 loader
pub async fn latest_loader(client: Client, game_version: String) -> Result<String, String> {
    let url = format!("{META_URL}/{}", checked(&game_version)?);
    let entries: Vec<LoaderEntry> = get_json(&client, &url).await?;
    entries
        .iter()
        .find(|e| e.loader.stable)
        .or_else(|| entries.first())
        .map(|e| e.loader.version.clone())
        .ok_or_else(|| format!("Fabric 不支援 {game_version}"))
}

/// Maven 座標 `group:artifact:version[:classifier]` 轉成相對路徑
fn maven_path(name: &str) -> Option<String> {
    let mut parts = name.split(':');
    let (group, artifact, version) = (parts.next()?, parts.next()?, parts.next()?);
    let classifier = parts.next().map(|c| format!("-{c}")).unwrap_or_default();
    Some(format!(
        "{}/{artifact}/{version}/{artifact}-{version}{classifier}.jar",
        group.replace('.', "/")
    ))
}

pub(crate) async fn plan(
    client: &Client,
    game_version: &str,
    loader: &str,
    libraries_dir: &Path,
) -> Result<Fabric, String> {
    let url = format!(
        "{META_URL}/{}/{}/profile/json",
        checked(game_version)?,
        checked(loader)?
    );
    let profile: Profile = get_json(client, &url).await?;

    let mut files = Vec::new();
    let mut classpath = Vec::new();
    for library in profile.libraries {
        let relative = maven_path(&library.name)
            .ok_or_else(|| format!("無法辨識的函式庫：{}", library.name))?;
        let path = safe_join(libraries_dir, &relative)?;
        let url = format!("{}/{relative}", library.url.trim_end_matches('/'));
        let sha1 = match library.sha1 {
            Some(sha1) => sha1,
            // 部分函式庫沒有附雜湊值，Maven 儲存庫上有 .sha1 檔
            None => {
                let sidecar = format!("{url}.sha1");
                if !sidecar.starts_with("https://") {
                    return Err("網址不是 https".to_owned());
                }
                get(client, &sidecar)
                    .await?
                    .text()
                    .await
                    .map_err(|e| e.to_string())?
                    .trim()
                    .to_owned()
            }
        };
        classpath.push(path.clone());
        files.push(Download {
            url,
            sha1,
            path,
            executable: false,
        });
    }

    Ok(Fabric {
        files,
        classpath,
        main_class: profile.main_class,
        jvm: profile.arguments.jvm,
        game: profile.arguments.game,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maven_paths() {
        assert_eq!(
            maven_path("net.fabricmc:sponge-mixin:0.17.5+mixin.0.8.7").as_deref(),
            Some(
                "net/fabricmc/sponge-mixin/0.17.5+mixin.0.8.7/sponge-mixin-0.17.5+mixin.0.8.7.jar"
            )
        );
        assert_eq!(maven_path("a:b"), None);
        assert!(checked("../x").is_err());
        assert!(checked("..").is_err());
    }
}
