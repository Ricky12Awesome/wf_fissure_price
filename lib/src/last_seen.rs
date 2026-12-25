//! What WFFP last saw of Warframe, for the settings window to show.

use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

use serde::{Deserialize, Serialize};

use crate::theme::DefaultThemes;
use crate::util::replace_file;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GameDisplay {
    /// Including Xwayland
    X11,
    Wayland,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastSeen {
    /// The theme that automatic detection found.
    pub theme: Option<DefaultThemes>,
    /// What the game's window ran on.
    pub display: Option<GameDisplay>,
    /// When the theme was detected.
    pub theme_at: Option<SystemTime>,
}

impl LastSeen {
    /// `$XDG_STATE_HOME/wffp/last-seen.toml`, normally
    /// `~/.local/state/wffp/last-seen.toml`
    pub fn default_path() -> Option<PathBuf> {
        Some(dirs::state_dir()?.join("wffp").join("last-seen.toml"))
    }

    /// Nothing, if there is no such file or it can't be used.
    pub fn read(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn saw_theme(&mut self, theme: DefaultThemes) {
        self.theme = Some(theme);
        self.theme_at = Some(SystemTime::now());
    }

    /// Only writes the file if something is different.
    pub fn update(path: &Path, change: impl FnOnce(&mut Self)) -> io::Result<()> {
        let old = Self::read(path);
        let mut new = old;
        change(&mut new);
        if new == old {
            return Ok(());
        }
        let text = toml::to_string(&new).map_err(io::Error::other)?;
        replace_file(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_each_part_until_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wffp/last-seen.toml");
        assert_eq!(LastSeen::read(&path), LastSeen::default());
        LastSeen::update(&path, |_| {}).unwrap();
        assert!(!path.exists(), "nothing to remember");

        LastSeen::update(&path, |seen| seen.display = Some(GameDisplay::Wayland)).unwrap();
        let before = SystemTime::now();
        LastSeen::update(&path, |seen| seen.saw_theme(DefaultThemes::ZephyrHarrier)).unwrap();
        let seen = LastSeen::read(&path);
        assert_eq!(seen.theme, Some(DefaultThemes::ZephyrHarrier));
        assert_eq!(seen.display, Some(GameDisplay::Wayland));
        assert!(seen.theme_at.unwrap() >= before);

        // It can have changed and changed back in the meantime.
        LastSeen::update(&path, |seen| seen.saw_theme(DefaultThemes::ZephyrHarrier)).unwrap();
        assert!(LastSeen::read(&path).theme_at > seen.theme_at);
    }

    #[test]
    fn a_broken_file_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("last-seen.toml");
        fs::write(&path, "theme = \"from-a-later-version\"").unwrap();
        assert_eq!(LastSeen::read(&path), LastSeen::default());
        LastSeen::update(&path, |seen| seen.theme = Some(DefaultThemes::Lotus)).unwrap();
        assert_eq!(LastSeen::read(&path).theme, Some(DefaultThemes::Lotus));
    }
}
