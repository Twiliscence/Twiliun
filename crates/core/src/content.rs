//! 玩家在單一遊戲資料夾裡的內容：模組、資源包、光影、世界、資料包。
//! 變更在下次啟動遊戲時生效。遊戲執行中不可呼叫會修改檔案的函式，遊戲結束時會覆寫設定。
//! 任何操作都不覆寫玩家的檔案，移除一律進資源回收筒。

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::install::safe_join;
use crate::instances;
use crate::pack::{self, Mod};

const MODS: &str = "mods";
const MODS_DISABLED: &str = "mods-disabled";
const RESOURCE_PACKS: &str = "resourcepacks";
const SHADER_PACKS: &str = "shaderpacks";
const SAVES: &str = "saves";
const SAVES_DISABLED: &str = "saves-disabled";
const DATAPACKS: &str = "datapacks";
const DATAPACKS_DISABLED: &str = "datapacks-disabled";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub file: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModSource {
    /// 伺服器必要模組，不能停用
    Required,
    /// 伺服器提供的選用模組
    Optional,
    /// 玩家自己匯入或放入的模組
    Player,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModEntry {
    pub file: String,
    pub enabled: bool,
    pub source: ModSource,
    pub name: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// 資料夾名稱
    pub name: String,
    pub enabled: bool,
}

fn error(action: &str, e: impl std::fmt::Display) -> String {
    format!("{action}失敗：{e}")
}

/// 名稱只能是一層檔名。Windows 會忽略結尾的句點和空白，所以一併拒絕
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(['/', '\\', ':'])
        && !name.contains(char::is_control)
}

fn check_name(name: &str) -> Result<&str, String> {
    valid_name(name)
        .then_some(name)
        .ok_or_else(|| format!("名稱無效：{name}"))
}

fn has_extension(name: &str, extension: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

pub(crate) fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// 資料夾裡符合條件的名稱，依名稱排序。資料夾不存在時是空的。
fn names(folder: &Path, keep: impl Fn(&Path, &str) -> bool) -> Result<Vec<String>, String> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(error("讀取資料夾", e)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| error("讀取資料夾", e))?;
        if let Some(name) = entry.file_name().to_str()
            && valid_name(name)
            && keep(&entry.path(), name)
        {
            names.push(name.to_owned());
        }
    }
    names.sort_by_key(|n| n.to_lowercase());
    Ok(names)
}

fn files(folder: &Path, extension: &str) -> Result<Vec<String>, String> {
    names(folder, |path, name| {
        path.is_file() && has_extension(name, extension)
    })
}

/// 改名會直接取代同名檔案，所以先確認目的地是空的
fn move_new(from: &Path, to: &Path) -> Result<(), String> {
    if exists(to) {
        return Err(format!("已經有同名的檔案：{}", to.display()));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|e| error("建立資料夾", e))?;
    }
    fs::rename(from, to).map_err(|e| error("移動檔案", e))
}

fn trash_path(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| error("移到資源回收筒", e))
}

/// 來源檔名，並確認副檔名正確而且是讀得開的壓縮檔
fn checked_archive<'a>(source: &'a Path, extension: &str) -> Result<&'a str, String> {
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "檔名無效".to_owned())?;
    check_name(name)?;
    if !has_extension(name, extension) {
        return Err(format!("只能匯入 .{extension} 檔案"));
    }
    let file = fs::File::open(source).map_err(|e| error("讀取檔案", e))?;
    zip::ZipArchive::new(file).map_err(|e| format!("{name} 不是有效的壓縮檔：{e}"))?;
    Ok(name)
}

/// 複製到資料夾，先寫暫存檔，中斷時不會留下寫到一半的內容
fn copy_new(source: &Path, folder: &Path, name: &str) -> Result<(), String> {
    let target = folder.join(name);
    if exists(&target) {
        return Err(format!("已經有同名的檔案：{name}"));
    }
    fs::create_dir_all(folder).map_err(|e| error("建立資料夾", e))?;
    let partial = folder.join(format!("{name}.part"));
    let copied = fs::copy(source, &partial).and_then(|_| fs::rename(&partial, &target));
    copied.map_err(|e| {
        let _ = fs::remove_file(&partial);
        error("匯入", e)
    })
}

/// 下一個沒被任何資料夾用掉的「名稱 (n)」
pub(crate) fn free_name(folders: &[&Path], stem: &str, extension: &str) -> String {
    (2..)
        .map(|n| format!("{stem} ({n}){extension}"))
        .find(|name| folders.iter().all(|f| !exists(&f.join(name))))
        .expect("編號不會用完")
}

// ---- 模組 ----

struct Mods {
    pack: Vec<Mod>,
    choices: pack::Choices,
    managed: Vec<String>,
}

impl Mods {
    fn load(data_dir: &Path, game_dir: &Path) -> Result<Self, String> {
        Ok(Self {
            pack: pack::cached(data_dir, game_dir)?.map_or_else(Vec::new, |p| p.mods),
            choices: pack::choices(game_dir),
            managed: pack::managed(game_dir),
        })
    }

    fn pack_mod(&self, file: &str) -> Option<&Mod> {
        self.pack.iter().find(|m| m.file.eq_ignore_ascii_case(file))
    }

    /// mods 資料夾裡的這個檔名由啟動器管理
    fn owns(&self, file: &str) -> bool {
        self.managed.iter().any(|m| m.eq_ignore_ascii_case(file))
            || self
                .pack_mod(file)
                .is_some_and(|m| m.enabled(&self.choices))
    }
}

/// 伺服器模組 (依設定檔順序) 加上玩家的模組。
/// 設定檔取自上次 [`pack::fetch`] 或 [`pack::sync`] 的結果。
pub fn list_mods(data_dir: &Path, game_dir: &Path) -> Result<Vec<ModEntry>, String> {
    let mods = Mods::load(data_dir, game_dir)?;
    let mut list: Vec<ModEntry> = mods
        .pack
        .iter()
        .map(|m| ModEntry {
            file: m.file.clone(),
            enabled: m.enabled(&mods.choices),
            source: if m.optional {
                ModSource::Optional
            } else {
                ModSource::Required
            },
            name: m.name.clone(),
            description: m.description.clone(),
        })
        .collect();
    let entry = |file, enabled, source| ModEntry {
        file,
        enabled,
        source,
        name: None,
        description: None,
    };
    for file in files(&game_dir.join(MODS), "jar")? {
        if !mods.owns(&file) {
            list.push(entry(file, true, ModSource::Player));
        } else if mods.pack.is_empty() {
            // 沒有設定檔時分不出必要或選用，一律不給停用
            list.push(entry(file, true, ModSource::Required));
        }
    }
    for file in files(&game_dir.join(MODS_DISABLED), "jar")? {
        list.push(entry(file, false, ModSource::Player));
    }
    Ok(list)
}

/// 把任意位置的 .jar 複製進 mods，回傳檔名。
pub fn import_mod(data_dir: &Path, game_dir: &Path, source: &Path) -> Result<String, String> {
    let name = checked_archive(source, "jar")?;
    let mods = Mods::load(data_dir, game_dir)?;
    if mods.pack_mod(name).is_some() || mods.owns(name) {
        return Err(format!("{name} 和伺服器模組同名"));
    }
    if exists(&game_dir.join(MODS_DISABLED).join(name)) {
        return Err(format!("停用的模組裡已經有 {name}"));
    }
    copy_new(source, &game_dir.join(MODS), name)?;
    Ok(name.to_owned())
}

/// 選用模組記下玩家的選擇，下次同步時套用。玩家的模組立即在兩個資料夾間移動。
pub fn set_mod_enabled(
    data_dir: &Path,
    game_dir: &Path,
    file: &str,
    enabled: bool,
) -> Result<(), String> {
    check_name(file)?;
    let mut mods = Mods::load(data_dir, game_dir)?;
    if let Some(m) = mods.pack_mod(file) {
        if !m.optional {
            return if enabled {
                Ok(())
            } else {
                Err(format!("{file} 是必要模組，不能停用"))
            };
        }
        let key = m.key();
        mods.choices.insert(key, enabled);
        return pack::save_choices(game_dir, &mods.choices);
    }
    if mods.owns(file) {
        return Err(format!("{file} 由啟動器管理"));
    }
    let (from, to) = if enabled {
        (MODS_DISABLED, MODS)
    } else {
        (MODS, MODS_DISABLED)
    };
    move_new(
        &game_dir.join(from).join(file),
        &game_dir.join(to).join(file),
    )
}

/// 只能移除玩家自己的模組。`enabled` 是要移除的項目在哪個資料夾，兩邊可能有同名檔案。
pub fn trash_mod(
    data_dir: &Path,
    game_dir: &Path,
    file: &str,
    enabled: bool,
) -> Result<(), String> {
    check_name(file)?;
    if !has_extension(file, "jar") {
        return Err(format!("不是模組：{file}"));
    }
    if !enabled {
        return trash_path(&game_dir.join(MODS_DISABLED).join(file));
    }
    if Mods::load(data_dir, game_dir)?.owns(file) {
        return Err(format!("{file} 是伺服器模組，不能移除"));
    }
    trash_path(&game_dir.join(MODS).join(file))
}

// ---- 資源包 ----

const OPTIONS: &str = "options.txt";
const ENABLED_KEY: &str = "resourcePacks:";
const INCOMPATIBLE_KEY: &str = "incompatibleResourcePacks:";

fn read_optional(path: &Path) -> Result<Vec<u8>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(error("讀取設定", e)),
    }
}

/// 先寫暫存檔再改名，中斷時原本的檔案不受影響
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    // 同一個檔案可能同時有兩邊在寫，暫存檔名不能重複
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut partial = path.as_os_str().to_owned();
    partial.push(format!(
        ".{}-{}.part",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let write = || {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&partial, bytes)?;
        fs::rename(&partial, path)
    };
    write().map_err(|e: io::Error| {
        let _ = fs::remove_file(&partial);
        error("儲存設定", e)
    })
}

/// 讀不懂時回傳錯誤，避免用空清單蓋掉玩家的設定
fn option_list(options: &str, key: &str) -> Result<Option<Vec<String>>, String> {
    options
        .lines()
        .find_map(|line| line.strip_prefix(key))
        .map(|json| serde_json::from_str(json).map_err(|e| error("解讀 options.txt ", e)))
        .transpose()
}

/// 換掉指定的那一行，其他內容和換行方式原樣保留
fn set_line(text: &str, matches: impl Fn(&str) -> bool, line: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut found = false;
    let mut result = String::new();
    for old in text.split_inclusive('\n') {
        let body = old.trim_end_matches(['\r', '\n']);
        if matches(body) {
            found = true;
            result.push_str(line);
            result.push_str(&old[body.len()..]);
        } else {
            result.push_str(old);
        }
    }
    if !found {
        if !result.is_empty() && !result.ends_with('\n') {
            result.push_str(newline);
        }
        result.push_str(line);
        result.push_str(newline);
    }
    result
}

fn read_options(game_dir: &Path) -> Result<String, String> {
    String::from_utf8(read_optional(&game_dir.join(OPTIONS))?)
        .map_err(|e| error("解讀 options.txt ", e))
}

fn resource_pack_files(game_dir: &Path) -> Result<Vec<String>, String> {
    names(&game_dir.join(RESOURCE_PACKS), |path, name| {
        (path.is_file() && has_extension(name, "zip")) || path.join("pack.mcmeta").is_file()
    })
}

/// `1.12.2` 回傳 12，其他版本編號方式回傳 None
fn minor_version(version: &str) -> Option<u32> {
    let rest = version.strip_prefix("1.")?;
    rest.split(['.', '-']).next()?.parse().ok()
}

/// 1.12.2 以前的 options.txt 直接寫檔名，沒有 `file/` 前綴
fn legacy_options(game_dir: &Path, options: &str, list: &[String]) -> bool {
    // 1519 是 1.13 的資料版本
    if let Some(data) = options
        .lines()
        .find_map(|line| line.strip_prefix("version:")?.trim().parse::<u32>().ok())
    {
        return data < 1519;
    }
    if list.is_empty() {
        return minor_version(&instances::version(game_dir)).is_some_and(|v| v < 13);
    }
    !list
        .iter()
        .any(|id| id == "vanilla" || id.starts_with("file/"))
}

/// 壓縮檔裡的 JSON。限制大小，避免解壓縮後過大
fn zipped_json(archive: &Path, name: &str) -> Option<Value> {
    let mut zip = zip::ZipArchive::new(fs::File::open(archive).ok()?).ok()?;
    let file = zip.by_name(name).ok()?;
    json(file)
}

fn json(reader: impl Read) -> Option<Value> {
    let mut text = String::new();
    reader.take(1 << 20).read_to_string(&mut text).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// 目前遊戲版本的資源包格式。client jar 還沒下載時回傳 None
fn game_format(game_dir: &Path) -> Option<u64> {
    let version = instances::version(game_dir);
    match minor_version(&version) {
        // 這些版本的 jar 裡沒有 version.json
        Some(11 | 12) => return Some(3),
        Some(13) => return Some(4),
        _ => {}
    }
    // game_dir 是 <資料目錄>/instances/<id>
    let versions = game_dir.parent()?.parent()?.join("versions");
    let jar = safe_join(&versions, &format!("{version}/{version}.jar")).ok()?;
    let pack = zipped_json(&jar, "version.json")?
        .get_mut("pack_version")?
        .take();
    pack.as_u64()
        .or_else(|| pack.get("resource")?.as_u64())
        .or_else(|| pack.get("resource_major")?.as_u64())
}

/// 照遊戲的判斷方式看資源包支不支援這個格式。讀不到 pack.mcmeta 時回傳 None
fn pack_supports(path: &Path, game: u64) -> Option<bool> {
    let meta = if path.is_dir() {
        json(fs::File::open(path.join("pack.mcmeta")).ok()?)?
    } else {
        zipped_json(path, "pack.mcmeta")?
    };
    let pack = meta.get("pack")?;
    // 1.21.9 起用 min_format、max_format，值是整數或 [主版號, 次版號]
    let major = |v: &Value| v.as_u64().or_else(|| v.get(0)?.as_u64());
    if game >= 65
        && let Some(min) = pack.get("min_format").and_then(major)
        && let Some(max) = pack.get("max_format").and_then(major)
    {
        return Some((min..=max).contains(&game));
    }
    let format = pack.get("pack_format")?.as_u64()?;
    // supported_formats 從 1.20.2 (格式 18) 開始有作用，沒有包含 pack_format 時遊戲會忽略它
    let range = pack.get("supported_formats").and_then(|v| {
        if let Some(only) = v.as_u64() {
            return Some(only..=only);
        }
        let min = v.get("min_inclusive").or_else(|| v.get(0))?.as_u64()?;
        let max = v.get("max_inclusive").or_else(|| v.get(1))?.as_u64()?;
        Some(min..=max)
    });
    Some(match range {
        Some(range) if game >= 18 && range.contains(&format) => range.contains(&game),
        _ => format == game,
    })
}

/// 啟用中的排在前面，第一個優先度最高 (和遊戲畫面由上到下相同)，之後是停用的。
pub fn list_resource_packs(game_dir: &Path) -> Result<Vec<Entry>, String> {
    let mut disabled = resource_pack_files(game_dir)?;
    let mut list = Vec::new();
    let options = read_options(game_dir)?;
    let ids = option_list(&options, ENABLED_KEY)?.unwrap_or_default();
    let legacy = legacy_options(game_dir, &options, &ids);
    // options.txt 裡越後面的優先度越高
    for id in ids.iter().rev() {
        let name = if legacy {
            Some(id.as_str())
        } else {
            id.strip_prefix("file/")
        };
        if let Some(name) = name
            && let Some(position) = disabled.iter().position(|f| f == name)
        {
            list.push(Entry {
                file: disabled.remove(position),
                enabled: true,
            });
        }
    }
    list.extend(disabled.into_iter().map(|file| Entry {
        file,
        enabled: false,
    }));
    Ok(list)
}

pub fn import_resource_pack(game_dir: &Path, source: &Path) -> Result<String, String> {
    let name = checked_archive(source, "zip")?;
    copy_new(source, &game_dir.join(RESOURCE_PACKS), name)?;
    Ok(name.to_owned())
}

/// `enabled` 是啟用的資源包，第一個優先度最高；不在裡面的停用。
/// 內建和模組提供的資源包保留原位。
pub fn set_resource_packs(game_dir: &Path, enabled: &[String]) -> Result<(), String> {
    let available = resource_pack_files(game_dir)?;
    if let Some(bad) = enabled.iter().find(|f| !available.contains(f)) {
        return Err(format!("找不到資源包：{bad}"));
    }
    let options = read_options(game_dir)?;
    let current = option_list(&options, ENABLED_KEY)?;
    let legacy = legacy_options(game_dir, &options, current.as_deref().unwrap_or_default());
    let prefix = if legacy { "" } else { "file/" };
    // 舊格式的清單只有玩家的資源包
    let is_file = |id: &String| id.starts_with(prefix);
    let mut list = current.unwrap_or_else(|| {
        if legacy {
            Vec::new()
        } else {
            vec!["vanilla".to_owned()]
        }
    });
    let position = list.iter().position(is_file).unwrap_or(list.len());
    list.retain(|id| !is_file(id));
    let ids: Vec<String> = enabled
        .iter()
        .rev()
        .map(|f| format!("{prefix}{f}"))
        .collect();
    list.splice(position..position, ids.iter().cloned());

    // 只有格式不符的資源包能列在這裡：不列會被遊戲移除，格式相符卻列著則不會套用。
    // 判斷不出來時維持原狀
    let mut incompatible = option_list(&options, INCOMPATIBLE_KEY)?.unwrap_or_default();
    incompatible.retain(|id| !is_file(id) || ids.contains(id));
    let format = game_format(game_dir);
    for (id, file) in ids.iter().zip(enabled.iter().rev()) {
        let path = game_dir.join(RESOURCE_PACKS).join(file);
        match format.and_then(|game| pack_supports(&path, game)) {
            Some(true) => incompatible.retain(|other| other != id),
            Some(false) if !incompatible.contains(id) => incompatible.push(id.clone()),
            _ => {}
        }
    }

    let mut result = options;
    for (key, value) in [(ENABLED_KEY, list), (INCOMPATIBLE_KEY, incompatible)] {
        let json = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        result = set_line(
            &result,
            |line| line.starts_with(key),
            &format!("{key}{json}"),
        );
    }
    replace_file(&game_dir.join(OPTIONS), result.as_bytes())
}

// ---- 光影 ----

fn iris_path(game_dir: &Path) -> PathBuf {
    game_dir.join("config").join("iris.properties")
}

/// Java properties 用 ISO-8859-1，一個位元組對一個字元，寫回時內容不變
fn read_iris(game_dir: &Path) -> Result<String, String> {
    Ok(read_optional(&iris_path(game_dir))?
        .into_iter()
        .map(char::from)
        .collect())
}

fn property<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim_start().strip_prefix(key)?.trim_start();
    rest.strip_prefix(['=', ':']).map(str::trim_start)
}

fn escape(value: &str) -> String {
    let mut result = String::new();
    for (index, c) in value.chars().enumerate() {
        if "\\:=#!".contains(c) || (c == ' ' && index == 0) {
            result.push('\\');
            result.push(c);
        } else if c.is_ascii() && !c.is_ascii_control() {
            result.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                result.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    result
}

fn unescape(value: &str) -> String {
    let mut units = Vec::new();
    let mut chars = value.chars();
    while let Some(mut c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    units.extend(u16::from_str_radix(&hex, 16).ok());
                    continue;
                }
                Some(next) => c = next,
                None => break,
            }
        }
        units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
    String::from_utf16_lossy(&units)
}

/// 最多一個啟用中。
pub fn list_shaders(game_dir: &Path) -> Result<Vec<Entry>, String> {
    let iris = read_iris(game_dir)?;
    let value = |key| iris.lines().filter_map(|l| property(l, key)).next_back();
    // Iris 沒寫 enableShaders 時視為啟用
    let active = value("shaderPack")
        .filter(|_| value("enableShaders").is_none_or(|v| v.trim() != "false"))
        .map(unescape);
    let list = names(&game_dir.join(SHADER_PACKS), |path, name| {
        (path.is_file() && has_extension(name, "zip")) || path.join("shaders").is_dir()
    })?;
    Ok(list
        .into_iter()
        .map(|file| Entry {
            enabled: active.as_ref() == Some(&file),
            file,
        })
        .collect())
}

pub fn import_shader(game_dir: &Path, source: &Path) -> Result<String, String> {
    let name = checked_archive(source, "zip")?;
    copy_new(source, &game_dir.join(SHADER_PACKS), name)?;
    Ok(name.to_owned())
}

/// `Some` 啟用指定的光影，`None` 關閉光影。需要安裝 Iris 模組才有作用。
pub fn set_shader(game_dir: &Path, file: Option<&str>) -> Result<(), String> {
    let mut text = read_iris(game_dir)?;
    let mut set = |key: &str, value: &str| {
        text = set_line(
            &text,
            |line| property(line, key).is_some(),
            &format!("{key}={value}"),
        );
    };
    if let Some(file) = file {
        check_name(file)?;
        if !exists(&game_dir.join(SHADER_PACKS).join(file)) {
            return Err(format!("找不到光影：{file}"));
        }
        set("shaderPack", &escape(file));
    }
    set(
        "enableShaders",
        if file.is_some() { "true" } else { "false" },
    );
    let bytes: Vec<u8> = text.chars().map(|c| c as u8).collect();
    replace_file(&iris_path(game_dir), &bytes)
}

// ---- 世界 ----

fn saves(game_dir: &Path, enabled: bool) -> PathBuf {
    game_dir.join(if enabled { SAVES } else { SAVES_DISABLED })
}

fn world_dir(game_dir: &Path, world: &World) -> Result<PathBuf, String> {
    let dir = saves(game_dir, world.enabled).join(check_name(&world.name)?);
    dir.is_dir()
        .then_some(dir)
        .ok_or_else(|| format!("找不到世界：{}", world.name))
}

/// 兩個資料夾都沒用過的名稱
fn free_world_name(game_dir: &Path, name: &str) -> String {
    let folders = [saves(game_dir, true), saves(game_dir, false)];
    if folders.iter().all(|f| !exists(&f.join(name))) {
        name.to_owned()
    } else {
        free_name(&[&folders[0], &folders[1]], name, "")
    }
}

pub fn list_worlds(game_dir: &Path) -> Result<Vec<World>, String> {
    let mut worlds = Vec::new();
    for enabled in [true, false] {
        let found = names(&saves(game_dir, enabled), |path, _| {
            path.join("level.dat").is_file()
        })?;
        worlds.extend(found.into_iter().map(|name| World { name, enabled }));
    }
    Ok(worlds)
}

/// 不跟隨連結，避免把資料夾外的檔案複製進來
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            fs::create_dir(&target)?;
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        } else {
            return Err(io::Error::other(format!(
                "不支援連結：{}",
                entry.path().display()
            )));
        }
    }
    Ok(())
}

/// 複製含有 level.dat 的資料夾，同名時加上編號，回傳實際的世界。
/// 大型世界要花一些時間，介面端要在背景執行緒呼叫。
pub fn import_world(game_dir: &Path, source: &Path) -> Result<World, String> {
    let source = source.canonicalize().map_err(|e| error("讀取資料夾", e))?;
    if !source.join("level.dat").is_file() {
        return Err("這不是世界資料夾，裡面沒有 level.dat".to_owned());
    }
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "資料夾名稱無效".to_owned())?;
    check_name(name)?;
    fs::create_dir_all(saves(game_dir, true)).map_err(|e| error("建立資料夾", e))?;
    let game = game_dir
        .canonicalize()
        .map_err(|e| error("讀取資料夾", e))?;
    if game.starts_with(&source) {
        return Err("不能匯入包含遊戲資料夾的資料夾".to_owned());
    }
    // 複製完才移進 saves，中斷時遊戲不會看到不完整的世界
    let partial = game_dir.join("import.part");
    // 建立成功的這一方才能寫入和清除，另一個匯入正在用的資料夾不能動
    fs::create_dir(&partial).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => format!(
            "另一個匯入正在進行，或上次匯入沒有完成。沒有匯入中的世界時請刪除 {}",
            partial.display()
        ),
        _ => error("建立資料夾", e),
    })?;
    let name = free_world_name(game_dir, name);
    let copied = copy_tree(&source, &partial)
        .map_err(|e| error("匯入世界", e))
        .and_then(|()| move_new(&partial, &saves(game_dir, true).join(&name)));
    if copied.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    copied.map(|()| World {
        name,
        enabled: true,
    })
}

/// 停用是移出 saves。目的地有同名世界時加上編號，回傳移動後的世界。
pub fn set_world_enabled(game_dir: &Path, world: &World, enabled: bool) -> Result<World, String> {
    let from = world_dir(game_dir, world)?;
    if world.enabled == enabled {
        return Ok(world.clone());
    }
    let target = saves(game_dir, enabled);
    let name = if exists(&target.join(&world.name)) {
        free_world_name(game_dir, &world.name)
    } else {
        world.name.clone()
    };
    move_new(&from, &target.join(&name))?;
    Ok(World { name, enabled })
}

pub fn trash_world(game_dir: &Path, world: &World) -> Result<(), String> {
    trash_path(&world_dir(game_dir, world)?)
}

// ---- 資料包 ----

fn datapack_folder(enabled: bool) -> &'static str {
    if enabled {
        DATAPACKS
    } else {
        DATAPACKS_DISABLED
    }
}

pub fn list_datapacks(game_dir: &Path, world: &World) -> Result<Vec<Entry>, String> {
    let world = world_dir(game_dir, world)?;
    let mut list = Vec::new();
    for enabled in [true, false] {
        let found = files(&world.join(datapack_folder(enabled)), "zip")?;
        list.extend(found.into_iter().map(|file| Entry { file, enabled }));
    }
    Ok(list)
}

pub fn import_datapack(game_dir: &Path, world: &World, source: &Path) -> Result<String, String> {
    let name = checked_archive(source, "zip")?;
    let world = world_dir(game_dir, world)?;
    if exists(&world.join(DATAPACKS_DISABLED).join(name)) {
        return Err(format!("停用的資料包裡已經有 {name}"));
    }
    copy_new(source, &world.join(DATAPACKS), name)?;
    Ok(name.to_owned())
}

pub fn set_datapack_enabled(
    game_dir: &Path,
    world: &World,
    file: &str,
    enabled: bool,
) -> Result<(), String> {
    check_name(file)?;
    let world = world_dir(game_dir, world)?;
    move_new(
        &world.join(datapack_folder(!enabled)).join(file),
        &world.join(datapack_folder(enabled)).join(file),
    )
}

pub fn trash_datapack(
    game_dir: &Path,
    world: &World,
    file: &str,
    enabled: bool,
) -> Result<(), String> {
    check_name(file)?;
    if !has_extension(file, "zip") {
        return Err(format!("不是資料包：{file}"));
    }
    trash_path(
        &world_dir(game_dir, world)?
            .join(datapack_folder(enabled))
            .join(file),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("twiliun-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 空的 zip 只有結尾記錄
    fn archive(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = b"PK\x05\x06".to_vec();
        bytes.resize(22, 0);
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn unsafe_names_are_rejected() {
        for bad in [
            "", ".", "..", "../x", "a/b", "a\\b", "C:x", "x.", "x ", ".x",
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        let game = temp("names");
        let world = World {
            name: "..".into(),
            enabled: true,
        };
        assert!(trash_world(&game, &world).is_err());
        assert!(trash_mod(&game, &game, "../a.jar", true).is_err());
        assert!(set_mod_enabled(&game, &game, "../a.jar", false).is_err());
        assert!(set_shader(&game, Some("../a.zip")).is_err());
        fs::remove_dir_all(game).unwrap();
    }

    #[test]
    fn mods() {
        let game = temp("mods");
        let source = game.join("source/mine.jar");
        archive(&source);
        fs::write(
            game.join("pack.json"),
            r#"{"name":"n","minecraft":"1","mods":[
                {"file":"core.jar","url":"u","sha1":"s"},
                {"file":"map.jar","url":"u","sha1":"s","optional":true,"name":"地圖"}]}"#,
        )
        .unwrap();

        assert_eq!(import_mod(&game, &game, &source).unwrap(), "mine.jar");
        assert!(import_mod(&game, &game, &source).is_err());
        fs::write(game.join("source/broken.jar"), b"x").unwrap();
        assert!(import_mod(&game, &game, &game.join("source/broken.jar")).is_err());
        assert!(set_mod_enabled(&game, &game, "core.jar", false).is_err());

        set_mod_enabled(&game, &game, "map.jar", true).unwrap();
        set_mod_enabled(&game, &game, "mine.jar", false).unwrap();
        assert!(import_mod(&game, &game, &source).is_err());
        let list = list_mods(&game, &game).unwrap();
        let state: Vec<_> = list.iter().map(|m| (m.file.as_str(), m.enabled)).collect();
        assert_eq!(
            state,
            [("core.jar", true), ("map.jar", true), ("mine.jar", false)]
        );
        set_mod_enabled(&game, &game, "mine.jar", true).unwrap();
        assert!(game.join("mods/mine.jar").is_file());
        fs::remove_dir_all(game).unwrap();
    }

    fn zipped(path: &Path, name: &str, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    /// 建立版本是 `version`、資源包格式是 `format` 的遊戲資料夾
    fn instance(root: &Path, version: &str, format: u64) -> PathBuf {
        let game = root.join("instances/a");
        fs::create_dir_all(&game).unwrap();
        fs::write(
            game.join("instance.json"),
            format!(r#"{{"name":"a","version":"{version}","memory_gb":4}}"#),
        )
        .unwrap();
        zipped(
            &root.join(format!("versions/{version}/{version}.jar")),
            "version.json",
            &format!(r#"{{"pack_version":{{"resource":{format},"data":1}}}}"#),
        );
        game
    }

    fn resource_pack(game: &Path, name: &str, meta: &str) {
        let path = game.join(RESOURCE_PACKS).join(name);
        zipped(&path, "pack.mcmeta", &format!(r#"{{"pack":{{{meta}}}}}"#));
    }

    #[test]
    fn only_incompatible_packs_are_listed_as_incompatible() {
        let root = temp("compatible");
        let game = instance(&root, "1.21.4", 46);
        resource_pack(&game, "same.zip", r#""pack_format":46"#);
        resource_pack(
            &game,
            "range.zip",
            r#""pack_format":34,"supported_formats":[34,46]"#,
        );
        resource_pack(&game, "old.zip", r#""pack_format":34"#);
        fs::write(
            game.join(OPTIONS),
            "incompatibleResourcePacks:[\"file/same.zip\"]\n",
        )
        .unwrap();

        set_resource_packs(
            &game,
            &["same.zip".into(), "range.zip".into(), "old.zip".into()],
        )
        .unwrap();
        let options = read_options(&game).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(
            option_list(&options, INCOMPATIBLE_KEY).unwrap().unwrap(),
            ["file/old.zip"]
        );
    }

    #[test]
    fn old_versions_use_bare_file_names() {
        let root = temp("legacy-options");
        let game = instance(&root, "1.12.2", 3);
        resource_pack(&game, "a.zip", r#""pack_format":3"#);
        resource_pack(&game, "b.zip", r#""pack_format":2"#);
        // 還沒啟動過和啟動過兩種情況
        for options in ["", "version:1343\nresourcePacks:[\"a.zip\"]\n"] {
            fs::write(game.join(OPTIONS), options).unwrap();
            set_resource_packs(&game, &["a.zip".into(), "b.zip".into()]).unwrap();
            let written = read_options(&game).unwrap();
            let list = |key| option_list(&written, key).unwrap().unwrap();
            assert_eq!(list(ENABLED_KEY), ["b.zip", "a.zip"]);
            assert_eq!(list(INCOMPATIBLE_KEY), ["b.zip"]);
            assert!(
                list_resource_packs(&game)
                    .unwrap()
                    .iter()
                    .all(|e| e.enabled)
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn replacing_a_file_leaves_no_partial() {
        let dir = temp("replace");
        let path = dir.join("a.json");
        replace_file(&path, b"1").unwrap();
        replace_file(&path, b"2").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"2");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trash_mod_uses_the_chosen_folder() {
        let game = temp("trash-mod");
        archive(&game.join("mods/a.jar"));
        // 停用資料夾沒有這個檔案時，不可以改移啟用中的
        assert!(trash_mod(&game, &game, "a.jar", false).is_err());
        assert!(game.join("mods/a.jar").is_file());
        fs::remove_dir_all(game).unwrap();
    }

    #[test]
    fn resource_packs_keep_other_options() {
        let root = temp("resource");
        let game = instance(&root, "1.21.4", 46);
        for name in ["a.zip", "中文.zip"] {
            resource_pack(&game, name, r#""pack_format":1"#);
        }
        fs::write(
            game.join(OPTIONS),
            "fov:0.5\r\nresourcePacks:[\"vanilla\",\"file/a.zip\",\"mod\"]\r\nlang:zh_tw\r\n",
        )
        .unwrap();

        set_resource_packs(&game, &["中文.zip".into(), "a.zip".into()]).unwrap();
        assert_eq!(
            fs::read_to_string(game.join(OPTIONS)).unwrap(),
            "fov:0.5\r\nresourcePacks:[\"vanilla\",\"file/a.zip\",\"file/中文.zip\",\"mod\"]\r\n\
             lang:zh_tw\r\nincompatibleResourcePacks:[\"file/a.zip\",\"file/中文.zip\"]\r\n"
        );
        assert_eq!(list_resource_packs(&game).unwrap()[0].file, "中文.zip");
        set_resource_packs(&game, &[]).unwrap();
        assert!(
            list_resource_packs(&game)
                .unwrap()
                .iter()
                .all(|e| !e.enabled)
        );
        assert!(set_resource_packs(&game, &["none.zip".into()]).is_err());

        fs::write(game.join(OPTIONS), "resourcePacks:broken\n").unwrap();
        assert!(set_resource_packs(&game, &[]).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shaders_keep_other_settings() {
        let game = temp("shader");
        let name = "光影 a=b.zip";
        archive(&game.join(SHADER_PACKS).join(name));
        fs::create_dir_all(game.join("config")).unwrap();
        fs::write(iris_path(&game), b"#\xe9\nmaxShadowRenderDistance=32\n").unwrap();

        set_shader(&game, Some(name)).unwrap();
        assert!(list_shaders(&game).unwrap()[0].enabled);
        set_shader(&game, None).unwrap();
        assert!(!list_shaders(&game).unwrap()[0].enabled);
        assert_eq!(
            fs::read(iris_path(&game)).unwrap(),
            b"#\xe9\nmaxShadowRenderDistance=32\n\
              shaderPack=\\u5149\\u5f71 a\\=b.zip\nenableShaders=false\n"
        );
        fs::remove_dir_all(game).unwrap();
    }

    #[test]
    fn worlds_and_datapacks() {
        let root = temp("world");
        let game = root.join("game");
        let source = root.join("我的世界");
        fs::create_dir_all(source.join("region")).unwrap();
        fs::write(source.join("level.dat"), b"1").unwrap();
        fs::write(source.join("region/r.mca"), b"2").unwrap();

        let first = import_world(&game, &source).unwrap();
        let second = import_world(&game, &source).unwrap();
        assert_eq!(second.name, "我的世界 (2)");
        assert!(import_world(&game, &root).is_err());
        // 別的匯入留下的資料夾不能被清掉
        fs::create_dir(game.join("import.part")).unwrap();
        fs::write(game.join("import.part/level.dat"), b"other").unwrap();
        assert!(import_world(&game, &source).is_err());
        assert!(game.join("import.part/level.dat").is_file());
        fs::remove_dir_all(game.join("import.part")).unwrap();

        let off = set_world_enabled(&game, &first, false).unwrap();
        // 停用期間遊戲建立了同名世界
        fs::create_dir_all(game.join(SAVES).join(&first.name)).unwrap();
        let on = set_world_enabled(&game, &off, true).unwrap();
        assert_eq!(on.name, "我的世界 (3)");
        assert!(
            game.join(SAVES)
                .join(&on.name)
                .join("region/r.mca")
                .is_file()
        );

        let pack = root.join("data.zip");
        archive(&pack);
        import_datapack(&game, &on, &pack).unwrap();
        set_datapack_enabled(&game, &on, "data.zip", false).unwrap();
        assert!(import_datapack(&game, &on, &pack).is_err());
        assert_eq!(
            list_datapacks(&game, &on).unwrap(),
            [Entry {
                file: "data.zip".into(),
                enabled: false
            }]
        );
        fs::remove_dir_all(root).unwrap();
    }
}
