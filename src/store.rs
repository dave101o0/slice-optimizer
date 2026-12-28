//! Finished runs, kept on this computer so they can be looked at and sliced again.
//!
//! Each run is a folder with `run.json`, a copy of the project, and one preview per result.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::engine::Report;
use crate::preview::Preview;

#[derive(Clone, Serialize, Deserialize)]
pub struct Info {
    /// Where the project was opened from.
    pub project: PathBuf,
    pub created: String,
    pub plates: Vec<u32>,
    pub report: Report,
}

#[derive(Clone)]
pub struct Run {
    pub folder: PathBuf,
    pub info: Info,
}

impl Run {
    pub fn project_copy(&self) -> PathBuf {
        self.folder.join("project.3mf")
    }

    pub fn thumbnail(&self) -> PathBuf {
        self.folder.join("thumbnail.png")
    }

    pub fn name(&self) -> String {
        self.info.project.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn save(&self) -> std::io::Result<()> {
        write_whole(&self.folder.join("run.json"), &self.info)
    }

    pub fn size(&self) -> u64 {
        std::fs::read_dir(&self.folder)
            .map(|d| d.flatten().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum())
            .unwrap_or(0)
    }

    pub fn delete(&self) -> std::io::Result<()> {
        std::fs::remove_dir_all(&self.folder)
    }
}

/// Writes a value as JSON beside the final name first, so a crash cannot leave half a file.
pub fn write_whole(file: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    let written = std::fs::File::create(&part)?;
    serde_json::to_writer(&written, value)?;
    written.sync_all()?;
    std::fs::rename(part, file)
}

pub fn preview_path(folder: &Path, key: &str) -> PathBuf {
    folder.join(format!("{key}.preview"))
}

/// Removes the previews whose names start like this, left behind by work that did not finish.
pub fn remove_previews(folder: &Path, start: &str) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if name.starts_with(start) && name.ends_with(".preview") {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

pub fn load_preview(folder: &Path, key: &str) -> Option<Preview> {
    Preview::load(&preview_path(folder, key))
}

fn root() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_DATA_HOME").or_else(|| var("HOME").map(|h| h.join(".local/share")))
    };
    Some(base?.join("OrcaOptimizer").join("runs"))
}

/// A new, empty folder for a run.
pub fn new_folder() -> Result<PathBuf, String> {
    let root = root().ok_or("Cannot find a folder to store runs in.")?;
    std::fs::create_dir_all(&root).map_err(|e| format!("Cannot store runs in {}: {e}", root.display()))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    for n in 1..100 {
        let folder = root.join(if n == 1 { stamp.clone() } else { format!("{stamp}-{n}") });
        if std::fs::create_dir(&folder).is_ok() {
            return Ok(folder);
        }
    }
    Err(format!("Cannot store runs in {}", root.display()))
}

/// Every finished run, newest first. Damaged or unfinished ones are left out.
pub fn list() -> Vec<Run> {
    let Some(entries) = root().and_then(|r| std::fs::read_dir(r).ok()) else { return Vec::new() };
    let mut runs: Vec<Run> = entries
        .flatten()
        .filter_map(|e| {
            let folder = e.path();
            let info = serde_json::from_slice(&std::fs::read(folder.join("run.json")).ok()?).ok()?;
            Some(Run { folder, info })
        })
        .collect();
    runs.sort_by(|a, b| b.folder.cmp(&a.folder));
    runs
}
