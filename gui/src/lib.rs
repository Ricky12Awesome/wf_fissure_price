//! The settings window for the config shared with the CLI.

mod assets;
mod fields;
mod game;
mod pages;
mod preview;
mod shortcut;
mod store;
mod themes;
mod view;

use std::path::PathBuf;

pub use assets::Assets;
use bin::inventory::Inventory;
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Task, TitlebarOptions, WindowBounds,
    WindowOptions, px, size,
};
use lib::config::{Config, ConfigError};
use lib::last_seen::LastSeen;
use store::ConfigStore;
pub use view::SettingsView;

pub const APP_ID: &str = "io.github.Ricky12Awesome.WFFissurePrice.Settings";
const TITLE: &str = "WFFP settings";

/// What the window depends on besides its own state.
pub struct Environment {
    pub config: PathBuf,
    /// What WFFP wrote about the game, see [`LastSeen`].
    pub last_seen: Option<PathBuf>,
    /// What WFHelper saved of the account, see [`Inventory`].
    pub inventory: Option<PathBuf>,
    /// Ignores the keys that apps ask for.
    pub hyprland: bool,
}

impl Environment {
    pub fn new(config: Option<PathBuf>) -> Result<Self, ConfigError> {
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        Ok(Self {
            config: config.map_or_else(Config::default_path, Ok)?,
            last_seen: LastSeen::default_path(),
            inventory: Inventory::default_path(),
            hyprland: desktop.split(':').any(|name| name == "Hyprland"),
        })
    }
}

/// Call [`gpui_kit::init`] first.
pub fn open(
    environment: Environment,
    cx: &mut App,
) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<SettingsView>)>> {
    cx.set_global(ConfigStore::open(environment));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(960.), px(680.)),
            cx,
        ))),
        window_min_size: Some(size(px(780.), px(400.))),
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            ..Default::default()
        }),
        app_id: Some(APP_ID.into()),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |window, cx| {
        cx.new(|cx| SettingsView::new(window, cx))
    })
}
