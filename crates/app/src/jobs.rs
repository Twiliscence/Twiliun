//! 會改動玩家內容的操作。在背景執行緒依序執行。

use std::path::{Path, PathBuf};

use twiliun_core::content::{self, World};

#[derive(Debug, Clone, PartialEq)]
pub enum ImportKind {
    Mod,
    ResourcePack,
    Shader,
    World,
    Datapack(World),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    ModEnabled(String, bool),
    /// 檔名，以及它是不是啟用中
    RemoveMod(String, bool),
    /// 啟用的資源包，第一個優先度最高
    ResourcePacks(Vec<String>),
    Shader(Option<String>),
    WorldEnabled(World, bool),
    TrashWorld(World),
    DatapackEnabled(World, String, bool),
    TrashDatapack(World, String, bool),
    Import {
        kind: ImportKind,
        source: PathBuf,
        /// 啟動器下載的暫存檔，匯入後刪掉
        downloaded: bool,
    },
}

fn run_one(job: Job, data_dir: &Path, game_dir: &Path) -> Result<(), String> {
    match job {
        Job::ModEnabled(file, on) => content::set_mod_enabled(data_dir, game_dir, &file, on),
        Job::RemoveMod(file, on) => content::trash_mod(data_dir, game_dir, &file, on),
        Job::ResourcePacks(enabled) => content::set_resource_packs(game_dir, &enabled),
        Job::Shader(file) => content::set_shader(game_dir, file.as_deref()),
        Job::WorldEnabled(world, on) => content::set_world_enabled(game_dir, &world, on).map(drop),
        Job::TrashWorld(world) => content::trash_world(game_dir, &world),
        Job::DatapackEnabled(world, file, on) => {
            content::set_datapack_enabled(game_dir, &world, &file, on)
        }
        Job::TrashDatapack(world, file, on) => content::trash_datapack(game_dir, &world, &file, on),
        Job::Import {
            kind,
            source,
            downloaded,
        } => {
            let result = match kind {
                ImportKind::Mod => content::import_mod(data_dir, game_dir, &source).map(drop),
                ImportKind::ResourcePack => {
                    content::import_resource_pack(game_dir, &source).map(drop)
                }
                ImportKind::Shader => content::import_shader(game_dir, &source).map(drop),
                ImportKind::World => content::import_world(game_dir, &source).map(drop),
                ImportKind::Datapack(world) => {
                    content::import_datapack(game_dir, &world, &source).map(drop)
                }
            };
            if downloaded {
                // 刪不掉只是多占空間
                let _ = std::fs::remove_file(source);
            }
            result
        }
    }
}

/// 一項失敗不影響其他項目，錯誤訊息全部回傳
pub fn run(jobs: Vec<Job>, data_dir: &Path, game_dir: &Path) -> Result<(), String> {
    let errors: Vec<String> = jobs
        .into_iter()
        .filter_map(|job| run_one(job, data_dir, game_dir).err())
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n"))
    }
}

/// 遊戲執行中先記下來的模組變更。同一個模組切回原狀時，兩次抵銷。
pub fn queue_toggle(pending: &mut Vec<Job>, file: &str, on: bool) {
    let same = pending
        .iter()
        .position(|j| matches!(j, Job::ModEnabled(f, _) if f == file));
    match same {
        Some(index) => {
            pending.remove(index);
        }
        None => pending.push(Job::ModEnabled(file.to_owned(), on)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggling_twice_cancels() {
        let mut pending = Vec::new();
        queue_toggle(&mut pending, "a.jar", false);
        queue_toggle(&mut pending, "b.jar", true);
        queue_toggle(&mut pending, "a.jar", true);
        assert_eq!(pending, [Job::ModEnabled("b.jar".into(), true)]);
    }
}
