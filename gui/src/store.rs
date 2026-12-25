//! The config file as the window sees it. Every edit is saved right away.

use std::fmt;
use std::path::Path;

use gpui_kit::{App, BorrowAppContext as _, Global, SharedString};
use lib::config::{Config, ConfigError};

use crate::Environment;
use crate::game::Game;

pub struct ConfigStore {
    environment: Environment,
    config: Config,
    game: Game,
    problem: Option<Problem>,
}

pub enum Problem {
    /// The file can't be used, and must not be replaced with defaults.
    Unreadable(ConfigError),
    /// The latest edit is shown, but the file still has the previous values.
    NotSaved(ConfigError),
    FileChooser(SharedString),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(err) => err.fmt(f),
            Self::NotSaved(err) => write!(f, "Couldn’t save: {err}"),
            Self::FileChooser(err) => write!(
                f,
                "Couldn’t open the file chooser. Type the path instead. ({err})"
            ),
        }
    }
}

impl Global for ConfigStore {}

impl ConfigStore {
    pub fn open(environment: Environment) -> Self {
        let mut store = Self {
            game: Game::look(&environment),
            environment,
            config: Config::default(),
            problem: None,
        };
        store.load();
        store
    }

    pub fn path(&self) -> &Path {
        &self.environment.config
    }

    pub fn on_hyprland(&self) -> bool {
        self.environment.hyprland
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn game(&self) -> Game {
        self.game
    }

    pub fn problem(&self) -> Option<&Problem> {
        self.problem.as_ref()
    }

    /// Why the setting with this key couldn't be saved.
    pub fn rejection(&self, setting: &str) -> Option<&str> {
        match &self.problem {
            Some(Problem::NotSaved(ConfigError::Invalid { key, reason })) if *key == setting => {
                Some(reason)
            }
            _ => None,
        }
    }

    fn load(&mut self) {
        match Config::read_or_default(&self.environment.config) {
            Ok(config) => {
                self.config = config;
                self.problem = None;
            }
            Err(err) => self.problem = Some(Problem::Unreadable(err)),
        }
    }

    fn edit(&mut self, change: impl FnOnce(&mut Config)) {
        // Start from the file, which may have been edited elsewhere.
        self.load();
        if self.problem.is_some() {
            return;
        }
        let saved = self.config.clone();
        change(&mut self.config);
        if self.config != saved {
            self.problem = self
                .config
                .write(&self.environment.config)
                .err()
                .map(Problem::NotSaved);
        }
    }
}

pub fn config(cx: &App) -> &Config {
    cx.global::<ConfigStore>().config()
}

pub fn game(cx: &App) -> Game {
    cx.global::<ConfigStore>().game()
}

pub fn edit(cx: &mut App, change: impl FnOnce(&mut Config)) {
    cx.update_global(|store: &mut ConfigStore, _| store.edit(change));
}

pub fn reload(cx: &mut App) {
    cx.update_global(|store: &mut ConfigStore, _| store.load());
}

/// Pick up what changed elsewhere when the user returns, but keep an edit in progress.
pub fn refresh(cx: &mut App) {
    cx.update_global(|store: &mut ConfigStore, _| {
        store.game = Game::look(&store.environment);
        if !matches!(store.problem, Some(Problem::NotSaved(_))) {
            store.load();
        }
    });
}

/// Explain why a value for the setting with this key can't be used.
pub fn reject(cx: &mut App, key: &'static str, reason: String) {
    cx.update_global(|store: &mut ConfigStore, _| {
        store.problem = Some(Problem::NotSaved(ConfigError::Invalid { key, reason }));
    });
}

pub fn file_chooser_failed(cx: &mut App, reason: impl Into<SharedString>) {
    cx.update_global(|store: &mut ConfigStore, _| {
        store.problem = Some(Problem::FileChooser(reason.into()));
    });
}
