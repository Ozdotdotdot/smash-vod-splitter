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
