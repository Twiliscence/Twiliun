//! 讀最新的遊戲日誌。內容會交給 AI，所以限制大小並遮掉權杖和使用者資料夾路徑。

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const MAX_READ: u64 = 256 << 10;
const MAX_OUTPUT: usize = 64 << 10;
const MAX_LINE: usize = 2000;

/// 小寫比對。出現任何一個就把後面整段遮掉
const MARKERS: [&str; 11] = [
    "accesstoken",
    "access_token",
    "access token",
    "refreshtoken",
    "refresh_token",
    "token:",
    "bearer ",
    "session id",
    "--session",
    "authorization",
    "xbl3.0",
];

fn redact(line: &str, home: Option<&str>) -> String {
    // ASCII 小寫不改變位元組位置
    let lower = line.to_ascii_lowercase();
    let marker = MARKERS
        .iter()
        .filter_map(|m| lower.find(m).map(|at| at + m.len()));
    // JWT 以 eyJ 開頭
    let cut = marker.chain(line.find("eyJ")).min();
    let mut result = match cut {
        Some(at) => format!("{} ***", &line[..at]),
        None => line.to_owned(),
    };
    if let Some(home) = home.filter(|h| h.len() > 3) {
        for form in [home.to_owned(), home.replace('\\', "/")] {
            result = result.replace(&form, "~");
        }
    }
    if let Some((at, _)) = result.char_indices().nth(MAX_LINE) {
        result.truncate(at);
        result.push('…');
    }
    result
}

/// 檔案最後一段。從中間開始讀時丟掉第一行，避免切掉遮蔽用的關鍵字
fn tail(path: &Path) -> Result<String, String> {
    let read = || -> std::io::Result<(bool, Vec<u8>)> {
        let mut file = File::open(path)?;
        let start = file.metadata()?.len().saturating_sub(MAX_READ);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(MAX_READ).read_to_end(&mut bytes)?;
        Ok((start > 0, bytes))
    };
    let (partial, bytes) = read().map_err(|e| format!("無法讀取日誌：{e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(match text.split_once('\n') {
        _ if !partial => text.into_owned(),
        Some((_, rest)) => rest.to_owned(),
        None => String::new(),
    })
}

/// 啟動器存的 `logs/game-<時間>.log` 裡最新的一個
fn launcher_log(data_dir: &Path) -> Option<PathBuf> {
    fs::read_dir(data_dir.join("logs"))
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let time: u64 = name
                .to_str()?
                .strip_prefix("game-")?
                .strip_suffix(".log")?
                .parse()
                .ok()?;
            Some((time, entry.path()))
        })
        .max_by_key(|(time, _)| *time)
        .map(|(_, path)| path)
}

pub fn read(data_dir: &Path, game_dir: &Path, source: &str, lines: usize) -> Result<Value, String> {
    let game = || Some(game_dir.join("logs/latest.log")).filter(|p| p.is_file());
    let found = match source {
        "launcher" => launcher_log(data_dir)
            .map(|p| ("launcher", p))
            .or_else(|| game().map(|p| ("game", p))),
        "game" => game().map(|p| ("game", p)),
        _ => return Err("source 只能是 launcher 或 game".to_owned()),
    };
    let (source, path) = found.ok_or("還沒有遊戲日誌")?;
    let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok();

    let text = tail(&path)?;
    let mut size = 0;
    let mut kept: Vec<String> = text
        .lines()
        .rev()
        .take(lines)
        .map(|line| redact(line, home.as_deref()))
        .take_while(|line| {
            size += line.len() + 1;
            size <= MAX_OUTPUT
        })
        .collect();
    kept.reverse();
    Ok(json!({"source": source, "lines": kept}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_tokens_and_home() {
        for line in [
            "[main] (Session ID is token:SECRET:uuid)",
            "args: [--accessToken, SECRET, --version]",
            "Authorization: Bearer SECRET",
            "x eyJhbGciOi.SECRET.sig",
            "{\"refresh_token\":\"SECRET\"}",
        ] {
            let clean = redact(line, None);
            assert!(!clean.contains("SECRET"), "{clean}");
        }
        let line = r"讀取 C:\Users\someone\a 和 C:/Users/someone/b";
        assert_eq!(redact(line, Some(r"C:\Users\someone")), r"讀取 ~\a 和 ~/b");
        assert_eq!(
            redact(&"字".repeat(3000), None).chars().count(),
            MAX_LINE + 1
        );
    }

    #[test]
    fn long_files_start_at_a_full_line() {
        let path = std::env::temp_dir().join(format!("twiliun-mcp-tail-{}", std::process::id()));
        let long = "a".repeat(MAX_READ as usize);
        fs::write(&path, format!("token:{long}\nlast\n")).unwrap();
        let text = tail(&path);
        fs::remove_file(&path).unwrap();
        assert_eq!(text.unwrap(), "last\n");
    }
}
