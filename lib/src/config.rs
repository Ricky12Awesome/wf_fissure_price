//! Settings shared by the CLI and the settings window, stored as TOML.
//!
//! Keys match the CLI's options, so a value given on the command line can
//! replace the one from the file.

use std::fs;
use std::io::ErrorKind;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
#[cfg(feature = "clap")]
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use toml_edit::{DocumentMut, Item, Table, TableLike, Value};

use crate::theme::{DefaultThemes, Theme};
use crate::util::{PIXEL_MARGIN_TOP, replace_file};

pub const UI_SCALE_RANGE: RangeInclusive<f32> = 0.5..=3.0;
pub const OVERLAY_SCALE_RANGE: RangeInclusive<f32> = 0.1..=12.0;

#[derive(Error, Debug)]
pub enum ConfigError {
    #[error("could not locate the user's config directory")]
    NoConfigDir,
    #[error("could not read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("could not write {}: {source}", path.display())]
    Write {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config {}: {message}", path.display())]
    Parse { path: PathBuf, message: String },
    #[error(transparent)]
    Serialize(#[from] toml::ser::Error),
    #[error("{key} {reason}")]
    Invalid { key: &'static str, reason: String },
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum ShortcutMethod {
    #[default]
    Portal,
    X11,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum GameShortcut {
    #[default]
    Auto,
    X11,
    Portal,
    None,
}

impl GameShortcut {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::X11 => "x11",
            Self::Portal => "portal",
            Self::None => "none",
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum GameColorSpace {
    #[default]
    Auto,
    Srgb,
    Hdr10,
    Scrgb,
}

impl GameColorSpace {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Srgb => "srgb",
            Self::Hdr10 => "hdr10",
            Self::Scrgb => "scrgb",
        }
    }
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum OverlayMethod {
    /// In-process Vulkan overlay, launched with wffp-hud COMMAND
    Game,
    Wayland,
    X11,
    #[default]
    Auto,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayAnchor {
    TopLeft,
    #[default]
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DetectionMethod {
    /// The theme seen on screen
    Auto,
    /// The overlay's theme, or the one seen on screen if it has none
    #[default]
    Overlay,
    #[serde(untagged)]
    Default(DefaultThemes),
    #[serde(untagged)]
    Custom(Theme),
}

#[cfg(feature = "clap")]
impl clap::ValueEnum for DetectionMethod {
    fn value_variants<'a>() -> &'a [Self] {
        static VARIANTS: LazyLock<Vec<DetectionMethod>> = LazyLock::new(|| {
            [DetectionMethod::Auto, DetectionMethod::Overlay]
                .into_iter()
                .chain(DefaultThemes::ALL.map(DetectionMethod::Default))
                .collect()
        });
        &VARIANTS
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        match self {
            Self::Auto => Some(clap::builder::PossibleValue::new("auto")),
            Self::Overlay => Some(clap::builder::PossibleValue::new("overlay")),
            Self::Default(theme) => theme.to_possible_value(),
            Self::Custom(_) => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "[u32; 4]", into = "[u32; 4]")]
pub struct Geometry {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl From<[u32; 4]> for Geometry {
    fn from([x, y, width, height]: [u32; 4]) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

impl From<Geometry> for [u32; 4] {
    fn from(geometry: Geometry) -> [u32; 4] {
        [geometry.x, geometry.y, geometry.width, geometry.height]
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
#[serde(rename_all = "kebab-case")]
pub enum GeometryMethod {
    Hyprland,
    Sway,
    Kde,
    Gnome,
    Unknown,
    #[default]
    Auto,
    #[cfg_attr(feature = "clap", clap(skip))]
    #[serde(untagged)]
    Static(Geometry),
    #[cfg_attr(feature = "clap", clap(skip))]
    #[serde(untagged)]
    /// command must output 4 comma seperated numbers like: `x, y, width, height`
    Command(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub game_ui_scale: f32,
    pub game_shortcut: GameShortcut,
    pub game_color_space: GameColorSpace,
    pub test_shortcut_trigger: String,
    pub game_layer_dir: Option<PathBuf>,
    pub game_font: Option<PathBuf>,
    pub ee_log: Option<PathBuf>,
    pub shortcut: ShortcutConfig,
    pub overlay: OverlayConfig,
    pub geometry: GeometryConfig,
    pub misc: MiscConfig,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShortcutConfig {
    pub trigger: String,
    pub id: String,
    pub method: ShortcutMethod,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OverlayConfig {
    pub method: OverlayMethod,
    pub anchor: OverlayAnchor,
    /// top, right, bottom, left
    pub margin: [i32; 4],
    pub scale_margin: bool,
    pub scale: Option<f32>,
    pub theme: Option<DefaultThemes>,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeometryConfig {
    pub method: GeometryMethod,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MiscConfig {
    pub detection_method: DetectionMethod,
    pub prices: Option<PathBuf>,
    pub filtered_items: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            game_ui_scale: 1.0,
            game_shortcut: Default::default(),
            game_color_space: Default::default(),
            test_shortcut_trigger: "F8".into(),
            game_layer_dir: None,
            game_font: None,
            ee_log: None,
            shortcut: Default::default(),
            overlay: Default::default(),
            geometry: Default::default(),
            misc: Default::default(),
        }
    }
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        Self {
            trigger: "Home".into(),
            id: "wf_fissure_price_activate".into(),
            method: Default::default(),
        }
    }
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            method: Default::default(),
            anchor: Default::default(),
            margin: [PIXEL_MARGIN_TOP as i32, 0, 0, 0],
            scale_margin: true,
            scale: None,
            theme: None,
        }
    }
}

impl Config {
    /// `$XDG_CONFIG_HOME/wffp/config.toml`, normally `~/.config/wffp/config.toml`
    pub fn default_path() -> Result<PathBuf, ConfigError> {
        let dir = dirs::config_dir().ok_or(ConfigError::NoConfigDir)?;
        Ok(dir.join("wffp").join("config.toml"))
    }

    /// Read a config file that has to exist.
    pub fn read(path: &Path) -> Result<Self, ConfigError> {
        let text = fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.into(),
            source,
        })?;
        let config: Self = toml::from_str(&text).map_err(|err| ConfigError::Parse {
            path: path.into(),
            message: err.to_string(),
        })?;
        config.validate().map_err(|err| ConfigError::Parse {
            path: path.into(),
            message: err.to_string(),
        })?;
        Ok(config)
    }

    /// Like [`Self::read`], with the defaults if there is no such file.
    pub fn read_or_default(path: &Path) -> Result<Self, ConfigError> {
        match Self::read(path) {
            Err(ConfigError::Read { source, .. }) if source.kind() == ErrorKind::NotFound => {
                Ok(Self::default())
            }
            result => result,
        }
    }

    /// Write the config, keeping the comments and the order of an existing file.
    ///
    /// Settings that are neither in the file nor changed are left out, so that
    /// they follow the defaults of later versions.
    pub fn write(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let failed = |source| ConfigError::Write {
            path: path.into(),
            source,
        };

        let mut document = match fs::read_to_string(path) {
            Ok(text) => parse_document(path, &text)?,
            Err(err) if err.kind() == ErrorKind::NotFound => DocumentMut::new(),
            Err(err) => return Err(failed(err)),
        };
        let new = parse_document(path, &toml::to_string(self)?)?;
        let defaults = parse_document(path, &toml::to_string(&Self::default())?)?;
        merge(document.as_table_mut(), new.as_table(), Some(&*defaults));

        // Replace the file a symlink points to, not the symlink itself.
        let target = path.canonicalize().unwrap_or_else(|_| path.into());
        replace_file(&target, document.to_string().as_bytes()).map_err(failed)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let invalid = |key, reason: &str| {
            Err(ConfigError::Invalid {
                key,
                reason: reason.into(),
            })
        };
        let in_range = |key, value: f32, range: RangeInclusive<f32>| {
            if range.contains(&value) {
                return Ok(());
            }
            let (min, max) = range.into_inner();
            invalid(key, &format!("must be between {min} and {max}"))
        };

        in_range("game_ui_scale", self.game_ui_scale, UI_SCALE_RANGE)?;
        if let Some(scale) = self.overlay.scale {
            in_range("overlay.scale", scale, OVERLAY_SCALE_RANGE)?;
        }

        for (key, text) in [
            ("shortcut.trigger", &self.shortcut.trigger),
            ("shortcut.id", &self.shortcut.id),
            ("test_shortcut_trigger", &self.test_shortcut_trigger),
        ] {
            if text.trim().is_empty() {
                return invalid(key, "must not be empty");
            }
        }

        match &self.geometry.method {
            GeometryMethod::Command(command) if command.trim().is_empty() => {
                return invalid("geometry.method", "needs a command");
            }
            GeometryMethod::Static(area) if area.width == 0 || area.height == 0 => {
                return invalid("geometry.method", "needs a width and a height");
            }
            _ => {}
        }

        // The game and Steam start the CLI in different directories, and
        // nothing expands `~` here.
        for (key, path) in [
            ("game_layer_dir", &self.game_layer_dir),
            ("game_font", &self.game_font),
            ("ee_log", &self.ee_log),
            ("misc.prices", &self.misc.prices),
            ("misc.filtered_items", &self.misc.filtered_items),
        ] {
            if path.as_ref().is_some_and(|path| !path.is_absolute()) {
                return invalid(key, "must be an absolute path");
            }
        }

        Ok(())
    }
}

fn parse_document(path: &Path, text: &str) -> Result<DocumentMut, ConfigError> {
    text.parse()
        .map_err(|err: toml_edit::TomlError| ConfigError::Parse {
            path: path.into(),
            message: err.to_string(),
        })
}

/// Make `old` hold the values of `new` while leaving unchanged ones as written.
fn merge(old: &mut dyn TableLike, new: &dyn TableLike, defaults: Option<&dyn TableLike>) {
    let removed: Vec<String> = old
        .iter()
        .filter(|(key, _)| !new.contains_key(key))
        .map(|(key, _)| key.to_string())
        .collect();
    for key in removed {
        old.remove(&key);
    }

    for (key, new) in new.iter() {
        let default = defaults.and_then(|defaults| defaults.get(key));
        match (old.get_mut(key), new) {
            (None, Item::Value(new)) => {
                if !default
                    .and_then(Item::as_value)
                    .is_some_and(|default| same_value(default, new))
                {
                    old.insert(key, Item::Value(new.clone()));
                }
            }
            (Some(Item::Value(old)), Item::Value(new)) => {
                if !same_value(old, new) {
                    let mut new = new.clone();
                    // Keeps a comment at the end of the line.
                    *new.decor_mut() = old.decor().clone();
                    *old = new;
                }
            }
            (Some(old), Item::Value(new)) => *old = Item::Value(new.clone()),
            (old_item, new) => {
                let Some(new) = new.as_table_like() else {
                    continue;
                };
                let defaults = default.and_then(Item::as_table_like);
                if let Some(old) = old_item.and_then(Item::as_table_like_mut) {
                    merge(old, new, defaults);
                    continue;
                }
                let mut table = Table::new();
                merge(&mut table, new, defaults);
                if !table.is_empty() {
                    old.insert(key, Item::Table(table));
                }
            }
        }
    }
}

/// Whether two values mean the same, however they are written.
fn same_value(a: &Value, b: &Value) -> bool {
    let number = |value: &Value| {
        value
            .as_float()
            .or_else(|| value.as_integer().map(|value| value as f64))
    };
    match (a, b) {
        (Value::String(a), Value::String(b)) => a.value() == b.value(),
        (Value::Boolean(a), Value::Boolean(b)) => a.value() == b.value(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same_value(a, b))
        }
        _ => number(a).is_some() && number(a) == number(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, toml::de::Error> {
        toml::from_str(text)
    }

    fn customized() -> Config {
        Config {
            game_ui_scale: 0.8,
            game_shortcut: GameShortcut::None,
            game_color_space: GameColorSpace::Hdr10,
            test_shortcut_trigger: "Ctrl+F8".into(),
            game_layer_dir: Some("/opt/wffp/vulkan".into()),
            game_font: Some("/fonts/two words.ttf".into()),
            ee_log: Some("/games/EE.log".into()),
            shortcut: ShortcutConfig {
                trigger: "Ctrl+Home".into(),
                id: "custom".into(),
                method: ShortcutMethod::X11,
            },
            overlay: OverlayConfig {
                method: OverlayMethod::Wayland,
                anchor: OverlayAnchor::BottomRight,
                margin: [1, -2, 3, 4],
                scale_margin: false,
                scale: Some(1.25),
                theme: Some(DefaultThemes::DarkLotus),
            },
            geometry: GeometryConfig {
                method: GeometryMethod::Command("slurp -f '%x,%y,%w,%h'".into()),
            },
            misc: MiscConfig {
                detection_method: DetectionMethod::Default(DefaultThemes::ZephyrHarrier),
                prices: Some("/data/prices.json".into()),
                filtered_items: Some("/data/items.json".into()),
            },
        }
    }

    #[test]
    fn partial_files_use_defaults_for_the_rest() {
        assert_eq!(parse("").unwrap(), Config::default());
        let config = parse("[overlay]\nanchor = \"bottom-left\"\ntheme = \"legacy\"").unwrap();
        let mut expected = Config::default();
        expected.overlay.anchor = OverlayAnchor::BottomLeft;
        expected.overlay.theme = Some(DefaultThemes::Legacy);
        assert_eq!(config, expected);
    }

    #[test]
    fn every_setting_survives_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new directory/config.toml");
        for config in [Config::default(), customized()] {
            config.write(&path).unwrap();
            assert_eq!(Config::read(&path).unwrap(), config);
        }
    }

    #[cfg(feature = "clap")]
    #[test]
    fn files_and_options_spell_values_the_same() {
        use clap::ValueEnum;

        fn check<T: ValueEnum + Serialize>() {
            for value in T::value_variants() {
                let option = value.to_possible_value().unwrap();
                let file = toml::Value::try_from(value).unwrap();
                assert_eq!(file.as_str(), Some(option.get_name()));
            }
        }
        check::<ShortcutMethod>();
        check::<GameShortcut>();
        check::<GameColorSpace>();
        check::<OverlayMethod>();
        check::<DetectionMethod>();
        check::<GeometryMethod>();
        check::<DefaultThemes>();
        assert_eq!(DefaultThemes::ALL, DefaultThemes::value_variants());
    }

    #[test]
    fn untagged_methods_are_distinguished() {
        let method = |value: &str| {
            parse(&format!("geometry.method = {value}"))
                .unwrap()
                .geometry
                .method
        };
        assert_eq!(method("\"hyprland\""), GeometryMethod::Hyprland);
        assert_eq!(
            method("[1, 2, 3, 4]"),
            GeometryMethod::Static([1, 2, 3, 4].into())
        );
        assert_eq!(
            method("\"hyprland-area --all\""),
            GeometryMethod::Command("hyprland-area --all".into())
        );
    }

    #[test]
    fn custom_detection_themes_survive_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[misc.detection_method]\nname = \"Mine\"\nprimary = \"#0a0b0c\"\nsecondary = \"#ff0800\"\n",
        )
        .unwrap();
        let config = Config::read(&path).unwrap();
        assert!(matches!(
            &config.misc.detection_method,
            DetectionMethod::Custom(theme) if theme.name == "Mine"
        ));
        config.write(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"#0a0b0c\"") && text.contains("\"#ff0800\""));
        assert_eq!(Config::read(&path).unwrap(), config);
    }

    #[test]
    fn mistakes_are_reported_instead_of_ignored() {
        for (text, expected) in [
            ("overlay.anchr = \"center\"", "anchr"),
            ("overlay.anchor = \"middle\"", "middle"),
            ("game_ui_scale = 4", "game_ui_scale"),
            ("game_ui_scale = nan", "game_ui_scale"),
            ("overlay.scale = 0", "overlay.scale"),
            ("shortcut.trigger = \" \"", "shortcut.trigger"),
            ("geometry.method = \"\"", "geometry.method"),
            ("geometry.method = [0, 0, 0, 1080]", "geometry.method"),
            ("ee_log = \"~/EE.log\"", "ee_log"),
            ("not toml", "line 1"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, text).unwrap();
            let error = Config::read(&path).unwrap_err().to_string();
            assert!(
                error.contains(expected) && error.contains("config.toml"),
                "{text}: {error}"
            );
        }
    }

    #[test]
    fn only_the_default_file_may_be_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(Config::read_or_default(&path).unwrap(), Config::default());
        assert!(Config::read(&path).is_err());
        assert!(!path.exists());
        // Any other failure must not look like an empty config.
        assert!(Config::read_or_default(dir.path()).is_err());
    }

    #[test]
    fn writing_keeps_comments_order_and_unchanged_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "# My setup\n\
             game_ui_scale = 0.80 # smaller HUD\n\
             \n\
             # Bottom of the screen\n\
             [overlay]\n\
             theme = 'legacy' # readable\n\
             scale = 1.5\n\
             anchor = \"bottom-center\" # was top\n",
        )
        .unwrap();
        let mut config = Config::read(&path).unwrap();
        config.overlay.anchor = OverlayAnchor::Center;
        config.overlay.scale = None;
        config.write(&path).unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# My setup\n"), "{text}");
        assert!(
            text.contains(
                "# Bottom of the screen\n[overlay]\n\
                 theme = 'legacy' # readable\n\
                 anchor = \"center\" # was top\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("game_ui_scale = 0.80 # smaller HUD\n"),
            "{text}"
        );
        // Nobody asked for these to be pinned to today's defaults.
        assert!(!text.contains("margin") && !text.contains("[shortcut]"));
        assert!(!text.contains("scale = 1.5"), "{text}");
        assert_eq!(Config::read(&path).unwrap(), config);
    }

    #[test]
    fn every_way_to_write_a_table_can_be_updated() {
        for text in [
            "overlay.anchor = \"center\"\nmisc.detection_method = \"overlay\"\n",
            "overlay = { anchor = \"center\" }\nmisc = { detection_method = \"overlay\" }\n",
            "[overlay]\nanchor = \"center\"\n[misc]\ndetection_method = \"overlay\"\n",
            "geometry.method = [1, 2, 3, 4]\nmisc.detection_method = { name = \"a\", primary = \"#010203\", secondary = \"#010203\" }\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            fs::write(&path, text).unwrap();
            let mut custom_theme = customized();
            custom_theme.misc.detection_method =
                parse("misc.detection_method = { name = \"b\", primary = \"#0a0b0c\", secondary = \"#0a0b0c\" }")
                    .unwrap()
                    .misc
                    .detection_method;
            for config in [customized(), custom_theme, Config::default()] {
                config.write(&path).unwrap();
                assert_eq!(Config::read(&path).unwrap(), config);
            }
        }
    }

    #[test]
    fn invalid_configs_and_broken_files_are_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "half written =").unwrap();
        assert!(Config::default().write(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "half written =");

        fs::write(&path, "game_ui_scale = 2.0\n").unwrap();
        let config = Config {
            game_ui_scale: 9.0,
            ..Config::default()
        };
        assert!(config.write(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "game_ui_scale = 2.0\n");
    }

    #[cfg(unix)]
    #[test]
    fn writing_through_a_symlink_keeps_the_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("dotfiles.toml");
        let link = dir.path().join("config.toml");
        fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        customized().write(&link).unwrap();
        assert!(link.is_symlink());
        assert_eq!(Config::read(&target).unwrap(), customized());
    }
}
