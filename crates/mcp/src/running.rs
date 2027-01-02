//! 判斷遊戲是不是正在執行。啟動器沒有留下紀錄，所以查系統的程序清單，
//! 找命令列帶有 `--gameDir <這個遊戲資料夾>` 的程序。

use std::path::Path;
#[cfg(not(target_os = "linux"))]
use std::process::Command;

fn normalize(text: &str) -> String {
    if cfg!(windows) {
        text.replace('\\', "/").to_lowercase()
    } else {
        text.to_owned()
    }
}

fn uses(command_line: &str, game_dir: &Path) -> bool {
    let line = normalize(command_line);
    line.contains(&normalize("--gameDir")) && line.contains(&normalize(&game_dir.to_string_lossy()))
}

#[cfg(windows)]
fn command_lines() -> Result<Vec<String>, String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = "$ErrorActionPreference='Stop';\
        [Console]::OutputEncoding=[Text.Encoding]::UTF8;\
        Get-CimInstance Win32_Process -Filter \"Name='java.exe' OR Name='javaw.exe'\" | \
        ForEach-Object { $_.CommandLine }";
    run(Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW))
}

#[cfg(target_os = "linux")]
fn command_lines() -> Result<Vec<String>, String> {
    let entries = std::fs::read_dir("/proc").map_err(|e| e.to_string())?;
    Ok(entries
        .flatten()
        // 程序可能在讀取前結束
        .filter_map(|entry| std::fs::read(entry.path().join("cmdline")).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
        .collect())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn command_lines() -> Result<Vec<String>, String> {
    run(Command::new("ps").args(["-axww", "-o", "command="]))
}

#[cfg(not(target_os = "linux"))]
fn run(command: &mut Command) -> Result<Vec<String>, String> {
    let output = command.output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::to_owned)
        .collect())
}

/// 查不到程序清單時也拒絕，避免在遊戲執行中改檔案
pub fn ensure_stopped(game_dir: &Path) -> Result<(), String> {
    let lines =
        command_lines().map_err(|e| format!("無法確認遊戲是否執行中，沒有做任何修改：{e}"))?;
    if lines.iter().any(|line| uses(line, game_dir)) {
        return Err("遊戲正在執行，沒有做任何修改。請關閉遊戲後再試".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_game_directory() {
        let dir = Path::new("/data/instances/Twiliscence");
        assert!(uses(
            "java Main --gameDir /data/instances/Twiliscence --x",
            dir
        ));
        assert!(!uses("java Main --gameDir /data/instances/other", dir));
        assert!(!uses("editor /data/instances/Twiliscence/options.txt", dir));
    }
}
