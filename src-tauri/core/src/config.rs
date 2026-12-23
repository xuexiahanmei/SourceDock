//! The app's settings file.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "config.json";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    /// Path of the git executable. Empty means `git` from PATH.
    pub git_path: String,
    pub repos: Vec<RepoEntry>,
    pub keys: Vec<KeyEntry>,
    /// How groups are shown, if the user has changed that. A group has the repositories of one
    /// folder.
    pub groups: Vec<GroupEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepoEntry {
    pub path: String,
    /// Whether the repository takes part when all checked ones are fetched or pulled.
    pub checked: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupEntry {
    pub folder: String,
    /// Empty means a name made from those of the repositories.
    pub name: String,
    pub collapsed: bool,
}

/// An SSH key. Only its location is stored; the key itself is never read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyEntry {
    pub name: String,
    pub path: String,
}

impl Config {
    /// Loads the settings, or the defaults when there are none yet. A damaged file is moved
    /// aside, so that the next save does not destroy it, and described in the message.
    pub fn load(dir: &Path) -> (Self, Option<String>) {
        let file = dir.join(FILE_NAME);
        let problem = match fs::read(&file) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(config) => return (config, None),
                Err(e) => e.to_string(),
            },
            Err(e) if e.kind() == ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => e.to_string(),
        };
        let aside = dir.join("config.invalid.json");
        let kept = match fs::rename(&file, &aside) {
            Ok(()) => format!("原檔已改名為 {}", aside.display()),
            Err(e) => format!("原檔無法改名（{e}），請先自行備份 {}", file.display()),
        };
        let message = format!("設定檔無法讀取，已改用預設值。{kept}。原因：{problem}");
        (Self::default(), Some(message))
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let write = || {
            fs::create_dir_all(dir)?;
            // Write a new file and swap it in, so that a crash cannot leave half a file.
            let new_file = dir.join("config.json.new");
            fs::write(&new_file, serde_json::to_vec_pretty(self)?)?;
            fs::rename(&new_file, dir.join(FILE_NAME))
        };
        write().map_err(|e| format!("無法儲存設定到 {}：{e}", dir.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("not created yet");
        assert_eq!(Config::load(&dir), (Config::default(), None));

        let config = Config {
            git_path: r"C:\Git\cmd\git.exe".to_owned(),
            repos: vec![RepoEntry {
                path: r"D:\專案\repo".to_owned(),
                checked: false,
            }],
            keys: vec![KeyEntry {
                name: "工作".to_owned(),
                path: r"C:\keys\work".to_owned(),
            }],
            groups: vec![GroupEntry {
                folder: r"D:\專案".to_owned(),
                name: "專案".to_owned(),
                collapsed: true,
            }],
        };
        config.save(&dir).unwrap();
        config.save(&dir).unwrap();
        assert_eq!(Config::load(&dir), (config, None));
    }

    #[test]
    fn reads_a_file_from_before_there_were_groups() {
        let dir = tempfile::tempdir().unwrap();
        let old =
            r#"{ "gitPath": "", "repos": [{ "path": "D:/a", "checked": true }], "keys": [] }"#;
        fs::write(dir.path().join(FILE_NAME), old).unwrap();
        let (config, message) = Config::load(dir.path());
        assert_eq!((config.repos.len(), message), (1, None));
    }

    #[test]
    fn keeps_a_damaged_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), "{ damaged").unwrap();

        let (config, message) = Config::load(dir.path());
        assert_eq!(config, Config::default());
        assert!(message.unwrap().contains("config.invalid.json"));
        config.save(dir.path()).unwrap();
        let kept = fs::read_to_string(dir.path().join("config.invalid.json")).unwrap();
        assert_eq!(kept, "{ damaged");
    }
}
