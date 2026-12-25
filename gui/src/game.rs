//! What is known about Warframe. It can't be asked, and may not even be running.

use bin::inventory::saved_theme;
use lib::last_seen::{GameDisplay, LastSeen};
use lib::theme::DefaultThemes;

use crate::Environment;

#[derive(Default, Debug, Clone, Copy)]
pub struct Game {
    pub theme: Option<(DefaultThemes, Source)>,
    /// What its window ran on.
    pub display: Option<GameDisplay>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The account data that WFHelper saved.
    Account,
    /// Detected by WFFP.
    Screen,
}

impl Game {
    pub fn look(environment: &Environment) -> Self {
        let seen = environment.last_seen.as_deref().map(LastSeen::read);
        let seen = seen.unwrap_or_default();
        let on_screen = seen.theme.map(|theme| (theme, Source::Screen));
        let saved = environment.inventory.as_deref().and_then(saved_theme);
        let theme = match saved {
            // The theme may have been changed since either of them.
            Some((theme, at)) if on_screen.is_none() || seen.theme_at <= Some(at) => {
                Some((theme, Source::Account))
            }
            _ => on_screen,
        };
        Self {
            theme,
            display: seen.display,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::time::{Duration, SystemTime};

    use lib::theme::DefaultThemes::{Equinox, Stalker};

    use super::*;

    #[test]
    fn the_newer_theme_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let environment = Environment {
            config: dir.path().join("config.toml"),
            last_seen: Some(dir.path().join("last-seen.toml")),
            inventory: Some(dir.path().join("inventory.json")),
            hyprland: false,
        };
        let theme = || Game::look(&environment).theme;
        let see = |change: fn(&mut LastSeen)| {
            LastSeen::update(environment.last_seen.as_deref().unwrap(), change).unwrap();
        };
        assert_eq!(theme(), None);
        see(|seen| seen.saw_theme(Stalker));
        assert_eq!(theme(), Some((Stalker, Source::Screen)));

        let inventory = environment.inventory.as_deref().unwrap();
        fs::write(inventory, r#"{"ThemeStyle":"/Lotus/EquinoxStyle"}"#).unwrap();
        let age = |age| {
            let file = File::options().write(true).open(inventory).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        };
        age(Duration::from_secs(60));
        assert_eq!(theme(), Some((Stalker, Source::Screen)));
        age(Duration::ZERO);
        assert_eq!(theme(), Some((Equinox, Source::Account)));
        see(|seen| seen.theme = None);
        age(Duration::from_secs(60));
        assert_eq!(theme(), Some((Equinox, Source::Account)));

        fs::write(inventory, "{").unwrap();
        assert_eq!(theme(), None);
    }
}
