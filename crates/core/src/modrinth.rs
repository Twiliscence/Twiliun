//! Modrinth 的線上瀏覽：搜尋、相容版本、必要相依、下載和圖示。
//! 文件：<https://docs.modrinth.com/api/>。Modrinth 沒有地圖分類。

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use reqwest::{Client, Response, StatusCode, Url, header::HeaderMap, redirect};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha512};
use tokio::io::AsyncWriteExt;

use crate::loader;

const API: &str = "https://api.modrinth.com/v2";
const API_HOST: &str = "api.modrinth.com";
const CDN_HOST: &str = "cdn.modrinth.com";
const USER_AGENT: &str = concat!("minecraft-launcher/", env!("CARGO_PKG_VERSION"));
const MAX_JSON: u64 = 32 << 20;
const MAX_ICON: u64 = 2 << 20;
const MAX_IMAGE: u64 = 8 << 20;
const MAX_FILE: u64 = 1 << 30;
const MAX_DEPENDENCIES: usize = 50;

/// 速率限制用完時，下一次可以送出請求的時間
static RESUME_AT: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectKind {
    Mod,
    ResourcePack,
    Shader,
    DataPack,
}

impl ProjectKind {
    pub const ALL: [Self; 4] = [Self::Mod, Self::ResourcePack, Self::Shader, Self::DataPack];

    fn facet(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::ResourcePack => "resourcepack",
            Self::Shader => "shader",
            Self::DataPack => "datapack",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Mod => ".jar",
            _ => ".zip",
        }
    }
}

/// 要安裝到哪裡。`loader` 只用在模組。
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub kind: ProjectKind,
    pub game_version: Option<String>,
    pub loader: Option<loader::Kind>,
}

impl Target {
    fn loader_name(&self) -> Option<&'static str> {
        match self.kind {
            ProjectKind::Mod => self.loader.map(|kind| match kind {
                loader::Kind::Fabric => "fabric",
                loader::Kind::NeoForge => "neoforge",
                loader::Kind::Forge => "forge",
            }),
            ProjectKind::ResourcePack => Some("minecraft"),
            ProjectKind::DataPack => Some("datapack"),
            // 光影分 Iris、OptiFine 等，版本清單全部列出，由玩家看 `Version::loaders` 挑
            ProjectKind::Shader => None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchPage {
    pub hits: Vec<Hit>,
    pub offset: u32,
    pub limit: u32,
    pub total_hits: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Hit {
    pub project_id: String,
    pub title: String,
    pub description: String,
    pub author: String,
    pub downloads: u64,
    pub icon_url: Option<String>,
    #[serde(default)]
    pub display_categories: Vec<String>,
    /// 圖庫圖片網址
    #[serde(default)]
    pub gallery: Vec<String>,
    /// 作者選的代表圖
    #[serde(default)]
    pub featured_gallery: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub version_number: String,
    /// `release`、`beta` 或 `alpha`
    pub version_type: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub files: Vec<VersionFile>,
    #[serde(default)]
    pub dependencies: Vec<VersionDependency>,
}

impl Version {
    /// 文件規定：沒有標記主要檔案時，第一個就是主要檔案
    pub fn primary_file(&self) -> Option<&VersionFile> {
        self.files
            .iter()
            .find(|f| f.primary)
            .or_else(|| self.files.first())
    }

    fn fits(&self, target: &Target) -> bool {
        let has = |list: &[String], want: &str| list.iter().any(|v| v == want);
        target
            .game_version
            .as_deref()
            .is_none_or(|v| has(&self.game_versions, v))
            && target.loader_name().is_none_or(|l| has(&self.loaders, l))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct VersionFile {
    pub url: String,
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    pub size: u64,
    pub hashes: Hashes,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Hashes {
    pub sha1: String,
    pub sha512: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VersionDependency {
    pub version_id: Option<String>,
    pub project_id: Option<String>,
    pub file_name: Option<String>,
    /// `required`、`optional`、`incompatible` 或 `embedded`
    pub dependency_type: String,
}

/// 一項必要相依
#[derive(Debug, Clone)]
pub struct Dependency {
    pub title: String,
    pub icon_url: Option<String>,
    /// `None` 表示沒有相容版本，或檔案不在 Modrinth 上，需要玩家自己處理
    pub version: Option<Version>,
}

#[derive(Deserialize)]
struct Project {
    id: String,
    title: String,
    icon_url: Option<String>,
}

/// 優先挑正式版。清單照 API 的順序，新的在前。
pub fn pick(versions: &[Version]) -> Option<&Version> {
    versions
        .iter()
        .find(|v| v.version_type == "release")
        .or_else(|| versions.first())
}

fn official(url: &Url) -> bool {
    url.scheme() == "https"
        && matches!(url.host_str(), Some(API_HOST | CDN_HOST))
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
}

fn checked_url(url: &str, host: &str) -> Result<Url, String> {
    Url::parse(url)
        .ok()
        .filter(|u| official(u) && u.host_str() == Some(host))
        .ok_or_else(|| format!("網址不是 Modrinth 官方網域：{url}"))
}

/// ID 會放進網址路徑
fn checked_id(id: &str) -> Result<&str, String> {
    let ok = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then_some(id).ok_or_else(|| format!("無效的 ID：{id}"))
}

/// 檔名來自上傳者，會直接寫進硬碟
fn valid_file_name(name: &str, kind: ProjectKind) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end();
    let reserved = ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|r| stem.eq_ignore_ascii_case(r))
        || (stem.len() == 4
            && ["COM", "LPT"]
                .iter()
                .any(|r| stem.get(..3).is_some_and(|s| s.eq_ignore_ascii_case(r)))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    !reserved
        && !name.starts_with('.')
        && name.to_ascii_lowercase().ends_with(kind.extension())
        && !name.contains(|c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c))
}

fn search_url(target: &Target, query: &str, offset: u32, limit: u32) -> Result<Url, String> {
    let mut facets = vec![vec![format!("project_type:{}", target.kind.facet())]];
    if let Some(version) = &target.game_version {
        facets.push(vec![format!("versions:{version}")]);
    }
    // 搜尋的載入器放在 categories。資源包和資料包用類型就能篩出來
    if target.kind == ProjectKind::Mod
        && let Some(name) = target.loader_name()
    {
        facets.push(vec![format!("categories:{name}")]);
    }
    let facets = serde_json::to_string(&facets).map_err(|e| e.to_string())?;
    Url::parse_with_params(
        &format!("{API}/search"),
        [
            ("query", query),
            ("facets", &facets),
            ("offset", &offset.to_string()),
            ("limit", &limit.clamp(1, 100).to_string()),
        ],
    )
    .map_err(|e| e.to_string())
}

fn versions_url(project_id: &str, target: &Target) -> Result<Url, String> {
    let id = checked_id(project_id)?;
    let mut params = vec![("include_changelog", "false".to_owned())];
    let list = |v: &str| serde_json::json!([v]).to_string();
    if let Some(version) = &target.game_version {
        params.push(("game_versions", list(version)));
    }
    if let Some(name) = target.loader_name() {
        params.push(("loaders", list(name)));
    }
    Url::parse_with_params(&format!("{API}/project/{id}/version"), params)
        .map_err(|e| e.to_string())
}

/// 依回應標頭算出要暫停多久
fn pause(status: StatusCode, headers: &HeaderMap) -> Option<Duration> {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.parse::<u64>().ok();
    let limited = status == StatusCode::TOO_MANY_REQUESTS;
    (limited || number("x-ratelimit-remaining") == Some(0)).then(|| {
        let seconds = number("x-ratelimit-reset").unwrap_or(60);
        Duration::from_secs(seconds.clamp(1, 60))
    })
}

async fn send(client: &Client, url: Url) -> Result<Response, String> {
    let api = url.host_str() == Some(API_HOST);
    let mut retried = false;
    loop {
        let resume = *RESUME_AT.lock().unwrap_or_else(|e| e.into_inner());
        if api && let Some(at) = resume {
            tokio::time::sleep_until(at.into()).await;
        }
        let response = client
            .get(url.clone())
            .send()
            .await
            .map_err(|e| format!("無法連到 Modrinth：{e}"))?;
        let status = response.status();
        if api && let Some(wait) = pause(status, response.headers()) {
            *RESUME_AT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + wait);
            if status == StatusCode::TOO_MANY_REQUESTS && !retried {
                retried = true;
                continue;
            }
        }
        return match status {
            s if s.is_success() => Ok(response),
            StatusCode::TOO_MANY_REQUESTS => Err("Modrinth 請求次數過多，請稍後再試".to_owned()),
            StatusCode::GONE => Err("Modrinth 已停用這個版本的 API，請更新啟動器".to_owned()),
            s => Err(format!("Modrinth 回應錯誤：{s}")),
        };
    }
}

async fn read_limited(mut response: Response, limit: u64) -> Result<Vec<u8>, String> {
    let too_big = || "Modrinth 的回應超過大小限制".to_owned();
    if response.content_length().is_some_and(|n| n > limit) {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if (bytes.len() + chunk.len()) as u64 > limit {
            return Err(too_big());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn file_matches(path: &Path, file: &VersionFile) -> bool {
    tokio::fs::read(path)
        .await
        .is_ok_and(|bytes| hex(&Sha512::digest(bytes)).eq_ignore_ascii_case(&file.hashes.sha512))
}

async fn save(mut response: Response, path: &Path, file: &VersionFile) -> Result<(), String> {
    let error = |e: std::io::Error| format!("無法寫入 {}：{e}", path.display());
    let mut output = tokio::fs::File::create(path).await.map_err(error)?;
    let mut hasher = Sha512::new();
    let mut received = 0;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        received += chunk.len() as u64;
        if received > file.size {
            return Err(format!("{} 比 Modrinth 標示的大", file.filename));
        }
        hasher.update(&chunk);
        output.write_all(&chunk).await.map_err(error)?;
    }
    output.flush().await.map_err(error)?;
    if !hex(&hasher.finalize()).eq_ignore_ascii_case(&file.hashes.sha512) {
        return Err(format!("{} 的 SHA-512 不符", file.filename));
    }
    Ok(())
}

/// 方法會取得 `self` 的所有權，回傳的 future 可以直接交給介面執行。複製的成本很低。
#[derive(Debug, Clone)]
pub struct Modrinth(Client);

impl Modrinth {
    pub fn new() -> Result<Self, String> {
        let policy = redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && official(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("拒絕重新導向到非官方網址")
            }
        });
        Client::builder()
            .https_only(true)
            .redirect(policy)
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map(Self)
            .map_err(|e| e.to_string())
    }

    async fn json<T: DeserializeOwned>(&self, url: Url) -> Result<T, String> {
        let bytes = read_limited(send(&self.0, url).await?, MAX_JSON).await?;
        serde_json::from_slice(&bytes).map_err(|e| format!("無法解析 Modrinth 的回應：{e}"))
    }

    /// `offset` 是略過的筆數，`limit` 最多 100。
    pub async fn search(
        self,
        target: Target,
        query: String,
        offset: u32,
        limit: u32,
    ) -> Result<SearchPage, String> {
        self.json(search_url(&target, &query, offset, limit)?).await
    }

    /// 專案裡相容的版本，新的在前。空清單表示沒有相容版本。
    pub async fn versions(
        self,
        project_id: String,
        target: Target,
    ) -> Result<Vec<Version>, String> {
        self.json(versions_url(&project_id, &target)?).await
    }

    /// 版本已經刪除時回傳 None。單筆查詢會回 404，清單查詢只是不列出
    async fn version(&self, id: &str) -> Result<Option<Version>, String> {
        let ids = serde_json::json!([checked_id(id)?]).to_string();
        let url = Url::parse_with_params(&format!("{API}/versions"), [("ids", ids)])
            .map_err(|e| e.to_string())?;
        let mut list: Vec<Version> = self.json(url).await?;
        Ok(list.pop())
    }

    /// 列出 `version` 需要的所有相依，包含相依的相依。`target` 和查版本時用同一個。
    pub async fn dependencies(
        self,
        version: Version,
        target: Target,
    ) -> Result<Vec<Dependency>, String> {
        let mut seen = HashSet::from([version.project_id.clone()]);
        let mut queue = VecDeque::from(version.dependencies);
        // (專案 ID, 檔名, 版本)
        let mut found: Vec<(Option<String>, Option<String>, Option<Version>)> = Vec::new();
        while let Some(dependency) = queue.pop_front() {
            if dependency.dependency_type != "required" {
                continue;
            }
            if dependency
                .project_id
                .as_ref()
                .is_some_and(|id| seen.contains(id))
            {
                continue;
            }
            if found.len() >= MAX_DEPENDENCIES {
                return Err("必要相依太多，停止查詢".to_owned());
            }
            let pinned = match &dependency.version_id {
                Some(id) => self.version(id).await?,
                None => None,
            };
            let project_id = dependency
                .project_id
                .or_else(|| pinned.as_ref().map(|v| v.project_id.clone()));
            if let Some(id) = &project_id
                && !seen.insert(id.clone())
            {
                continue;
            }
            // 作者指定的版本不相容時，改用最新的相容版本
            let chosen = match (pinned.filter(|v| v.fits(&target)), &project_id) {
                (Some(v), _) => Some(v),
                (None, Some(id)) => {
                    let list = self.clone().versions(id.clone(), target.clone()).await?;
                    pick(&list).cloned()
                }
                (None, None) => None,
            };
            if let Some(v) = &chosen {
                queue.extend(v.dependencies.iter().cloned());
            }
            // 只指定版本而版本已刪除時也要列出來，讓玩家知道少了東西
            let name = dependency.file_name.or(dependency.version_id);
            if project_id.is_some() || name.is_some() {
                found.push((project_id, name, chosen));
            }
        }

        let ids: Vec<&String> = found.iter().filter_map(|f| f.0.as_ref()).collect();
        let projects: Vec<Project> = if ids.is_empty() {
            Vec::new()
        } else {
            let ids = serde_json::to_string(&ids).map_err(|e| e.to_string())?;
            let url = Url::parse_with_params(&format!("{API}/projects"), [("ids", ids)])
                .map_err(|e| e.to_string())?;
            self.json(url).await?
        };
        Ok(found
            .into_iter()
            .map(|(id, file_name, version)| {
                let project = projects.iter().find(|p| Some(&p.id) == id.as_ref());
                Dependency {
                    title: project
                        .map(|p| p.title.clone())
                        .or(file_name)
                        .or(id)
                        .unwrap_or_default(),
                    icon_url: project.and_then(|p| p.icon_url.clone()),
                    version,
                }
            })
            .collect())
    }

    /// 下載到 `data_dir/downloads` 底下並比對 SHA-512，回傳檔案路徑，檔名和 Modrinth 上相同。
    /// 匯入完成後由呼叫端刪除。
    pub async fn download(
        self,
        file: VersionFile,
        kind: ProjectKind,
        data_dir: PathBuf,
    ) -> Result<PathBuf, String> {
        if !valid_file_name(&file.filename, kind) {
            return Err(format!("檔名無效：{}", file.filename));
        }
        let sha512 = &file.hashes.sha512;
        if sha512.len() != 128 || !sha512.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Modrinth 給的雜湊值格式錯誤".to_owned());
        }
        if file.size > MAX_FILE {
            return Err(format!("{} 超過 1 GiB", file.filename));
        }
        let url = checked_url(&file.url, CDN_HOST)?;
        let folder = data_dir.join("downloads").join(&sha512[..16]);
        let path = folder.join(&file.filename);
        if file_matches(&path, &file).await {
            return Ok(path);
        }
        tokio::fs::create_dir_all(&folder)
            .await
            .map_err(|e| format!("無法建立下載資料夾：{e}"))?;
        // 同一個檔案同時下載兩次時，暫存檔不能重複
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let partial = folder.join(format!(
            "{}-{}.part",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let result = async {
            save(send(&self.0, url).await?, &partial, &file).await?;
            tokio::fs::rename(&partial, &path)
                .await
                .map_err(|e| format!("無法寫入 {}：{e}", path.display()))
        }
        .await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&partial).await;
        }
        result.map(|()| path)
    }

    /// 圖示原始內容，最大 2 MiB。格式可能是 PNG、JPEG、WebP、GIF 或 SVG。
    pub async fn icon(self, url: String) -> Result<Vec<u8>, String> {
        let url = checked_url(&url, CDN_HOST)?;
        read_limited(send(&self.0, url).await?, MAX_ICON).await
    }

    /// 圖庫圖片的原始內容，只接受官方 CDN，最大 8 MiB。
    pub async fn image(self, url: String) -> Result<Vec<u8>, String> {
        let url = checked_url(&url, CDN_HOST)?;
        read_limited(send(&self.0, url).await?, MAX_IMAGE).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(kind: ProjectKind) -> Target {
        Target {
            kind,
            game_version: Some("1.21.1".to_owned()),
            loader: Some(loader::Kind::Fabric),
        }
    }

    fn param(url: &Url, name: &str) -> Option<String> {
        url.query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    }

    #[test]
    fn parses_responses() {
        let page: SearchPage = serde_json::from_str(
            r#"{"hits":[{"project_id":"AANobbMI","project_type":"mod","title":"Sodium",
            "description":"d","author":"a","downloads":5,"icon_url":null,"slug":"sodium"}],
            "offset":0,"limit":1,"total_hits":82098}"#,
        )
        .unwrap();
        assert_eq!(page.hits[0].title, "Sodium");

        let list: Vec<Version> = serde_json::from_str(
            r#"[{"id":"bAo1Qhte","project_id":"YL57xq9U","name":"n","version_number":"2",
            "version_type":"beta","game_versions":["1.21.1"],"loaders":["fabric"],
            "files":[{"url":"u","filename":"a.jar","primary":false,"size":1,"file_type":null,
            "hashes":{"sha1":"a","sha512":"b"}}],
            "dependencies":[{"version_id":null,"project_id":"AANobbMI","file_name":null,
            "dependency_type":"required"}]},
            {"id":"x","project_id":"YL57xq9U","name":"n","version_number":"1",
            "version_type":"release","game_versions":["1.21"],"loaders":["fabric"],"files":[]}]"#,
        )
        .unwrap();
        assert_eq!(pick(&list).unwrap().id, "x");
        assert_eq!(list[0].primary_file().unwrap().filename, "a.jar");
        assert!(list[0].fits(&target(ProjectKind::Mod)));
        assert!(!list[1].fits(&target(ProjectKind::Mod)));
    }

    #[test]
    fn builds_filters() {
        let url = search_url(&target(ProjectKind::Mod), "a&b", 20, 500).unwrap();
        assert_eq!(
            param(&url, "facets").unwrap(),
            r#"[["project_type:mod"],["versions:1.21.1"],["categories:fabric"]]"#
        );
        assert_eq!(param(&url, "query").unwrap(), "a&b");
        assert_eq!(param(&url, "limit").unwrap(), "100");
        let url = versions_url("abc", &target(ProjectKind::DataPack)).unwrap();
        assert_eq!(param(&url, "loaders").unwrap(), r#"["datapack"]"#);
        let url = versions_url("abc", &target(ProjectKind::Shader)).unwrap();
        assert_eq!(param(&url, "loaders"), None);
        assert!(versions_url("../user", &target(ProjectKind::Mod)).is_err());
    }

    #[test]
    fn rejects_unsafe_values() {
        assert!(checked_url("https://cdn.modrinth.com/a.jar", CDN_HOST).is_ok());
        for bad in [
            "http://cdn.modrinth.com/a",
            "https://cdn.modrinth.com.example.com/a",
            "https://example.com/a",
            "https://cdn.modrinth.com:8443/a",
            "https://u@cdn.modrinth.com/a",
        ] {
            assert!(checked_url(bad, CDN_HOST).is_err(), "{bad}");
        }
        assert!(valid_file_name("sodium+1.21.jar", ProjectKind::Mod));
        assert!(valid_file_name(
            "§b Pack [1.21].zip",
            ProjectKind::ResourcePack
        ));
        for bad in [
            "../a.jar", "a\\b.jar", "C:a.jar", ".a.jar", "a.exe", "a.zip", "CON.jar", "com1.jar",
            "a\n.jar",
        ] {
            assert!(!valid_file_name(bad, ProjectKind::Mod), "{bad}");
        }
    }

    #[test]
    fn waits_when_limited() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", "5".parse().unwrap());
        headers.insert("x-ratelimit-reset", "7".parse().unwrap());
        assert_eq!(pause(StatusCode::OK, &headers), None);
        let seven = Some(Duration::from_secs(7));
        assert_eq!(pause(StatusCode::TOO_MANY_REQUESTS, &headers), seven);
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert_eq!(pause(StatusCode::OK, &headers), seven);
    }

    // 需要網路，手動執行：cargo test -p twiliun-core survives_a_deleted -- --ignored
    #[tokio::test]
    #[ignore = "會連到 Modrinth"]
    async fn survives_a_deleted_dependency_version() {
        let version: Version = serde_json::from_str(
            r#"{"id":"x","project_id":"YL57xq9U","name":"n","version_number":"1",
            "version_type":"release","game_versions":[],"loaders":[],"files":[],
            "dependencies":[{"version_id":"00000000","project_id":"AANobbMI","file_name":null,
            "dependency_type":"required"}]}"#,
        )
        .unwrap();
        let api = Modrinth::new().unwrap();
        let needed = api
            .dependencies(version, target(ProjectKind::Mod))
            .await
            .unwrap();
        assert!(needed[0].version.is_some());
    }

    // 需要網路，手動執行：cargo test -p twiliun-core browses_modrinth -- --ignored
    #[tokio::test]
    #[ignore = "會連到 Modrinth"]
    async fn browses_modrinth() {
        let api = Modrinth::new().unwrap();
        for kind in ProjectKind::ALL {
            let page = api
                .clone()
                .search(target(kind), String::new(), 0, 2)
                .await
                .unwrap();
            assert_eq!(page.hits.len(), 2, "{kind:?}");
        }
        // Iris 必須搭配 Sodium
        let list = api
            .clone()
            .versions("YL57xq9U".to_owned(), target(ProjectKind::Mod))
            .await
            .unwrap();
        let version = pick(&list).unwrap().clone();
        let needed = api
            .clone()
            .dependencies(version.clone(), target(ProjectKind::Mod))
            .await
            .unwrap();
        assert!(
            needed
                .iter()
                .any(|d| d.title == "Sodium" && d.version.is_some())
        );
        let icon = needed[0].icon_url.clone().unwrap();
        assert!(!api.clone().icon(icon).await.unwrap().is_empty());

        let dir = std::env::temp_dir().join(format!("twiliun-modrinth-{}", std::process::id()));
        let file = version.primary_file().unwrap().clone();
        let path = api
            .download(file.clone(), ProjectKind::Mod, dir.clone())
            .await
            .unwrap();
        let size = std::fs::metadata(&path).unwrap().len();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(size, file.size);
    }
}
