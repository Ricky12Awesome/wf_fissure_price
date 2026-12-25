use std::path::PathBuf;

use lib::theme::{DefaultThemes, Theme};
use overlay::backend::OverlayMethod;
use overlay::{OverlayAnchor, OverlayMargin};
use serde::{Deserialize, Serialize};

use crate::geometry::{Geometry, GeometryMethod};

#[derive(Default, Debug, Clone, Copy, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum ArgShortcutMethod {
    #[default]
    Portal,
    X11,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::ValueEnum))]
pub enum ArgOverlayMethod {
    /// In-process Vulkan overlay, launched with wffp-hud COMMAND
    Game,
    Wayland,
    X11,
    #[default]
    Auto,
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub enum ArgDetectionMethod {
    // Auto,
    #[default]
    Overlay,
    #[serde(untagged)]
    Default(DefaultThemes),
    #[serde(untagged)]
    Custom(Theme),
}

#[cfg(feature = "clap")]
impl clap::ValueEnum for ArgDetectionMethod {
    fn value_variants<'a>() -> &'a [Self] {
        &[
            // Self::Auto,
            Self::Overlay,
            Self::Default(DefaultThemes::Baruuk),
            Self::Default(DefaultThemes::Conquera),
            Self::Default(DefaultThemes::Corpus),
            Self::Default(DefaultThemes::DarkLotus),
            Self::Default(DefaultThemes::Deadlock),
            Self::Default(DefaultThemes::Equinox),
            Self::Default(DefaultThemes::Fortuna),
            Self::Default(DefaultThemes::Grineer),
            Self::Default(DefaultThemes::HighContrast),
            Self::Default(DefaultThemes::Legacy),
            Self::Default(DefaultThemes::Lotus),
            Self::Default(DefaultThemes::LunarRenewal),
            Self::Default(DefaultThemes::Nidus),
            Self::Default(DefaultThemes::Orokin),
            Self::Default(DefaultThemes::Pom2),
            Self::Default(DefaultThemes::Stalker),
            Self::Default(DefaultThemes::Tenno),
            Self::Default(DefaultThemes::Vitruvian),
            Self::Default(DefaultThemes::ZephyrHarrier),
        ]
    }

    fn to_possible_value(&self) -> Option<clap::builder::PossibleValue> {
        match self {
            // ArgDetectionMethod::Auto => Some(clap::builder::PossibleValue::new("auto")),
            ArgDetectionMethod::Overlay => Some(clap::builder::PossibleValue::new("overlay")),
            ArgDetectionMethod::Default(theme) => theme.to_possible_value(),
            _ => None,
        }
    }
}

impl From<ArgOverlayMethod> for OverlayMethod {
    fn from(value: ArgOverlayMethod) -> Self {
        match value {
            ArgOverlayMethod::Game => OverlayMethod::Game,
            ArgOverlayMethod::Wayland => OverlayMethod::Wayland,
            ArgOverlayMethod::X11 => OverlayMethod::X11,
            ArgOverlayMethod::Auto => OverlayMethod::Auto,
        }
    }
}

#[cfg(feature = "clap")]
pub const STYLE: clap::builder::Styles = clap::builder::Styles::styled()
    .usage(
        anstyle::Style::new()
            .bold()
            .underline()
            .fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightBlue))),
    )
    .header(
        anstyle::Style::new()
            .bold()
            .underline()
            .fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightBlue))),
    )
    .literal(
        anstyle::Style::new().fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightCyan))),
    )
    .invalid(
        anstyle::Style::new()
            .bold()
            .fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightRed))),
    )
    .error(
        anstyle::Style::new()
            .bold()
            .fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightRed))),
    )
    .valid(
        anstyle::Style::new()
            .bold()
            .underline()
            .fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightCyan))),
    )
    .placeholder(
        anstyle::Style::new().fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::White))),
    );

#[derive(Default, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::Parser))]
pub struct ArgShortcut {
    #[cfg_attr(
        feature = "clap",
        clap(
            long = "shortcut-trigger",
            short = 'S',
            visible_alias = "st",
            group = "shortcut_group",
            default_value = "Home"
        )
    )]
    /// Shortcut to listen too, this might be ignored on wayland environments
    ///
    /// depending on how GlobalShortcuts is implemented
    pub trigger: String,

    #[cfg_attr(
        feature = "clap",
        clap(
            long = "shortcut-id",
            visible_alias = "id2",
            group = "shortcut_group",
            default_value = "wf_fissure_price_activate"
        )
    )]
    /// Shortcut action ID (separate from the portal application ID)
    pub id: String,

    #[cfg_attr(
        feature = "clap",
        clap(
            long = "shortcut-method",
            visible_alias = "sm",
            group = "shortcut_group",
            default_value = "portal"
        )
    )]
    /// Shortcut method to use
    ///
    /// portal uses global shortcuts protocol
    ///
    /// x11 works in xwayland mode (does not work in gamescope)
    pub method: ArgShortcutMethod,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::Parser))]
pub struct ArgOverlay {
    #[cfg_attr(
        feature = "clap",
        clap(
            long = "overlay-method",
            short = 'o',
            visible_alias = "om",
            group = "overlay_group",
            id = "OVERLAY_METHOD",
            default_value = "auto"
        )
    )]
    // #[serde(skip)]
    /// Overlay method to use, auto depends on XDG_SESSION_TYPE
    ///
    /// game hooks Vulkan (including DXVK/VKD3D); wayland uses a separate surface
    pub method: ArgOverlayMethod,

    // #[cfg_attr(feature = "clap", clap(skip))]
    // pub method: Option<OverlayMethod>,
    #[cfg_attr(
        feature = "clap",
        clap(
            long = "overlay-anchor",
            visible_alias = "oa",
            group = "overlay_group",
            default_value = "top-center"
        )
    )]
    /// Where overlay is anchored to the screen
    /// since global positioning isn't in wayland
    pub anchor: OverlayAnchor,

    #[cfg_attr(feature = "clap", clap(skip))]
    #[serde(default)]
    pub margin: OverlayMargin,

    #[cfg_attr(
        feature = "clap",
        clap(
            long = "overlay-margin",
            short = 'm',
            group = "overlay_group",
            default_values_t = [lib::util::PIXEL_MARGIN_TOP as i32, 0, 0, 0],
            num_args = 1,
            value_delimiter = ','
        )
    )]
    #[serde(skip)]
    /// Overlay margin from anchor
    ///
    /// if --overlay-scale-margin is set, values need to be based on 1080p pixel values
    ///
    /// [format: top,right,bottom,left]
    margin_arg: Vec<i32>,

    #[cfg_attr(
        feature = "clap",
        clap(
            long = "overlay-scale-margin",
            visible_alias = "osm",
            group = "overlay_group",
            default_value = "true"
        )
    )]
    /// if true, will scale margin values,
    ///
    /// margin values will need to be based on 1080p pixel values
    ///
    /// [default: true]
    pub scale_margin: bool,

    #[cfg_attr(
        feature = "clap",
        clap(long = "overlay-scale", visible_aliases = ["os", "scale"], group = "overlay_group")
    )]
    /// Overrides scaling the overlay would use
    ///
    /// [default: height / 1080]
    pub scale: Option<f32>,

    #[cfg_attr(
        feature = "clap",
        clap(
            long = "overlay-theme",
            short = 't',
            visible_alias = "ot",
            group = "overlay_group"
        )
    )]
    /// If set, will override the theme the overlay uses
    pub theme: Option<DefaultThemes>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::Parser))]
pub struct ArgGeometry {
    #[cfg_attr(
        feature = "clap",
        clap(
            long = "geometry-method",
            short = 'G',
            visible_alias = "gm",
            id = "GEOMETRY_METHOD",
            group = "geometry_group",
            default_value = "auto",
            conflicts_with_all = ["geometry_command", "geometry"]
        )
    )]
    /// Overrides geometry method
    ///
    /// [conflicts: --geometry-command, --geometry-static]
    pub method: GeometryMethod,

    #[cfg_attr(
        feature = "clap",
        clap(
            long,
            visible_alias = "gc",
            group = "geometry_group",
            conflicts_with_all = ["GEOMETRY_METHOD", "geometry"]
        )
    )]
    #[serde(skip)]
    /// Override geometry method to always run this command
    ///
    /// command must output in this format
    ///
    /// [format: x,y,width,height]
    ///
    /// [conflicts: --geometry, --geometry-static]
    geometry_command: Option<String>,

    #[cfg_attr(
        feature = "clap",
        clap(
            long,
            short = 'g',
            visible_alias = "goe",
            group = "geometry_group",
            num_args = 1,
            value_delimiter = ',',
            conflicts_with_all = ["GEOMETRY_METHOD", "geometry_command"]
        )
    )]
    #[serde(skip)]
    /// Override geometry method to always be specified value
    ///
    /// [format: x,y,width,height]
    ///
    /// [conflicts: --geometry, --geometry-command]
    geometry: Option<Vec<u32>>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::Parser))]
pub struct ArgMisc {
    #[cfg_attr(feature = "clap", clap(long, short = 'd', default_value = "overlay"))]
    /// auto: use colors found in the image,
    /// should be used in HDR mode since HDR messes with colors
    ///
    /// overlay: use --overlay-theme
    pub detection_method: ArgDetectionMethod,

    #[cfg_attr(feature = "clap", clap(long, short = 'p'))]
    /// Path to prices file
    ///
    /// https://api.warframestat.us/wfinfo/prices
    pub prices: Option<PathBuf>,

    #[cfg_attr(feature = "clap", clap(long, short = 'f', visible_alias = "fi"))]
    /// Path to filtered items file
    ///
    /// https://api.warframestat.us/wfinfo/filtered_items
    pub filtered_items: Option<PathBuf>,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "clap", derive(clap::Parser))]
#[cfg_attr(feature = "clap", clap(author, version, about, long_about = None))]
#[cfg_attr(feature = "clap", command(styles = STYLE))]
#[cfg_attr(feature = "clap", command(group(clap::ArgGroup::new("overlay_group").multiple(true))))]
#[cfg_attr(feature = "clap", command(group(clap::ArgGroup::new("shortcut_group").multiple(true))))]
#[cfg_attr(feature = "clap", command(group(clap::ArgGroup::new("geometry_group").multiple(true))))]
pub struct Args {
    #[cfg_attr(feature = "clap", clap(long, short = 'v'))]
    #[serde(skip)]
    /// Enable verbose logging
    pub verbose: bool,

    #[cfg_attr(feature = "clap", clap(long, value_name = "FILE"))]
    #[serde(skip)]
    /// Write logs to FILE
    pub log: Option<PathBuf>,

    #[cfg_attr(feature = "clap", clap(long, value_name = "DIR"))]
    #[serde(skip)]
    /// Collect everything needed to find out why rewards were not detected
    ///
    /// Implies --verbose and writes the log to DIR/wffp.log unless --log is set.
    /// The game HUD also saves pictures of the parts of the screen it read: the title,
    /// including your squad's avatars next to it, and the reward names.
    pub debug_dir: Option<PathBuf>,

    #[cfg_attr(feature = "clap", clap(long, default_value = "1", value_parser = parse_ui_scale))]
    /// Warframe UI scale multiplier, independent of render resolution and desktop scaling
    pub game_ui_scale: f32,

    #[cfg_attr(feature = "clap", clap(long, default_value = "auto", value_parser = ["auto", "x11", "portal", "none"]))]
    /// In-game shortcut source: X11/Xwayland key polling or native Wayland portal
    pub game_shortcut: String,

    #[cfg_attr(
        feature = "clap",
        clap(
            long,
            default_value = "auto",
            value_parser = ["auto", "srgb", "hdr10", "scrgb"]
        )
    )]
    /// Encoding of pass-through Vulkan swapchains
    ///
    /// Auto infers common Wine/Wayland formats. An explicit value overrides that
    /// inference for PASS_THROUGH_EXT without changing labelled swapchains.
    pub game_color_space: String,

    #[cfg_attr(feature = "clap", clap(long, default_value = "F8"))]
    /// Shortcut to toggle the theme/header OCR test overlay in game mode
    pub test_shortcut_trigger: String,

    #[cfg_attr(feature = "clap", clap(long))]
    /// Directory containing VkLayer_wffp.json (otherwise locate the installed layer)
    pub game_layer_dir: Option<PathBuf>,

    #[cfg_attr(feature = "clap", clap(long))]
    /// TrueType/OpenType font for the in-game HUD
    pub game_font: Option<PathBuf>,

    #[cfg_attr(feature = "clap", clap(long, value_name = "FILE"))]
    /// Path to Warframe's EE.log, watched to capture rewards automatically
    ///
    /// [default: found through STEAM_COMPAT_DATA_PATH, otherwise Steam's default library]
    pub ee_log: Option<PathBuf>,

    #[cfg_attr(feature = "clap", clap(trailing_var_arg = true))]
    #[serde(skip)]
    /// Game command and arguments (optionally after --), required by --overlay-method game
    pub command: Vec<std::ffi::OsString>,

    #[cfg_attr(feature = "clap", command(flatten))]
    pub shortcut: ArgShortcut,

    #[cfg_attr(feature = "clap", command(flatten))]
    pub overlay: ArgOverlay,

    #[cfg_attr(feature = "clap", command(flatten))]
    pub geometry: ArgGeometry,

    #[cfg_attr(feature = "clap", command(flatten))]
    pub misc: ArgMisc,

    #[cfg_attr(feature = "clap", clap(long, short = 'n', default_value = "false"))]
    #[serde(skip)]
    /// Activates immanently skipping the need for a shortcut
    ///
    /// [default: false]
    pub now: bool,

    #[cfg_attr(feature = "clap", clap(long, short = 'i'))]
    /// Path to an image to be used like a screenshot of the rewards screen
    ///
    /// this ignores geometry options
    ///
    /// [requires: --now]
    #[serde(skip)]
    pub image: Option<PathBuf>,

    #[cfg_attr(feature = "clap", clap(long, short = 'O', visible_alias = "out"))]
    /// If set, instead of showing overlay on screen, save it as image
    ///
    /// ignores some overlay options
    #[serde(skip)]
    pub output: Option<PathBuf>,
}

#[cfg(feature = "clap")]
impl Args {
    pub fn error(error: clap::error::ErrorKind, message: impl std::fmt::Display) -> ! {
        use clap::CommandFactory;

        Self::command().error(error, message).exit()
    }

    pub fn parse() -> Self {
        let mut slf = <Self as clap::Parser>::parse();

        let style = STYLE.get_error();
        let e = style.render();
        let r = style.render_reset();

        if slf.overlay.margin_arg.len() > 4 {
            Self::error(
                clap::error::ErrorKind::TooManyValues,
                format!(
                    "`{e}--overlay-margin{r}` can have at most '{e}4{r}' values, got '{e}{}{r}'",
                    slf.overlay.margin_arg.len()
                ),
            );
        }

        if let Some(geometry_static) = &slf.geometry.geometry
            && geometry_static.len() != 4
        {
            Self::error(
                clap::error::ErrorKind::TooManyValues,
                format!(
                    "'{e}--geometry_static{r}' must be exactly '{e}4{r}' values, got '{e}{}{r}'",
                    geometry_static.len()
                ),
            );
        }

        slf.geometry.method = slf.get_geometry_method();
        slf.overlay.margin = slf.get_overlay_margin();

        if let Some(dir) = &slf.debug_dir {
            if let Err(error) = std::fs::create_dir_all(dir) {
                Self::error(
                    clap::error::ErrorKind::Io,
                    format!(
                        "could not create debug directory {}: {error}",
                        dir.display()
                    ),
                );
            }
            slf.verbose = true;
            slf.log.get_or_insert_with(|| dir.join("wffp.log"));
        }

        slf
    }
}

impl Args {
    fn get_overlay_margin(&self) -> OverlayMargin {
        OverlayMargin {
            top: self.overlay.margin_arg.first().copied().unwrap_or_default(),
            right: self.overlay.margin_arg.get(1).copied().unwrap_or_default(),
            bottom: self.overlay.margin_arg.get(2).copied().unwrap_or_default(),
            left: self.overlay.margin_arg.get(3).copied().unwrap_or_default(),
        }
    }

    fn get_geometry_method(&self) -> GeometryMethod {
        match (&self.geometry.geometry, &self.geometry.geometry_command) {
            (Some(geometry_static), _) => GeometryMethod::Static(Geometry {
                x: geometry_static[0],
                y: geometry_static[1],
                width: geometry_static[2],
                height: geometry_static[3],
            }),
            (_, Some(geometry_command)) => GeometryMethod::Command(geometry_command.clone()),
            _ => self.geometry.method.clone(),
        }
    }
}

#[cfg(feature = "clap")]
fn parse_ui_scale(value: &str) -> Result<f32, String> {
    let scale: f32 = value.parse().map_err(|_| "expected a scale number")?;
    if scale.is_finite() && (0.5..=3.0).contains(&scale) {
        Ok(scale)
    } else {
        Err("UI scale must be between 0.5 and 3.0".into())
    }
}

#[cfg(all(test, feature = "clap"))]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn test_shortcut_is_configurable_before_the_game_command() {
        assert_eq!(
            Args::try_parse_from(["wffp-cli"])
                .unwrap()
                .test_shortcut_trigger,
            "F8"
        );
        let args = Args::try_parse_from([
            "wffp-cli",
            "--test-shortcut-trigger",
            "Ctrl+F8",
            "--",
            "game",
            "--test-shortcut-trigger",
            "F9",
        ])
        .unwrap();
        assert_eq!(args.test_shortcut_trigger, "Ctrl+F8");
        assert_eq!(
            args.command,
            ["game", "--test-shortcut-trigger", "F9"].map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn debug_directory_belongs_to_the_hud_not_the_game() {
        let args = Args::try_parse_from(["wffp-cli", "--debug-dir", "a b", "game", "--debug-dir"])
            .unwrap();
        assert_eq!(args.debug_dir, Some(PathBuf::from("a b")));
        assert_eq!(
            args.command,
            ["game", "--debug-dir"].map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn game_color_space_accepts_supported_encodings_and_defaults_to_auto() {
        assert_eq!(
            Args::try_parse_from(["wffp-cli"]).unwrap().game_color_space,
            "auto"
        );

        for encoding in ["auto", "srgb", "hdr10", "scrgb"] {
            let args = Args::try_parse_from(["wffp-cli", "--game-color-space", encoding]).unwrap();
            assert_eq!(args.game_color_space, encoding);
        }
    }

    #[test]
    fn game_color_space_rejects_unsupported_encoding() {
        assert!(Args::try_parse_from(["wffp-cli", "--game-color-space", "display-p3"]).is_err());
    }

    #[test]
    fn game_color_space_does_not_consume_game_arguments() {
        let args = Args::try_parse_from([
            "wffp-cli",
            "--game-color-space",
            "hdr10",
            "game",
            "--game-color-space",
            "srgb",
        ])
        .unwrap();

        assert_eq!(args.game_color_space, "hdr10");
        assert_eq!(
            args.command,
            ["game", "--game-color-space", "srgb"].map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn hud_options_stop_at_game_command() {
        let game_args = [
            "game with spaces",
            "--game-shortcut",
            "none",
            "--help",
            "--",
            "",
            "two words",
            "literal* glob",
        ];
        for separator in [false, true] {
            let mut argv = vec![
                "wffp-cli",
                "--overlay-method",
                "game",
                "--game-shortcut",
                "portal",
                "--game-ui-scale=0.8",
            ];
            if separator {
                argv.push("--");
            }
            argv.extend(game_args);
            let args = Args::try_parse_from(argv).unwrap();
            assert!(matches!(args.overlay.method, ArgOverlayMethod::Game));
            assert_eq!(args.game_shortcut, "portal");
            assert_eq!(args.game_ui_scale, 0.8);
            assert_eq!(args.command, game_args.map(std::ffi::OsString::from));
        }
    }

    #[test]
    fn invalid_hud_options_are_not_treated_as_game_commands() {
        for options in [
            vec!["--unknown-hud-option", "game"],
            vec!["--game-shortcut"],
            vec!["--game-shortcut", "invalid", "game"],
        ] {
            let mut argv = vec!["wffp-cli", "--overlay-method", "game"];
            argv.extend(options);
            assert!(Args::try_parse_from(argv).is_err());
        }
        let help = Args::try_parse_from(["wffp-cli", "--overlay-method", "game", "--help"])
            .err()
            .unwrap();
        assert_eq!(help.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn logging_options_stop_at_game_command() {
        let args = Args::try_parse_from([
            "wffp-cli",
            "--verbose",
            "--log",
            "/tmp/wfpp.log",
            "--overlay-method",
            "game",
            "--",
            "game",
            "--verbose",
            "--log",
            "game.log",
        ])
        .unwrap();

        assert!(args.verbose);
        assert_eq!(args.log, Some(PathBuf::from("/tmp/wfpp.log")));
        assert_eq!(
            args.command,
            ["game", "--verbose", "--log", "game.log",].map(std::ffi::OsString::from)
        );
    }

    #[test]
    fn logging_options_reject_missing_values_and_unknown_flags() {
        for argv in [
            vec!["wffp-cli", "--overlay-method", "game", "--log"],
            vec![
                "wffp-cli",
                "--overlay-method",
                "game",
                "--unknown-logging-flag",
            ],
        ] {
            assert!(Args::try_parse_from(argv).is_err());
        }
    }
}
