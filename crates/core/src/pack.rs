//! Twiliscence 專屬實例。版本、載入器、伺服器和模組都由一份 JSON 設定，
//! 改設定檔就能更新玩家的實例，啟動器不用重新發布。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::content::{exists, free_name, replace_file};
use crate::install::{Download, download_all_now, fetch_text};
use crate::instances::{self, Instance};
use crate::loader::Loader;

/// 設定檔沒有指定伺服器，或還沒有設定檔時連到這裡
pub const DEFAULT_SERVER: &str = "launcher.twiliscence.com";
const PACK_URL: &str = "https://launcher.twiliscence.com/pack.json";
/// 資料夾裡有這個檔案時取代網路上的設定，用來測試
const LOCAL_PACK: &str = "twiliscence.json";
/// 上次成功取得的設定，連不上時使用
const CACHED_PACK: &str = "pack.json";
/// 啟動器放進 mods 的檔名清單，玩家自己放的模組不在裡面
const MANAGED_MODS: &str = "managed-mods.json";
/// 玩家對選用模組的選擇
const OPTIONAL_MODS: &str = "optional-mods.json";

pub(crate) type Choices = BTreeMap<String, bool>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pack {
    pub name: String,
    pub minecraft: String,
    #[serde(default)]
    pub loader: Option<Loader>,
    /// 啟動後直接連線的伺服器，`主機` 或 `主機:連接埠`
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub mods: Vec<Mod>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mod {
    pub file: String,
    pub url: String,
    pub sha1: String,
    /// 玩家可以停用
    #[serde(default)]
    pub optional: bool,
    /// 顯示名稱
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// 選用模組在玩家沒選過時是否啟用，省略時不啟用
    #[serde(default)]
    pub default: Option<bool>,
}

impl Mod {
    /// 有顯示名稱時用名稱記錄選擇，模組改版換檔名後仍然有效
    pub(crate) fn key(&self) -> String {
        self.name.as_ref().unwrap_or(&self.file).to_lowercase()
    }

    pub(crate) fn enabled(&self, choices: &Choices) -> bool {
        !self.optional
            || choices
                .get(&self.key())
                .copied()
                .unwrap_or(self.default.unwrap_or(false))
    }
}

/// 檔名會直接寫進 mods 資料夾，不可以帶路徑
fn valid_mod_name(name: &str) -> bool {
    name.ends_with(".jar") && !name.starts_with('.') && !name.contains(['/', '\\', ':'])
}

fn parse(json: &str) -> Result<Pack, String> {
    let pack: Pack =
        serde_json::from_str(json).map_err(|e| format!("Twiliscence 設定檔格式錯誤：{e}"))?;
    if let Some(bad) = pack.mods.iter().find(|m| !valid_mod_name(&m.file)) {
        return Err(format!("模組檔名無效：{}", bad.file));
    }
    // Windows 的檔名不分大小寫
    let mut names = HashSet::new();
    if let Some(twice) = pack
        .mods
        .iter()
        .find(|m| !names.insert(m.file.to_lowercase()))
    {
        return Err(format!("模組檔名重複：{}", twice.file));
    }
    let mut keys = HashSet::new();
    if let Some(twice) = pack
        .mods
        .iter()
        .find(|m| m.optional && !keys.insert(m.key()))
    {
        return Err(format!("選用模組名稱重複：{}", twice.key()));
    }
    if let Some(server) = &pack.server
        && (server.is_empty() || server.starts_with('-') || server.contains(char::is_whitespace))
    {
        return Err(format!("伺服器位址無效：{server}"));
    }
    Ok(pack)
}

/// 不連網，讀測試用設定或上次取得的設定
pub fn cached(data_dir: &Path, game_dir: &Path) -> Result<Option<Pack>, String> {
    std::fs::read_to_string(data_dir.join(LOCAL_PACK))
        .or_else(|_| std::fs::read_to_string(game_dir.join(CACHED_PACK)))
        .ok()
        .map(|json| parse(&json))
        .transpose()
}

pub(crate) fn choices(game_dir: &Path) -> Choices {
    std::fs::read(game_dir.join(OPTIONAL_MODS))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(crate) fn save_choices(game_dir: &Path, choices: &Choices) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(choices).map_err(|e| e.to_string())?;
    replace_file(&game_dir.join(OPTIONAL_MODS), &json).map_err(|e| format!("無法儲存模組選擇：{e}"))
}

pub(crate) fn managed(game_dir: &Path) -> Vec<String> {
    std::fs::read(game_dir.join(MANAGED_MODS))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write_managed(game_dir: &Path, names: &[&String]) -> Result<(), String> {
    let json = serde_json::to_vec(names).map_err(|e| e.to_string())?;
    replace_file(&game_dir.join(MANAGED_MODS), &json)
}

/// 取得最新設定並寫入快取，不動任何模組。
/// 網站上拿不到設定，也沒有上次的紀錄時回傳 None
pub async fn fetch(
    client: &Client,
    data_dir: &Path,
    game_dir: &Path,
) -> Result<Option<Pack>, String> {
    if let Ok(json) = tokio::fs::read_to_string(data_dir.join(LOCAL_PACK)).await {
        return parse(&json).map(Some);
    }
    let cached = game_dir.join(CACHED_PACK);
    match fetch_text(client, PACK_URL).await {
        Ok(json) => {
            let pack = parse(&json)?;
            // 寫不進快取不影響這次啟動
            let _ = replace_file(&cached, json.as_bytes());
            Ok(Some(pack))
        }
        Err(_) => match tokio::fs::read_to_string(cached).await {
            Ok(json) => parse(&json).map(Some),
            Err(_) => Ok(None),
        },
    }
}

/// 下載必要和玩家啟用的模組，移除之前由啟動器放入、現在不需要的模組。
async fn sync_mods(client: &Client, mods: &[Mod], game_dir: &Path) -> Result<(), String> {
    let folder = game_dir.join("mods");
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(|e| format!("無法建立 mods 資料夾：{e}"))?;
    let choices = choices(game_dir);
    let wanted: Vec<&Mod> = mods.iter().filter(|m| m.enabled(&choices)).collect();
    let previous = managed(game_dir);

    // 玩家自己放的同名檔案移到停用資料夾，下載時才不會蓋掉
    for m in &wanted {
        let path = folder.join(&m.file);
        if !exists(&path) || previous.iter().any(|n| n.eq_ignore_ascii_case(&m.file)) {
            continue;
        }
        let bytes = tokio::fs::read(&path)
            .await
            .map_err(|e| format!("無法讀取 {}：{e}", m.file))?;
        let sha1: String = Sha1::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if !sha1.eq_ignore_ascii_case(&m.sha1) {
            let disabled = game_dir.join("mods-disabled");
            std::fs::create_dir_all(&disabled).map_err(|e| e.to_string())?;
            let stem = &m.file[..m.file.len() - ".jar".len()];
            let name = free_name(&[&disabled], stem, ".jar");
            std::fs::rename(&path, disabled.join(name))
                .map_err(|e| format!("無法移開同名模組 {}：{e}", m.file))?;
        }
    }

    // 先記下要下載的檔名，下載中斷時這些檔案不會被當成玩家的模組
    let current: Vec<&String> = wanted.iter().map(|m| &m.file).collect();
    let mut pending: Vec<&String> = previous.iter().collect();
    pending.extend(current.iter().filter(|n| !previous.contains(n)));
    write_managed(game_dir, &pending)?;

    let files = wanted
        .iter()
        .map(|m| Download {
            url: m.url.clone(),
            sha1: m.sha1.clone(),
            path: folder.join(&m.file),
            executable: false,
        })
        .collect();
    download_all_now(client, files).await?;

    for old in &previous {
        if valid_mod_name(old) && !current.iter().any(|n| n.eq_ignore_ascii_case(old)) {
            match tokio::fs::remove_file(folder.join(old)).await {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("無法移除舊模組 {old}：{e}"));
                }
                _ => {}
            }
        }
    }
    write_managed(game_dir, &current)
}

/// 取得最新設定，同步模組，回傳更新後的實例。
pub async fn sync(
    client: Client,
    data_dir: std::path::PathBuf,
    mut instance: Instance,
) -> Result<Instance, String> {
    let game_dir = instances::game_dir(&data_dir, &instance.id)?;
    // 沒有設定時沿用實例目前的版本和模組
    let mut server = None;
    if let Some(pack) = fetch(&client, &data_dir, &game_dir).await? {
        sync_mods(&client, &pack.mods, &game_dir).await?;
        instance.version = pack.minecraft;
        instance.loader = pack.loader;
        server = pack.server;
    }
    instance.server = Some(server.unwrap_or_else(|| DEFAULT_SERVER.to_owned()));
    instances::save(&data_dir, &instance)?;
    Ok(instance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_file_is_valid() {
        let pack = parse(include_str!("../../../docs/pack.example.json")).unwrap();
        assert_eq!(pack.minecraft, "1.21.4");
    }

    #[test]
    fn rejects_unsafe_values() {
        for bad in ["../a.jar", "a\\b.jar", "C:a.jar", "a.exe", ".a.jar"] {
            assert!(!valid_mod_name(bad), "{bad}");
        }
        assert!(parse(r#"{"name":"n","minecraft":"1","server":"--demo"}"#).is_err());
        let same = r#"{"file":"a.jar","url":"u","sha1":"s"},{"file":"A.jar","url":"u","sha1":"s"}"#;
        assert!(
            parse(&format!(
                r#"{{"name":"n","minecraft":"1","mods":[{same}]}}"#
            ))
            .is_err()
        );
    }

    // 需要網路，手動執行：TWILIUN_TEST_DIR=<資料夾> cargo test -p twiliun-core syncs_the_example -- --ignored
    #[tokio::test]
    #[ignore = "會下載模組"]
    async fn syncs_the_example() {
        let dir = std::path::PathBuf::from(std::env::var("TWILIUN_TEST_DIR").unwrap());
        let game_dir = instances::game_dir(&dir, "1.21.4").unwrap();
        std::fs::create_dir_all(&game_dir).unwrap();
        std::fs::write(
            dir.join(LOCAL_PACK),
            include_str!("../../../docs/pack.example.json"),
        )
        .unwrap();
        let instance = instances::list(&dir)
            .unwrap()
            .into_iter()
            .find(|i| i.id == "1.21.4")
            .unwrap();
        let client = crate::install::client().unwrap();
        let synced = sync(client, dir, instance).await.unwrap();
        assert_eq!(synced.server.as_deref(), Some("launcher.twiliscence.com"));
        assert!(game_dir.join("mods").read_dir().unwrap().next().is_some());
    }

    #[tokio::test]
    async fn disabled_optional_mods_stay_out() {
        let dir = std::env::temp_dir().join(format!("twiliun-optional-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::write(dir.join("mods/map.jar"), b"").unwrap();
        std::fs::write(dir.join(MANAGED_MODS), r#"["map.jar"]"#).unwrap();
        let pack = parse(
            r#"{"name":"n","minecraft":"1","mods":[
                {"file":"map.jar","url":"u","sha1":"s","optional":true,"default":true}]}"#,
        )
        .unwrap();
        assert!(pack.mods[0].enabled(&Choices::new()));
        save_choices(&dir, &Choices::from([("map.jar".to_owned(), false)])).unwrap();

        // 網址無效，若嘗試下載會失敗
        sync_mods(&Client::new(), &pack.mods, &dir).await.unwrap();

        let exists = dir.join("mods/map.jar").exists();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!exists);
    }

    #[tokio::test]
    async fn keeps_a_player_file_with_the_same_name() {
        let dir = std::env::temp_dir().join(format!("twiliun-same-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::write(dir.join("mods/a.jar"), b"mine").unwrap();
        let pack =
            parse(r#"{"name":"n","minecraft":"1","mods":[{"file":"a.jar","url":"u","sha1":"s"}]}"#)
                .unwrap();

        assert!(sync_mods(&Client::new(), &pack.mods, &dir).await.is_err());

        let kept = std::fs::read(dir.join("mods-disabled/a (2).jar")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(kept, b"mine");
    }

    #[tokio::test]
    async fn removes_only_managed_mods() {
        let dir = std::env::temp_dir().join(format!("twiliun-pack-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mods")).unwrap();
        std::fs::write(dir.join("mods/old.jar"), b"").unwrap();
        std::fs::write(dir.join("mods/mine.jar"), b"").unwrap();
        std::fs::write(dir.join(MANAGED_MODS), r#"["old.jar"]"#).unwrap();

        sync_mods(&Client::new(), &[], &dir).await.unwrap();

        let (old, mine) = (dir.join("mods/old.jar"), dir.join("mods/mine.jar"));
        let result = (old.exists(), mine.exists());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result, (false, true));
    }
}
