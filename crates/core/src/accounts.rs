//! 已保存的 Microsoft 帳號。名稱和 UUID 存在 accounts.json，更新權杖只放系統的憑證管理員。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

const FILE: &str = "accounts.json";
const KEYRING_SERVICE: &str = "Twiliun";
/// 只支援單一帳號的版本把更新權杖存在這裡
pub(crate) const LEGACY_USER: &str = "microsoft-refresh-token";

// 清單和憑證要一起改，背景還原和移除帳號可能同時發生
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedAccount {
    pub uuid: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Accounts {
    /// 目前選的帳號的 UUID
    pub selected: Option<String>,
    pub accounts: Vec<SavedAccount>,
}

/// 讀取帳號清單，不需網路。檔案壞掉時回傳錯誤，避免之後的寫入蓋掉原內容。
pub fn load(data_dir: &Path) -> Result<Accounts, String> {
    let path = data_dir.join(FILE);
    let error = |e: String| format!("無法讀取帳號清單 {}：{e}", path.display());
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| error(e.to_string())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Accounts::default()),
        Err(e) => Err(error(e.to_string())),
    }
}

fn save(data_dir: &Path, list: &Accounts) -> Result<(), String> {
    let json = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    let temporary = data_dir.join("accounts.json.tmp");
    // 先寫暫存檔再改名，寫到一半中斷不會弄壞清單
    std::fs::create_dir_all(data_dir)
        .and_then(|()| std::fs::write(&temporary, json))
        .and_then(|()| std::fs::rename(&temporary, data_dir.join(FILE)))
        .map_err(|e| format!("無法儲存帳號清單：{e}"))
}

/// 記住目前選的帳號，不需網路。
pub fn select(data_dir: &Path, uuid: &str) -> Result<(), String> {
    let _guard = lock();
    let mut list = load(data_dir)?;
    if !list.accounts.iter().any(|a| a.uuid == uuid) {
        return Err("找不到這個帳號".to_owned());
    }
    list.selected = Some(uuid.to_owned());
    save(data_dir, &list)
}

/// 移除一個帳號和它的更新權杖。移除的是目前選的帳號時，改選清單的第一個。
pub async fn remove(data_dir: PathBuf, uuid: String) -> Result<(), String> {
    blocking(move |vault| remove_by_user(vault, &data_dir, &uuid)).await
}

pub(crate) fn remove_by_user(vault: &dyn Vault, data_dir: &Path, uuid: &str) -> Result<(), String> {
    // 舊版權杖看不出屬於誰，留著的話可能在下次還原時把移除的帳號加回來
    vault.delete(LEGACY_USER)?;
    forget(vault, data_dir, uuid)
}

/// 權杖失效時刪掉它，帳號留在清單上讓玩家重新登入。
/// 保存的權杖已經不是 `used` 時什麼都不做，回傳 false
pub(crate) fn forget_stale(
    vault: &dyn Vault,
    uuid: &str,
    used: Option<&[u8]>,
) -> Result<bool, String> {
    if vault.get(&token_user(uuid))?.as_deref() != used {
        return Ok(false);
    }
    vault.delete(&token_user(uuid))?;
    Ok(true)
}

pub(crate) trait Vault {
    fn get(&self, user: &str) -> Result<Option<Vec<u8>>, String>;
    fn set(&self, user: &str, secret: &[u8]) -> Result<(), String>;
    /// 本來就沒有這筆也算成功
    fn delete(&self, user: &str) -> Result<(), String>;
}

struct Keyring;

fn entry(user: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, user)
}

fn keyring_error(error: keyring::Error) -> String {
    format!("無法使用系統的憑證管理員：{error}")
}

impl Vault for Keyring {
    fn get(&self, user: &str) -> Result<Option<Vec<u8>>, String> {
        match entry(user).and_then(|e| e.get_secret()) {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(keyring_error(error)),
        }
    }

    // 用 set_secret 存原始位元組。Windows 單筆上限 2560 位元組，set_password 轉 UTF-16 會用掉兩倍
    fn set(&self, user: &str, secret: &[u8]) -> Result<(), String> {
        entry(user)
            .and_then(|e| e.set_secret(secret))
            .map_err(keyring_error)
    }

    fn delete(&self, user: &str) -> Result<(), String> {
        match entry(user).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(keyring_error(error)),
        }
    }
}

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

// 憑證管理員的呼叫會卡住執行緒，Linux 版還不能在非同步環境裡直接呼叫
pub(crate) async fn blocking<T: Send + 'static>(
    action: impl FnOnce(&dyn Vault) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        let _guard = lock();
        action(&Keyring)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 每個帳號一筆憑證
pub(crate) fn token_user(uuid: &str) -> String {
    format!("{LEGACY_USER}:{uuid}")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// 使用者剛登入
    Login,
    /// 用保存的權杖還原。期間帳號被移除的話不再寫回去
    Restore,
    /// 轉移舊版的單一帳號，不改掉已經選好的帳號
    Legacy,
}

/// 保存帳號和更新權杖，回傳有沒有保存。同一個 UUID 只留一筆。
pub(crate) fn remember(
    vault: &dyn Vault,
    data_dir: &Path,
    account: SavedAccount,
    token: Option<&[u8]>,
    source: Source,
) -> Result<bool, String> {
    let mut list = load(data_dir)?;
    let known = list.accounts.iter().position(|a| a.uuid == account.uuid);
    if known.is_none() && (source == Source::Restore || token.is_none()) {
        return Ok(false);
    }
    // 轉移途中舊版權杖被刪掉，表示使用者移除了帳號
    if source == Source::Legacy && vault.get(LEGACY_USER)?.is_none() {
        return Ok(false);
    }
    let user = token_user(&account.uuid);
    if let Some(token) = token {
        vault.set(&user, token)?;
    }
    if source != Source::Legacy || list.selected.is_none() {
        list.selected = Some(account.uuid.clone());
    }
    match known {
        Some(index) => list.accounts[index] = account,
        None => list.accounts.push(account),
    }
    if let Err(error) = save(data_dir, &list) {
        // 清單裡沒有的帳號無法移除，不留下它的權杖
        if known.is_none() {
            let _ = vault.delete(&user);
        }
        return Err(error);
    }
    Ok(true)
}

fn forget(vault: &dyn Vault, data_dir: &Path, uuid: &str) -> Result<(), String> {
    let mut list = load(data_dir)?;
    vault.delete(&token_user(uuid))?;
    list.accounts.retain(|a| a.uuid != uuid);
    if list.selected.as_deref() == Some(uuid) {
        list.selected = list.accounts.first().map(|a| a.uuid.clone());
    }
    save(data_dir, &list)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;

    use super::*;

    // 測試只用記憶體，不碰本機的憑證管理員
    #[derive(Default)]
    struct Memory(RefCell<HashMap<String, Vec<u8>>>);

    impl Vault for Memory {
        fn get(&self, user: &str) -> Result<Option<Vec<u8>>, String> {
            Ok(self.0.borrow().get(user).cloned())
        }

        fn set(&self, user: &str, secret: &[u8]) -> Result<(), String> {
            if secret.len() > 2560 {
                return Err("太長".to_owned());
            }
            self.0.borrow_mut().insert(user.to_owned(), secret.to_vec());
            Ok(())
        }

        fn delete(&self, user: &str) -> Result<(), String> {
            self.0.borrow_mut().remove(user);
            Ok(())
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("twiliun-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn account(uuid: &str, name: &str) -> SavedAccount {
        SavedAccount {
            uuid: uuid.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn add_select_and_remove() {
        let (vault, dir) = (Memory::default(), temp_dir("accounts"));
        let add = |uuid, name, token: &[u8]| {
            remember(
                &vault,
                &dir,
                account(uuid, name),
                Some(token),
                Source::Login,
            )
        };
        assert_eq!(load(&dir).unwrap(), Accounts::default());
        add("a", "Alice", b"secret-a").unwrap();
        add("b", "Bob", b"secret-b").unwrap();
        add("a", "Alice2", b"secret-a2").unwrap();

        let list = load(&dir).unwrap();
        assert_eq!(list.accounts, [account("a", "Alice2"), account("b", "Bob")]);
        assert_eq!(list.selected.as_deref(), Some("a"));
        assert_eq!(vault.get(&token_user("a")).unwrap().unwrap(), b"secret-a2");
        let file = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!file.contains("secret"));

        select(&dir, "b").unwrap();
        assert!(select(&dir, "missing").is_err());
        remove_by_user(&vault, &dir, "b").unwrap();
        assert_eq!(load(&dir).unwrap().selected.as_deref(), Some("a"));
        assert_eq!(vault.get(&token_user("b")).unwrap(), None);

        // 移除後才完成的還原不會把帳號加回來
        let restored = remember(
            &vault,
            &dir,
            account("b", "Bob"),
            Some(b"new"),
            Source::Restore,
        );
        assert_eq!(restored, Ok(false));
        assert_eq!(load(&dir).unwrap().accounts, [account("a", "Alice2")]);
        assert_eq!(vault.get(&token_user("b")).unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn removed_accounts_stay_removed_and_new_tokens_survive() {
        let (vault, dir) = (Memory::default(), temp_dir("removed"));
        let add = |source| remember(&vault, &dir, account("a", "a"), Some(b"new"), source);
        add(Source::Login).unwrap();
        vault.set(LEGACY_USER, b"old").unwrap();

        // 別處已經換了新權杖，用舊權杖得到的失效結果不能刪掉它
        assert_eq!(forget_stale(&vault, "a", Some(b"old")), Ok(false));
        assert_eq!(load(&dir).unwrap().accounts.len(), 1);
        assert_eq!(forget_stale(&vault, "a", Some(b"new")), Ok(true));
        assert_eq!(load(&dir).unwrap().accounts.len(), 1);
        assert!(vault.get(LEGACY_USER).unwrap().is_some());

        add(Source::Login).unwrap();
        remove_by_user(&vault, &dir, "a").unwrap();
        assert_eq!(vault.get(LEGACY_USER).unwrap(), None);
        assert_eq!(add(Source::Legacy), Ok(false));
        assert_eq!(load(&dir).unwrap(), Accounts::default());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_keeps_selection_and_failures_save_nothing() {
        let (vault, dir) = (Memory::default(), temp_dir("legacy"));
        let add = |uuid, token: &[u8], source| {
            remember(&vault, &dir, account(uuid, uuid), Some(token), source)
        };
        vault.set(LEGACY_USER, b"t").unwrap();
        assert_eq!(add("old", b"t", Source::Legacy), Ok(true));
        assert_eq!(load(&dir).unwrap().selected.as_deref(), Some("old"));
        add("new", b"t", Source::Login).unwrap();
        add("other", b"t", Source::Legacy).unwrap();
        assert_eq!(load(&dir).unwrap().selected.as_deref(), Some("new"));

        assert!(add("long", &[0; 2561], Source::Login).is_err());
        assert_eq!(load(&dir).unwrap().accounts.len(), 3);

        std::fs::write(dir.join(FILE), "壞掉").unwrap();
        assert!(add("x", b"t", Source::Login).is_err());
        assert_eq!(std::fs::read_to_string(dir.join(FILE)).unwrap(), "壞掉");
        assert_eq!(vault.get(&token_user("x")).unwrap(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
