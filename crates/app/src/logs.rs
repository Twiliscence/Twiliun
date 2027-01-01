//! 遊戲日誌檔：`logs/game-<開始時間的 Unix 秒數>.log`，只留最近幾次。
//! 寫進來的內容來自 `launch::events`，存取權杖已經換成 `***`。

use std::fs::{self, File};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP: usize = 10;
/// 畫面上最多顯示的行數
pub const LINES: usize = 500;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn path(data_dir: &Path, started: u64) -> std::path::PathBuf {
    data_dir.join("logs").join(format!("game-{started}.log"))
}

/// 各次遊戲開始的時間，新的在前
pub fn list(data_dir: &Path) -> Vec<u64> {
    let mut list: Vec<u64> = fs::read_dir(data_dir.join("logs"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            name.strip_prefix("game-")?
                .strip_suffix(".log")?
                .parse()
                .ok()
        })
        .collect();
    list.sort_unstable_by(|a, b| b.cmp(a));
    list
}

/// 開新的日誌檔，超過保留數量的舊檔刪掉
pub fn create(data_dir: &Path, started: u64) -> std::io::Result<File> {
    fs::create_dir_all(data_dir.join("logs"))?;
    let file = File::create(path(data_dir, started))?;
    for old in list(data_dir).into_iter().skip(KEEP) {
        // 刪不掉就下次再刪
        let _ = fs::remove_file(path(data_dir, old));
    }
    Ok(file)
}

/// 最後 [`LINES`] 行
pub fn read(data_dir: &Path, started: u64) -> Result<Vec<String>, String> {
    let bytes = fs::read(path(data_dir, started)).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text.lines().rev().take(LINES).map(str::to_owned).collect();
    lines.reverse();
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_recent_logs() {
        let dir = std::env::temp_dir().join(format!("twiliun-logs-{}", std::process::id()));
        for started in 1..=KEEP as u64 + 2 {
            create(&dir, started).unwrap();
        }
        let list = list(&dir);
        assert_eq!((list.len(), list[0], list[KEEP - 1]), (KEEP, 12, 3));
        fs::write(path(&dir, 12), "a\nb\n").unwrap();
        assert_eq!(read(&dir, 12).unwrap(), ["a", "b"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
