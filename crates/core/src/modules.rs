//! 模塊：玩家把幾個模組組成一組，整組啟用或停用。存在遊戲資料夾的 `modules.json`。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::content::replace_file;

const FILE: &str = "modules.json";

/// 零件放在水晶的第幾格，鍵是「種類/檔名」
pub type Sockets = BTreeMap<String, usize>;

const SOCKETS: &str = "sockets.json";

/// 只是版面位置，讀不到就照順序排
pub fn load_sockets(game_dir: &Path) -> Sockets {
    std::fs::read(game_dir.join(SOCKETS))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_sockets(game_dir: &Path, sockets: &Sockets) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(sockets).map_err(|e| e.to_string())?;
    replace_file(&game_dir.join(SOCKETS), &json).map_err(|e| format!("無法儲存版面：{e}"))
}

/// 名稱對應模組檔名
pub type Modules = BTreeMap<String, BTreeSet<String>>;

/// 沒有檔案時是空的。內容壞掉時回報錯誤，避免之後存檔蓋掉。
pub fn load(game_dir: &Path) -> Result<Modules, String> {
    let error = |e: &dyn std::fmt::Display| format!("無法讀取模塊：{e}");
    match std::fs::read(game_dir.join(FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| error(&e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Modules::new()),
        Err(e) => Err(error(&e)),
    }
}

pub fn save(game_dir: &Path, modules: &Modules) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(modules).map_err(|e| e.to_string())?;
    replace_file(&game_dir.join(FILE), &json).map_err(|e| format!("無法儲存模塊：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_and_load() {
        let dir = std::env::temp_dir().join(format!("twiliun-modules-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir).unwrap(), Modules::new());
        let modules = Modules::from([("QOL".to_owned(), BTreeSet::from(["a.jar".to_owned()]))]);
        save(&dir, &modules).unwrap();
        let loaded = load(&dir);
        let sockets = Sockets::from([("mod/a.jar".to_owned(), 4)]);
        save_sockets(&dir, &sockets).unwrap();
        assert_eq!(load_sockets(&dir), sockets);
        std::fs::write(dir.join(FILE), "壞掉").unwrap();
        let broken = load(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(loaded.unwrap(), modules);
        assert!(broken.is_err());
    }
}
