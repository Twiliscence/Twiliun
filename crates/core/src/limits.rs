//! 限制遊戲的記憶體和 CPU，以及計算磁碟用量。
//!
//! Windows 用 Job Object，Linux 用 cgroup v2（透過 `systemd-run --user --scope`）。
//! 兩邊都不會在啟動器結束時關閉遊戲。

use std::path::Path;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};

/// `None` 是不限制
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// 整個程序的記憶體上限，包含 Java heap 以外的部分
    pub memory_mb: Option<u64>,
    /// 佔整台電腦 CPU 的百分比，不是單一核心
    pub cpu_percent: Option<u32>,
}

/// 這台電腦能不能用各項限制，`Err` 是不能用的原因
#[derive(Debug, Clone)]
pub struct Support {
    pub memory: Result<(), String>,
    pub cpu: Result<(), String>,
}

/// heap 之外還要留給 JVM、原生程式庫和顯示卡驅動
// shortcut: 估計值，沒有官方數字；玩家回報模組包記憶體不足時調高
pub fn min_memory_mb(heap_gb: u32) -> u64 {
    let heap = u64::from(heap_gb) * 1024;
    heap + (heap / 4).max(1024)
}

/// 至少一個核心的量，且不低於 10%
pub fn min_cpu_percent() -> u32 {
    100u32.div_ceil(cpus()).max(10)
}

fn cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

impl Limits {
    pub fn validate(&self, heap_gb: u32) -> Result<(), String> {
        let memory = min_memory_mb(heap_gb);
        if self.memory_mb.is_some_and(|mb| mb < memory) {
            return Err(format!(
                "記憶體上限太低，遊戲記憶體 {heap_gb} GB 至少要 {memory} MB"
            ));
        }
        let cpu = min_cpu_percent();
        if self.cpu_percent.is_some_and(|p| !(cpu..=100).contains(&p)) {
            return Err(format!("CPU 上限要在 {cpu}% 到 100% 之間"));
        }
        Ok(())
    }
}

/// 啟動程式並套用限制，stdout 和 stderr 接管線。
/// 限制套用失敗時回傳錯誤，不會讓遊戲在沒有限制的狀態下執行。
pub fn spawn(
    program: &Path,
    args: &[String],
    dir: &Path,
    heap_gb: u32,
    limits: &Limits,
) -> Result<Child, String> {
    limits.validate(heap_gb)?;
    spawn_limited(program, args, dir, limits)
}

fn start(mut command: Command, dir: &Path) -> Result<Child, String> {
    command
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("無法執行 Java：{e}"))
}

fn plain(program: &Path, args: &[String], dir: &Path) -> Result<Child, String> {
    let mut command = Command::new(program);
    command.args(args);
    start(command, dir)
}

#[cfg(windows)]
pub fn support() -> Support {
    Support {
        memory: Ok(()),
        cpu: Ok(()),
    }
}

#[cfg(windows)]
fn spawn_limited(
    program: &Path,
    args: &[String],
    dir: &Path,
    limits: &Limits,
) -> Result<Child, String> {
    if *limits == Limits::default() {
        return plain(program, args, dir);
    }
    let job = job::create(limits)?;
    let mut child = plain(program, args, dir)?;
    // shortcut: 啟動到加入 job 之間有極短空檔，這段時間開的子程序不受限；
    // JVM 啟動時不開子程序。需要時改用 CREATE_SUSPENDED。
    if let Err(error) = job::assign(&job, &child) {
        let _ = child.start_kill();
        return Err(error);
    }
    // job 的 handle 在這裡關閉。沒有設 KILL_ON_JOB_CLOSE，限制會留到遊戲結束
    Ok(child)
}

#[cfg(windows)]
mod job {
    use std::io::Error;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null;

    use tokio::process::Child;
    use windows_sys::Win32::System::JobObjects::*;

    use super::Limits;

    fn set<T>(job: &OwnedHandle, class: JOBOBJECTINFOCLASS, info: &T) -> Result<(), String> {
        // SAFETY: info 是和 class 對應的結構，長度就是它的大小
        let ok = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                class,
                std::ptr::from_ref(info).cast(),
                size_of::<T>() as u32,
            )
        };
        if ok == 0 {
            return Err(format!("無法設定資源限制：{}", Error::last_os_error()));
        }
        Ok(())
    }

    pub fn create(limits: &Limits) -> Result<OwnedHandle, String> {
        // SAFETY: 兩個參數都允許 null
        let handle = unsafe { CreateJobObjectW(null(), null()) };
        if handle.is_null() {
            return Err(format!("無法建立 Job Object：{}", Error::last_os_error()));
        }
        // SAFETY: 剛建立的 handle，只有這裡持有
        let job = unsafe { OwnedHandle::from_raw_handle(handle) };
        if let Some(mb) = limits.memory_mb {
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.JobMemoryLimit = usize::try_from(mb.saturating_mul(1 << 20)).unwrap_or(usize::MAX);
            set(&job, JobObjectExtendedLimitInformation, &info)?;
        }
        if let Some(percent) = limits.cpu_percent {
            let mut info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
                ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE
                    | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
                ..Default::default()
            };
            // 單位是萬分之一
            info.Anonymous.CpuRate = percent * 100;
            set(&job, JobObjectCpuRateControlInformation, &info)?;
        }
        Ok(job)
    }

    pub fn assign(job: &OwnedHandle, child: &Child) -> Result<(), String> {
        let Some(process) = child.raw_handle() else {
            return Err("遊戲已經結束，無法套用資源限制".to_owned());
        };
        // SAFETY: 兩個 handle 在呼叫期間都有效
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process) } == 0 {
            return Err(format!("無法套用資源限制：{}", Error::last_os_error()));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub fn support() -> Support {
    let controllers = linux::controllers();
    let has = |name: &str| match &controllers {
        Ok(list) if list.split_whitespace().any(|c| c == name) => Ok(()),
        Ok(_) => Err(format!("systemd 使用者服務沒有取得 {name} 控制器")),
        Err(error) => Err(error.clone()),
    };
    Support {
        memory: has("memory"),
        cpu: has("cpu"),
    }
}

#[cfg(target_os = "linux")]
fn spawn_limited(
    program: &Path,
    args: &[String],
    dir: &Path,
    limits: &Limits,
) -> Result<Child, String> {
    if *limits == Limits::default() {
        return plain(program, args, dir);
    }
    let support = support();
    let mut properties = Vec::new();
    if let Some(mb) = limits.memory_mb {
        support.memory?;
        properties.push(format!("--property=MemoryMax={mb}M"));
        // 不關掉 swap 的話，超過上限的部分會換到 swap
        properties.push("--property=MemorySwapMax=0".to_owned());
    }
    if let Some(percent) = limits.cpu_percent {
        support.cpu?;
        // CPUQuota 以單一核心為 100%
        properties.push(format!("--property=CPUQuota={}%", percent * cpus()));
    }

    // systemd 254 起 scope 預設會展開參數裡的 $，舊版沒有這個選項
    let mut options = vec!["--user", "--scope", "--quiet", "--collect"];
    let works = |options: &[&str]| {
        std::process::Command::new("systemd-run")
            .args(options)
            .args(&properties)
            .args(["--", "true"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    };
    options.push("--expand-environment=no");
    if !works(&options) {
        options.pop();
        if !works(&options) {
            return Err("無法用 systemd-run 套用資源限制".to_owned());
        }
    }

    let mut command = Command::new("systemd-run");
    command
        .args(options)
        .args(&properties)
        .arg("--")
        .arg(program)
        .args(args);
    start(command, dir)
}

#[cfg(target_os = "linux")]
mod linux {
    /// systemd 使用者服務可以分配給子單位的 cgroup 控制器
    pub fn controllers() -> Result<String, String> {
        let status = std::fs::read_to_string("/proc/self/status")
            .map_err(|e| format!("無法讀取使用者編號：{e}"))?;
        let uid = status
            .lines()
            .find_map(|line| line.strip_prefix("Uid:"))
            .and_then(|ids| ids.split_whitespace().next())
            .ok_or("無法讀取使用者編號")?;
        std::fs::read_to_string(format!(
            "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/cgroup.controllers"
        ))
        .map_err(|_| "需要 cgroup v2 和 systemd 使用者服務".to_owned())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn support() -> Support {
    let unsupported = || Err("這個作業系統不支援資源限制".to_owned());
    Support {
        memory: unsupported(),
        cpu: unsupported(),
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn spawn_limited(
    program: &Path,
    args: &[String],
    dir: &Path,
    limits: &Limits,
) -> Result<Child, String> {
    if *limits == Limits::default() {
        return plain(program, args, dir);
    }
    Err("這個作業系統不支援資源限制".to_owned())
}

/// 資料夾裡所有檔案的大小總和（位元組）。不跟隨符號連結和 junction，資料夾不存在時是 0。
/// 檔案很多時要花一些時間，介面要放到背景執行。
// shortcut: 算的是檔案長度，不是實際佔用的磁區
pub fn disk_usage(dir: &Path) -> Result<u64, String> {
    use std::io::ErrorKind::NotFound;

    let error = |e: std::io::Error| format!("無法計算磁碟用量：{e}");
    let mut total = 0;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            // 遊戲執行中可能刪掉檔案
            Err(e) if e.kind() == NotFound => continue,
            Err(e) => return Err(error(e)),
        };
        for entry in entries {
            let entry = entry.map_err(error)?;
            match entry.metadata() {
                Ok(metadata) if metadata.is_dir() => pending.push(entry.path()),
                Ok(metadata) if metadata.is_file() => total += metadata.len(),
                Ok(_) => {}
                Err(e) if e.kind() == NotFound => {}
                Err(e) => return Err(error(e)),
            }
        }
    }
    Ok(total)
}

/// 用量超過上限時回傳超出的位元組數。只用來警告，不會阻止寫入。
pub fn disk_over_limit(used: u64, limit_mb: u64) -> Option<u64> {
    used.checked_sub(limit_mb.saturating_mul(1 << 20))
        .filter(|over| *over > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_limits_that_are_too_low() {
        let limits = |memory_mb, cpu_percent| Limits {
            memory_mb,
            cpu_percent,
        };
        assert_eq!(min_memory_mb(2), 3072);
        assert_eq!(min_memory_mb(8), 10240);
        assert!(Limits::default().validate(4).is_ok());
        assert!(limits(Some(5120), Some(100)).validate(4).is_ok());
        assert!(limits(Some(5119), None).validate(4).is_err());
        assert!(
            limits(None, Some(min_cpu_percent() - 1))
                .validate(4)
                .is_err()
        );
        assert!(limits(None, Some(101)).validate(4).is_err());
    }

    #[test]
    fn counts_disk_usage() {
        let dir = std::env::temp_dir().join(format!("twiliun-disk-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::write(dir.join("x"), [0; 10]).unwrap();
        std::fs::write(dir.join("a/y"), vec![0; 1 << 20]).unwrap();
        let used = disk_usage(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(used, Ok((1 << 20) + 10));
        assert_eq!(disk_usage(&dir), Ok(0));
        assert_eq!(disk_over_limit((1 << 20) + 10, 1), Some(10));
        assert_eq!(disk_over_limit(1 << 20, 1), None);
    }

    /// 由下面的測試當子程序執行，平常不做事
    #[cfg(windows)]
    #[test]
    fn child_probe() {
        use std::time::{Duration, Instant};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

        let Ok(mode) = std::env::var("TWILIUN_LIMIT_PROBE") else {
            return;
        };
        // 等父程序把自己加進 job、關掉 handle
        std::thread::sleep(Duration::from_millis(500));
        if mode == "memory" {
            let mut bytes = Vec::<u8>::new();
            let ok = bytes.try_reserve_exact(1 << 30).is_ok();
            println!("PROBE={}", u8::from(ok));
            return;
        }
        let cpu_time = || {
            let mut t = [Default::default(); 4];
            let [created, exited, kernel, user] = &mut t;
            // SAFETY: 目前程序的 handle 和四個可寫入的 FILETIME
            unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
            let ticks = |f: &windows_sys::Win32::Foundation::FILETIME| {
                (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)
            };
            (ticks(kernel) + ticks(user)) as f64 / 1e7
        };
        let (before, started) = (cpu_time(), Instant::now());
        std::thread::scope(|scope| {
            for _ in 0..cpus() {
                scope.spawn(|| while started.elapsed() < Duration::from_secs(3) {});
            }
        });
        let used = (cpu_time() - before) / started.elapsed().as_secs_f64() / f64::from(cpus());
        println!("PROBE={}", (used * 100.0).round());
    }

    #[cfg(windows)]
    async fn probe(mode: &str, limits: Limits) -> u32 {
        // 環境變數會讓子程序進入量測模式，一般測試流程不受影響
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "limits::tests::child_probe", "--nocapture"])
            .env("TWILIUN_LIMIT_PROBE", mode);
        let job = (limits != Limits::default()).then(|| job::create(&limits).unwrap());
        let child = start(command, &std::env::temp_dir()).unwrap();
        if let Some(job) = &job {
            job::assign(job, &child).unwrap();
        }
        // 模擬啟動器放掉 handle：限制要留著，子程序不能被關掉
        drop(job);
        let output = child.wait_with_output().await.unwrap();
        assert!(output.status.success());
        let text = String::from_utf8_lossy(&output.stdout);
        let value = text.split("PROBE=").nth(1).unwrap();
        value.split_whitespace().next().unwrap().parse().unwrap()
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn job_object_enforces_limits() {
        let memory = Limits {
            memory_mb: Some(256),
            cpu_percent: None,
        };
        assert_eq!(probe("memory", Limits::default()).await, 1);
        assert_eq!(probe("memory", memory).await, 0);

        let cpu = Limits {
            memory_mb: None,
            cpu_percent: Some(10),
        };
        let free = probe("cpu", Limits::default()).await;
        let capped = probe("cpu", cpu).await;
        println!("CPU 使用率：不限制 {free}%，限制 10% 時 {capped}%");
        assert!(capped <= 15, "限制 10%，實際 {capped}%");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn spawn_applies_valid_limits() {
        let limits = Limits {
            memory_mb: Some(min_memory_mb(1)),
            cpu_percent: Some(100),
        };
        let args = ["/c".to_owned(), "echo ok".to_owned()];
        let child = spawn(Path::new("cmd"), &args, &std::env::temp_dir(), 1, &limits).unwrap();
        let output = child.wait_with_output().await.unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ok");
    }
}
