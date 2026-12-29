use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::types::{Project, RecentItem};

/// Computes a fast, stable content fingerprint from file size + first 64 KiB + last 64 KiB.
pub fn video_id(path: &Path) -> io::Result<String> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut h = Sha256::new();
    h.update(size.to_le_bytes());

    let mut buf = vec![0u8; 65_536];
    let n = f.read(&mut buf)?;
    h.update(&buf[..n]);

    if size > 65_536 {
        f.seek(SeekFrom::End(-65_536))?;
        let n2 = f.read(&mut buf)?;
        h.update(&buf[..n2]);
    }
    let digest = h.finalize();
    Ok(digest[..12].iter().map(|b| format!("{b:02x}")).collect())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn open_default() -> Self {
        let base = dirs::data_local_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            root: base.join("vod-splitter"),
        }
    }

    pub fn open(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn project_dir(&self, id: &str) -> PathBuf {
        self.root.join("projects").join(id)
    }

    pub fn project_path(&self, id: &str) -> PathBuf {
        self.project_dir(id).join("project.json")
    }

    pub fn marks_dir(&self) -> PathBuf {
        let d = self.root.join("tmp");
        let _ = fs::create_dir_all(&d);
        d
    }

    pub fn load_project(&self, id: &str) -> io::Result<Option<Project>> {
        let p = self.project_path(id);
        if !p.is_file() {
            return Ok(None);
        }
        let bytes = fs::read(&p)?;
        let proj: Project = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(Some(proj))
    }

    pub fn save_project(&self, project: &Project) -> io::Result<()> {
        let dir = self.project_dir(&project.id);
        fs::create_dir_all(&dir)?;
        let dest = dir.join("project.json");
        let tmp = dir.join("project.json.tmp");
        let json = serde_json::to_vec_pretty(project)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &dest)?;
        let _ = self.update_recents(project);
        Ok(())
    }

    fn prefs_path(&self) -> PathBuf {
        self.root.join("prefs.json")
    }

    fn load_prefs(&self) -> serde_json::Map<String, serde_json::Value> {
        fs::read(self.prefs_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Saved appearance, or the default when `prefs.json` is missing or unreadable.
    pub fn load_theme(&self) -> ThemeMode {
        self.load_prefs()
            .remove("theme")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Saves the appearance and leaves every other key in `prefs.json` as it was.
    pub fn save_theme(&self, mode: ThemeMode) -> io::Result<()> {
        let to_io = |e| io::Error::new(io::ErrorKind::Other, e);
        let mut prefs = self.load_prefs();
        prefs.insert("theme".into(), serde_json::to_value(mode).map_err(to_io)?);
        let json = serde_json::to_vec_pretty(&prefs).map_err(to_io)?;
        fs::create_dir_all(&self.root)?;
        let tmp = self.root.join("prefs.json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, self.prefs_path())
    }

    fn recents_path(&self) -> PathBuf {
        self.root.join("recents.json")
    }

    pub fn list_recents(&self) -> Vec<RecentItem> {
        let Ok(bytes) = fs::read(self.recents_path()) else {
            return Vec::new();
        };
        serde_json::from_slice::<Vec<RecentItem>>(&bytes).unwrap_or_default()
    }

    fn update_recents(&self, project: &Project) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let mut items = self.list_recents();
        items.retain(|r| r.id != project.id && r.path != project.path);
        let name = project
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("video")
            .to_string();
        items.insert(
            0,
            RecentItem {
                id: project.id.clone(),
                path: project.path.clone(),
                name,
                duration: project.media.duration,
                game_count: project.games.len(),
                set_count: project.sets.len(),
                updated_unix: project.updated_unix,
            },
        );
        items.truncate(12);
        let dest = self.recents_path();
        let tmp = self.root.join("recents.json.tmp");
        let json = serde_json::to_vec_pretty(&items)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &dest)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> Store {
        let root = std::env::temp_dir().join(format!("vod-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        Store::open(root)
    }

    #[test]
    fn theme_defaults_to_dark_and_round_trips() {
        let store = temp_store("theme");
        assert_eq!(store.load_theme(), ThemeMode::Dark);
        for mode in [ThemeMode::Light, ThemeMode::Dark, ThemeMode::Light] {
            store.save_theme(mode).unwrap();
            assert_eq!(store.load_theme(), mode);
        }
        fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn unreadable_prefs_fall_back_and_other_keys_are_kept() {
        let store = temp_store("prefs");
        fs::create_dir_all(store.root()).unwrap();
        fs::write(store.prefs_path(), b"{ not json").unwrap();
        assert_eq!(store.load_theme(), ThemeMode::Dark);

        fs::write(store.prefs_path(), br#"{"theme":"sepia","volume":3}"#).unwrap();
        assert_eq!(store.load_theme(), ThemeMode::Dark);
        store.save_theme(ThemeMode::Light).unwrap();
        assert_eq!(store.load_theme(), ThemeMode::Light);
        assert_eq!(store.load_prefs()["volume"], 3);
        fs::remove_dir_all(store.root()).unwrap();
    }
}
