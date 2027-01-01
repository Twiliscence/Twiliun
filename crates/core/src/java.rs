//! Mojang 提供的 Java 執行環境，版本由各 Minecraft 版本指定。

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use reqwest::Client;
use serde::Deserialize;

use crate::install::{Download, fetch_json, safe_join};

const ALL_URL: &str = "https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

pub(crate) struct Java {
    pub files: Vec<Download>,
    pub executable: PathBuf,
}

#[derive(Deserialize)]
struct Runtime {
    manifest: Remote,
}

#[derive(Deserialize)]
struct Remote {
    url: String,
    sha1: String,
}

#[derive(Deserialize)]
struct Manifest {
    files: HashMap<String, Entry>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Entry {
    File {
        downloads: Downloads,
        #[serde(default)]
        executable: bool,
    },
    Link {
        target: String,
    },
    Directory,
}

#[derive(Deserialize)]
struct Downloads {
    raw: Remote,
}

fn platform() -> Result<&'static str, String> {
    use std::env::consts::{ARCH, OS};
    match (OS, ARCH) {
        ("windows", "x86_64") => Ok("windows-x64"),
        ("windows", "aarch64") => Ok("windows-arm64"),
        ("windows", "x86") => Ok("windows-x86"),
        ("linux", "x86_64") => Ok("linux"),
        ("linux", "x86") => Ok("linux-i386"),
        ("macos", "x86_64") => Ok("mac-os"),
        ("macos", "aarch64") => Ok("mac-os-arm64"),
        _ => Err(format!("Mojang 沒有提供 {OS} {ARCH} 的 Java")),
    }
}

pub(crate) async fn plan(client: &Client, component: &str, dir: &Path) -> Result<Java, String> {
    let platform = platform()?;
    let root = safe_join(&dir.join("runtime"), component)?;

    // 這份清單沒有固定的雜湊值，每次重新下載
    let mut all: HashMap<String, HashMap<String, Vec<Runtime>>> = client
        .get(ALL_URL)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let mut find = |platform: &str| all.get_mut(platform)?.remove(component)?.into_iter().next();
    // Apple 晶片沒有舊版 Java，改用 Intel 版透過 Rosetta 執行
    let runtime = find(platform)
        .or_else(|| {
            (platform == "mac-os-arm64")
                .then(|| find("mac-os"))
                .flatten()
        })
        .ok_or_else(|| format!("Mojang 沒有提供這個平台的 {component}"))?;

    let manifest = Download {
        url: runtime.manifest.url,
        sha1: runtime.manifest.sha1,
        path: root.with_extension("json"),
        executable: false,
    };
    let manifest: Manifest = fetch_json(client, &manifest).await?;

    let mut files = Vec::new();
    for (name, entry) in manifest.files {
        let path = safe_join(&root, &name)?;
        match entry {
            Entry::File {
                downloads,
                executable,
            } => files.push(Download {
                url: downloads.raw.url,
                sha1: downloads.raw.sha1,
                path,
                executable,
            }),
            Entry::Link { target } => link(&name, &target, &path).await?,
            Entry::Directory => {}
        }
    }

    let executable = root.join(match std::env::consts::OS {
        "windows" => "bin/javaw.exe",
        "macos" => "jre.bundle/Contents/Home/bin/java",
        _ => "bin/java",
    });
    Ok(Java { files, executable })
}

/// 連結目標是相對路徑，可以往上層走，但不能超出執行環境的資料夾
fn link_stays_inside(name: &str, target: &str) -> bool {
    let mut depth = Path::new(name).components().count() as i32 - 1;
    Path::new(target).components().all(|part| {
        match part {
            Component::Normal(_) => depth += 1,
            Component::ParentDir => depth -= 1,
            Component::CurDir => {}
            _ => return false,
        }
        depth >= 0
    })
}

async fn link(name: &str, target: &str, path: &Path) -> Result<(), String> {
    if !link_stays_inside(name, target) {
        return Err(format!("Java 清單裡有不安全的連結：{name}"));
    }
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }
        if tokio::fs::symlink_metadata(path).await.is_err() {
            tokio::fs::symlink(target, path)
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_cannot_escape() {
        assert!(link_stays_inside("legal/a/LICENSE", "../b/LICENSE"));
        assert!(!link_stays_inside("legal/LICENSE", "../../x"));
        assert!(!link_stays_inside("a", "/etc/passwd"));
    }
}
