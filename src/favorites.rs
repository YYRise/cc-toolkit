//! Favorite sessions: cck's own list of session ids.
//!
//! Kept outside Claude Code's data, in `$XDG_DATA_HOME/cck/favorites.json` (default
//! `~/.local/share/cck/favorites.json`), so cck never writes into `~/.claude` for it.
//! A favorite is only a mark: Claude Code's own cleanup (`cleanupPeriodDays`) still
//! deletes old sessions, favorite or not.

use crate::claude::delete::is_session_id;
use crate::claude::home_dir;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Favorites {
    path: PathBuf,
    ids: BTreeSet<String>,
    /// Why the file could not be read. Saving is refused then, so a file we failed to
    /// understand is never overwritten with an empty list.
    broken: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct FileFormat {
    version: u32,
    sessions: Vec<String>,
}

/// `$XDG_DATA_HOME/cck/favorites.json`, else `~/.local/share/cck/favorites.json`.
pub fn default_path() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home_dir().join(".local/share"));
    data.join("cck").join("favorites.json")
}

impl Favorites {
    /// Reads the list. A missing file is an empty list; an unreadable one is empty too,
    /// but marked broken (see [`Favorites::problem`]).
    pub fn load(path: &Path) -> Self {
        let mut fav = Favorites {
            path: path.to_path_buf(),
            ids: BTreeSet::new(),
            broken: None,
        };
        match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<FileFormat>(&bytes) {
                Ok(file) => {
                    fav.ids = file
                        .sessions
                        .into_iter()
                        .filter(|id| is_session_id(id))
                        .collect();
                }
                Err(e) => fav.broken = Some(e.to_string()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => fav.broken = Some(e.to_string()),
        }
        fav
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Why the file could not be read, if it could not.
    pub fn problem(&self) -> Option<&str> {
        self.broken.as_deref()
    }

    pub fn contains(&self, id: &str) -> bool {
        self.ids.contains(id)
    }

    /// Marks all of `ids` as favorites, unless all already are: then unmarks them.
    /// Returns whether they are favorites now.
    pub fn toggle(&mut self, ids: &[String]) -> bool {
        let ids: Vec<&String> = ids.iter().filter(|id| is_session_id(id)).collect();
        let add = ids.iter().any(|id| !self.ids.contains(*id));
        for id in ids {
            if add {
                self.ids.insert(id.clone());
            } else {
                self.ids.remove(id);
            }
        }
        add
    }

    /// Unmarks `ids`; returns whether any was a favorite.
    pub fn remove(&mut self, ids: &[String]) -> bool {
        let before = self.ids.len();
        for id in ids {
            self.ids.remove(id);
        }
        self.ids.len() != before
    }

    /// Writes the list: to a temporary file in the same directory, then renamed over
    /// the old one, so a crash never leaves a half-written file.
    pub fn save(&self) -> Result<()> {
        if let Some(e) = &self.broken {
            bail!("{} ({e})", self.path.display());
        }
        let dir = self
            .path
            .parent()
            .context("favorites path has no directory")?;
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        let file = FileFormat {
            version: 1,
            sessions: self.ids.iter().cloned().collect(),
        };
        let mut json = serde_json::to_vec_pretty(&file)?;
        json.push(b'\n');
        let tmp = dir.join(format!(".favorites.json.{}", std::process::id()));
        let write = || -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
            fs::rename(&tmp, &self.path)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0123abcd-0000-4000-8000-00000000000a";
    const B: &str = "0123abcd-0000-4000-8000-00000000000b";

    #[test]
    fn missing_file_is_an_empty_list() {
        let dir = tempfile::tempdir().unwrap();
        let fav = Favorites::load(&dir.path().join("cck/favorites.json"));
        assert!(fav.problem().is_none());
        assert!(!fav.contains(A));
    }

    #[test]
    fn toggles_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cck/favorites.json");
        let mut fav = Favorites::load(&path);
        assert!(fav.toggle(&[A.into()]));
        // Mixed selection: any non-favorite means "mark all".
        assert!(fav.toggle(&[A.into(), B.into()]));
        fav.save().unwrap();

        let mut fav = Favorites::load(&path);
        assert!(fav.contains(A) && fav.contains(B));
        assert!(!fav.toggle(&[A.into(), B.into()]));
        assert!(!fav.contains(A) && !fav.contains(B));
        assert!(!fav.toggle(&["../../etc".into()]));
        assert!(!fav.contains("../../etc"));
        // No temporary file is left behind.
        let names: Vec<_> = fs::read_dir(dir.path().join("cck"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(names.len(), 1);
    }

    #[test]
    fn remove_reports_whether_anything_changed() {
        let dir = tempfile::tempdir().unwrap();
        let mut fav = Favorites::load(&dir.path().join("f.json"));
        fav.toggle(&[A.into()]);
        assert!(!fav.remove(&[B.into()]));
        assert!(fav.remove(&[A.into(), B.into()]));
    }

    #[test]
    fn a_broken_file_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("favorites.json");
        fs::write(&path, "not json").unwrap();
        let mut fav = Favorites::load(&path);
        assert!(fav.problem().is_some());
        fav.toggle(&[A.into()]);
        assert!(fav.save().is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "not json");
    }

    #[test]
    fn ignores_ids_that_are_not_session_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("favorites.json");
        fs::write(
            &path,
            format!(r#"{{"version":1,"sessions":["{A}","../x",""]}}"#),
        )
        .unwrap();
        let fav = Favorites::load(&path);
        assert!(fav.contains(A));
        assert!(!fav.contains("../x"));
    }
}
