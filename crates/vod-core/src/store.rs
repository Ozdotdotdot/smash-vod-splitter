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

/// Saved appearance choice. `System` follows the operating system.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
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

    /// Saved appearance, or `System` when `prefs.json` is missing or unreadable. The old `theme` key
    /// is ignored: it was written before the app could follow the system.
    pub fn load_appearance(&self) -> Appearance {
        self.load_prefs()
            .remove("appearance")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// Saves the appearance and leaves every other key in `prefs.json` as it was.
    pub fn save_appearance(&self, appearance: Appearance) -> io::Result<()> {
        let to_io = |e| io::Error::new(io::ErrorKind::Other, e);
        let mut prefs = self.load_prefs();
        prefs.insert(
            "appearance".into(),
            serde_json::to_value(appearance).map_err(to_io)?,
        );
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
            .tournament_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                project
                    .path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("video")
                    .to_string()
            });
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
    fn appearance_follows_the_system_until_chosen() {
        let store = temp_store("appearance");
        assert_eq!(store.load_appearance(), Appearance::System);
        for a in [Appearance::Light, Appearance::Dark, Appearance::System] {
            store.save_appearance(a).unwrap();
            assert_eq!(store.load_appearance(), a);
        }
        fs::remove_dir_all(store.root()).unwrap();
    }

    #[test]
    fn old_or_unreadable_prefs_mean_system_and_other_keys_are_kept() {
        let store = temp_store("prefs");
        fs::create_dir_all(store.root()).unwrap();
        for old in [&b"{ not json"[..], br#"{"theme":"dark"}"#, br#"{"appearance":"sepia"}"#] {
            fs::write(store.prefs_path(), old).unwrap();
            assert_eq!(store.load_appearance(), Appearance::System);
        }

        fs::write(store.prefs_path(), br#"{"theme":"dark","volume":3}"#).unwrap();
        store.save_appearance(Appearance::Light).unwrap();
        assert_eq!(store.load_appearance(), Appearance::Light);
        assert_eq!(store.load_prefs()["volume"], 3);
        fs::remove_dir_all(store.root()).unwrap();
    }
}
