//! 每個實例是 `instances/<id>` 一個資料夾，同時是遊戲資料夾。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::content::replace_file;
use crate::install::safe_join;
use crate::limits::Limits;
use crate::loader::Loader;

const CONFIG: &str = "instance.json";
pub const DEFAULT_MEMORY_GB: u32 = 4;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    /// 資料夾名稱
    #[serde(skip)]
    pub id: String,
    pub name: String,
    pub version: String,
    pub memory_gb: u32,
    #[serde(default)]
    pub loader: Option<Loader>,
    /// Twiliscence 專屬實例，版本和模組跟著設定檔走
    #[serde(default)]
    pub twiliscence: bool,
    /// 啟動後直接連線的伺服器
    #[serde(default)]
    pub server: Option<String>,
    /// 記憶體硬上限和 CPU 上限，預設不限制
    #[serde(default)]
    pub limits: Limits,
    /// 遊戲資料夾超過這個大小時提醒
    #[serde(default)]
    pub disk_warning_mb: Option<u64>,
    /// 前一版設定檔的欄位，讀取後轉成 loader
    #[serde(default, skip_serializing)]
    fabric: Option<String>,
}

/// 這個遊戲資料夾的 Minecraft 版本。沒有設定檔時資料夾名稱就是版本
pub(crate) fn version(game_dir: &Path) -> String {
    fs::read(game_dir.join(CONFIG))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Instance>(&bytes).ok())
        .map(|instance| instance.version)
        .or_else(|| Some(game_dir.file_name()?.to_str()?.to_owned()))
        .unwrap_or_default()
}

pub fn game_dir(data_dir: &Path, id: &str) -> Result<PathBuf, String> {
    safe_join(&data_dir.join("instances"), id)
}

/// 沒有設定檔的資料夾是舊版啟動器建立的，資料夾名稱就是版本。
pub fn list(data_dir: &Path) -> Result<Vec<Instance>, String> {
    let root = data_dir.join("instances");
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("無法讀取實例資料夾：{error}")),
    };

    let mut instances = Vec::new();
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        let instance = match fs::read(entry.path().join(CONFIG)) {
            // 設定檔壞掉時一樣列出來，資料夾名稱當版本
            Ok(bytes) => serde_json::from_slice(&bytes).ok(),
            Err(_) => None,
        }
        .unwrap_or_else(|| Instance {
            id: String::new(),
            name: id.clone(),
            version: id.clone(),
            memory_gb: DEFAULT_MEMORY_GB,
            loader: None,
            twiliscence: false,
            server: None,
            limits: Limits::default(),
            disk_warning_mb: None,
            fabric: None,
        });
        let loader = instance.loader.or(instance.fabric.map(Loader::Fabric));
        instances.push(Instance {
            id,
            loader,
            fabric: None,
            ..instance
        });
    }
    instances.sort_by_key(|i| i.name.to_lowercase());
    Ok(instances)
}

/// 伺服器主頁使用的唯一實例。沒有時建立，其他實例不受影響。
pub fn twiliscence(data_dir: &Path) -> Result<Instance, String> {
    let mut found: Vec<Instance> = list(data_dir)?
        .into_iter()
        .filter(|i| i.twiliscence)
        .collect();
    if !found.is_empty() {
        let index = found
            .iter()
            .position(|i| i.id == "Twiliscence")
            .unwrap_or(0);
        return Ok(found.swap_remove(index));
    }
    // 版本在第一次啟動時由設定檔決定
    let mut instance = create(data_dir, "Twiliscence", "1.21.4", None)?;
    instance.twiliscence = true;
    save(data_dir, &instance)?;
    Ok(instance)
}

/// 名稱轉成三個系統都能用的資料夾名稱
fn folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|".contains(c) {
                '-'
            } else {
                c
            }
        })
        .take(60)
        .collect();
    let cleaned = cleaned.trim_matches([' ', '.']);
    // Windows 保留的裝置名稱
    let stem = cleaned.split('.').next().unwrap_or_default().to_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if cleaned.is_empty() || reserved {
        "instance".to_owned()
    } else {
        cleaned.to_owned()
    }
}

pub fn create(
    data_dir: &Path,
    name: &str,
    version: &str,
    loader: Option<Loader>,
) -> Result<Instance, String> {
    let name = match name.trim() {
        "" => version,
        name => name,
    };
    let root = data_dir.join("instances");
    fs::create_dir_all(&root).map_err(|e| format!("無法建立實例資料夾：{e}"))?;

    let base = folder_name(name);
    let mut id = base.clone();
    let mut number = 1;
    // create_dir 在資料夾已存在時失敗，不會覆蓋別的實例
    loop {
        match fs::create_dir(game_dir(data_dir, &id)?) {
            Ok(()) => break,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                number += 1;
                id = format!("{base} ({number})");
            }
            Err(error) => return Err(format!("無法建立實例：{error}")),
        }
    }

    let instance = Instance {
        id,
        name: name.to_owned(),
        version: version.to_owned(),
        memory_gb: DEFAULT_MEMORY_GB,
        loader,
        twiliscence: false,
        server: None,
        limits: Limits::default(),
        disk_warning_mb: None,
        fabric: None,
    };
    if instance.loader.is_some() {
        fs::create_dir_all(game_dir(data_dir, &instance.id)?.join("mods"))
            .map_err(|e| format!("無法建立 mods 資料夾：{e}"))?;
    }
    save(data_dir, &instance)?;
    Ok(instance)
}

pub fn save(data_dir: &Path, instance: &Instance) -> Result<(), String> {
    let path = game_dir(data_dir, &instance.id)?.join(CONFIG);
    let json = serde_json::to_vec_pretty(instance).map_err(|e| e.to_string())?;
    replace_file(&path, &json).map_err(|e| format!("無法儲存實例設定：{e}"))
}

/// 移到資源回收筒，裡面的世界還救得回來。
pub fn delete(data_dir: &Path, id: &str) -> Result<(), String> {
    trash::delete(game_dir(data_dir, id)?).map_err(|e| format!("無法刪除實例：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(folder_name("生存 1.21"), "生存 1.21");
        assert_eq!(folder_name("../../x"), "-..-x");
        assert_eq!(folder_name(" .. "), "instance");
        assert_eq!(folder_name("con.txt"), "instance");
        assert_eq!(folder_name("COM1"), "instance");
    }

    #[test]
    fn single_twiliscence_instance() {
        let dir = std::env::temp_dir().join(format!("twiliun-single-{}", std::process::id()));
        create(&dir, "Twiliscence", "1.0", None).unwrap();
        let first = twiliscence(&dir).unwrap();
        let again = twiliscence(&dir).unwrap();
        let count = list(&dir).unwrap().len();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(first.id, "Twiliscence (2)");
        assert_eq!((again, count), (first, 2));
    }

    #[test]
    fn create_list_and_adopt() {
        let dir = std::env::temp_dir().join(format!("twiliun-test-{}", std::process::id()));
        let first = create(&dir, "a", "1.0", None).unwrap();
        let second = create(&dir, "a", "2.0", Some(Loader::Fabric("0.1".into()))).unwrap();
        assert_eq!((first.id.as_str(), second.id.as_str()), ("a", "a (2)"));
        fs::create_dir_all(dir.join("instances").join("1.12.2")).unwrap();

        let all = list(&dir).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].version, "1.12.2");
        assert_eq!(all[1], first);
    }
}
