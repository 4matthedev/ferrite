//! Profile isolation — the core feature.
//!
//! Every profile is a fully self-contained directory:
//! `<app_data>/ferrite/profiles/<name>/{minecraft,saves,mods,config,runtime,profile.json}`.
//! Zero shared state between profiles; the real `.minecraft` is never touched.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::Auth;
use crate::error::{Error, Result};

/// Per-profile JVM settings (persisted in `profile.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct JvmConfig {
    /// `-Xmx` allocation in MiB.
    pub memory_mb: u32,
    /// Extra JVM flags appended verbatim.
    #[serde(default)]
    pub extra_args: Vec<String>,
    /// Explicit java executable. `None` = auto-detect (PATH, then managed runtime).
    #[serde(default)]
    pub java_path: Option<String>,
}

impl Default for JvmConfig {
    fn default() -> Self {
        Self {
            memory_mb: 2048,
            extra_args: Vec::new(),
            java_path: None,
        }
    }
}

/// A launcher profile: everything Ferrite knows about one isolated install.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub name: String,
    pub minecraft_version: String,
    pub auth: Auth,
    #[serde(default)]
    pub jvm: JvmConfig,
}

impl Profile {
    pub fn new(name: impl Into<String>, minecraft_version: impl Into<String>, auth: Auth) -> Self {
        Self {
            name: name.into(),
            minecraft_version: minecraft_version.into(),
            auth,
            jvm: JvmConfig::default(),
        }
    }
}

/// Profile names become directory names: keep them boring and safe.
pub fn valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub struct ProfileStore {
    root: PathBuf,
}

impl ProfileStore {
    /// `<dirs data_local_dir>/ferrite` — never the real `.minecraft`.
    pub fn app_data_dir() -> Result<PathBuf> {
        dirs::data_local_dir()
            .map(|d| d.join("ferrite"))
            .ok_or_else(|| Error::Other("could not determine app data dir".into()))
    }

    pub fn new() -> Result<Self> {
        Ok(Self {
            root: Self::app_data_dir()?.join("profiles"),
        })
    }

    /// Test/embedded constructor.
    pub fn with_root(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn list(&self) -> Result<Vec<Profile>> {
        let mut out = Vec::new();
        let entries = match fs::read_dir(&self.root) {
            Ok(e) => e,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(err) => return Err(err.into()),
        };
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            if let Ok(p) = Self::read_profile_json(&entry.path()) {
                out.push(p);
            }
        }
        out.sort_by_key(|a| a.name.to_lowercase());
        Ok(out)
    }

    pub fn create(&self, name: &str, minecraft_version: &str, auth: Auth) -> Result<Profile> {
        if !valid_profile_name(name) {
            return Err(Error::InvalidProfileName(name.to_string()));
        }
        let dir = self.dir(name);
        if dir.exists() {
            return Err(Error::ProfileExists(name.to_string()));
        }
        for sub in ["minecraft", "saves", "mods", "config", "runtime"] {
            fs::create_dir_all(dir.join(sub))?;
        }
        let profile = Profile::new(name, minecraft_version, auth);
        self.save(&profile)?;
        Ok(profile)
    }

    pub fn load(&self, name: &str) -> Result<Profile> {
        if !valid_profile_name(name) {
            return Err(Error::InvalidProfileName(name.to_string()));
        }
        let path = self.dir(name).join("profile.json");
        if !path.exists() {
            return Err(Error::ProfileNotFound(name.to_string()));
        }
        Self::read_profile_json(&self.dir(name))
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        if !valid_profile_name(&profile.name) {
            return Err(Error::InvalidProfileName(profile.name.clone()));
        }
        let dir = self.dir(&profile.name);
        fs::create_dir_all(&dir)?;
        write_private_json(&dir.join("profile.json"), profile)?;
        Ok(())
    }

    pub fn delete(&self, name: &str) -> Result<()> {
        let dir = self.dir(name);
        if !dir.exists() {
            return Err(Error::ProfileNotFound(name.to_string()));
        }
        fs::remove_dir_all(dir)?;
        Ok(())
    }

    pub fn rename(&self, old: &str, new: &str) -> Result<Profile> {
        let mut profile = self.load(old)?;
        if !valid_profile_name(new) {
            return Err(Error::InvalidProfileName(new.to_string()));
        }
        if self.dir(new).exists() {
            return Err(Error::ProfileExists(new.to_string()));
        }
        fs::rename(self.dir(old), self.dir(new))?;
        profile.name = new.to_string();
        self.save(&profile)?;
        Ok(profile)
    }

    /// Full copy of the profile directory (game data, saves, mods, runtime, tokens).
    pub fn clone_profile(&self, src: &str, dst: &str) -> Result<Profile> {
        let profile = self.load(src)?;
        if !valid_profile_name(dst) {
            return Err(Error::InvalidProfileName(dst.to_string()));
        }
        if self.dir(dst).exists() {
            return Err(Error::ProfileExists(dst.to_string()));
        }
        copy_dir_tree(&self.dir(src), &self.dir(dst))?;
        let mut cloned = profile;
        cloned.name = dst.to_string();
        self.save(&cloned)?;
        Ok(cloned)
    }

    fn read_profile_json(dir: &Path) -> Result<Profile> {
        let raw = fs::read_to_string(dir.join("profile.json"))?;
        let profile: Profile = serde_json::from_str(&raw)?;
        Ok(profile)
    }
}

/// Write JSON with 0600 perms on unix — profile.json can hold refresh tokens.
fn write_private_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(serde_json::to_vec_pretty(value)?.as_slice())?;
    Ok(())
}

fn copy_dir_tree(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(tag: &str) -> (ProfileStore, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "ferrite-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        (ProfileStore::with_root(root.clone()), root)
    }

    fn auth() -> Auth {
        Auth::offline("Steve").unwrap()
    }

    #[test]
    fn create_makes_isolated_layout() {
        let (store, root) = temp_store("create");
        let p = store.create("vanilla", "1.20.1", auth()).unwrap();
        assert_eq!(p.name, "vanilla");
        let dir = store.dir("vanilla");
        for sub in ["minecraft", "saves", "mods", "config", "runtime"] {
            assert!(dir.join(sub).is_dir(), "missing {sub}");
        }
        assert!(dir.join("profile.json").is_file());
        // root is under the temp dir, never ~/.minecraft
        assert!(root.starts_with(std::env::temp_dir()));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_rejects_duplicates_and_bad_names() {
        let (store, root) = temp_store("dup");
        store.create("vanilla", "1.20.1", auth()).unwrap();
        assert!(matches!(
            store.create("vanilla", "1.20.1", auth()),
            Err(Error::ProfileExists(_))
        ));
        assert!(matches!(
            store.create("bad/name", "1.20.1", auth()),
            Err(Error::InvalidProfileName(_))
        ));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn list_load_save_roundtrip() {
        let (store, root) = temp_store("roundtrip");
        store.create("alpha", "1.20.1", auth()).unwrap();
        store.create("beta", "1.21.4", auth()).unwrap();
        let mut list = store.list().unwrap();
        assert_eq!(list.len(), 2);
        list.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(list[0].name, "alpha");

        let mut p = store.load("beta").unwrap();
        p.jvm.memory_mb = 4096;
        p.jvm.extra_args.push("-XX:+UseG1GC".into());
        store.save(&p).unwrap();
        let reloaded = store.load("beta").unwrap();
        assert_eq!(reloaded.jvm.memory_mb, 4096);
        assert_eq!(reloaded.jvm.extra_args, vec!["-XX:+UseG1GC".to_string()]);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rename_and_delete() {
        let (store, root) = temp_store("rename");
        store.create("old", "1.20.1", auth()).unwrap();
        fs::write(store.dir("old").join("saves").join("world"), b"x").unwrap();
        let renamed = store.rename("old", "new").unwrap();
        assert_eq!(renamed.name, "new");
        assert!(store.dir("new").join("saves").join("world").is_file());
        assert!(!store.dir("old").exists());
        store.delete("new").unwrap();
        assert!(!store.dir("new").exists());
        assert!(matches!(
            store.delete("new"),
            Err(Error::ProfileNotFound(_))
        ));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn clone_copies_everything() {
        let (store, root) = temp_store("clone");
        store.create("src", "1.20.1", auth()).unwrap();
        fs::write(store.dir("src").join("mods").join("mod.jar"), b"payload").unwrap();
        let cloned = store.clone_profile("src", "dst").unwrap();
        assert_eq!(cloned.name, "dst");
        assert_eq!(
            fs::read(store.dir("dst").join("mods").join("mod.jar")).unwrap(),
            b"payload"
        );
        assert!(store.dir("src").join("mods").join("mod.jar").is_file());
        fs::remove_dir_all(&root).ok();
    }
}
