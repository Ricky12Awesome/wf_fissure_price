//! What the window shows for each part of the config.
//!
//! Settings that few people need are left out, and listed in the README: they
//! can be set in the file, which keeps them.

use bin::{PORTAL_APP_ID, theme_test_id};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::component::setting::{
    AnySettingField, SettingField, SettingGroup, SettingItem, SettingPage,
};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, ThemeStyled as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Axis, SharedString, Window, div};
use lib::config::{
    Config, GameColorSpace, GameShortcut, Geometry, GeometryMethod, OVERLAY_SCALE_RANGE,
    OverlayAnchor, OverlayConfig, ShortcutMethod, UI_SCALE_RANGE,
};
use lib::last_seen::GameDisplay;

use crate::fields::{choice, number, path, shortest, text, toggle};
use crate::shortcut::{global_name, shortcut};
use crate::store::{ConfigStore, config, edit};
use crate::{preview, themes};

/// Pages have a single group each: groups are listed in the sidebar as well,
/// and there aren't enough settings for that to help. See [`heading`].
pub fn pages(store: &ConfigStore) -> Vec<SettingPage> {
    [
        ("Appearance", IconName::Palette, appearance(store)),
        ("Position", IconName::Move, placement(store)),
        ("Shortcuts", IconName::Keyboard, shortcuts(store)),
        ("Detection", IconName::ScanText, detection(store)),
    ]
    .map(|(title, icon, group)| SettingPage::new(title).icon(icon).group(group))
    .into()
}

/// Starts another part of a group.
fn heading(title: &'static str, description: &'static str) -> SettingItem {
    SettingItem::render(move |_, _, cx| {
        v_flex()
            .pt_4()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(div().font_medium().child(title))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(description),
            )
    })
    .id(title)
}

/// `key` is the setting's name in the file. If its value can't be saved, the
/// reason is shown next to the field.
fn item(
    store: &ConfigStore,
    key: &'static str,
    title: &'static str,
    description: impl Into<SharedString>,
    field: impl AnySettingField + 'static,
) -> SettingItem {
    let item = SettingItem::new(title, field).id(key);
    match store.rejection(key) {
        Some(reason) => item.description(format!("Not saved: {reason}")),
        None => item.description(description.into()),
    }
}

fn appearance(store: &ConfigStore) -> SettingGroup {
    SettingGroup::new()
        .item(SettingItem::render(|_, window, cx| preview::appearance(window, cx)).id("preview"))
        .item(
            SettingItem::new("Card colors", themes::card_colors())
                .id("overlay.theme")
                .layout(Axis::Vertical),
        )
        .item(
            item(
                store,
                "game_font",
                "Font",
                "A TrueType or OpenType file",
                path(
                    "Font",
                    |config| &config.game_font,
                    |config, path| config.game_font = path,
                ),
            )
            .layout(Axis::Vertical),
        )
}

fn placement(store: &ConfigStore) -> SettingGroup {
    let config = &store.config().overlay;
    let mut group = SettingGroup::new()
        .item(SettingItem::render(|_, window, cx| preview::placement(window, cx)).id("preview"))
        .item(item(
            store,
            "overlay.anchor",
            "Anchor",
            "The part of the screen that the cards stay at",
            anchor(),
        ))
        .items(distances(config))
        .item(item(
            store,
            "overlay.automatic_scale",
            "Automatic size",
            "Follows the resolution and Warframe’s UI scale",
            toggle(
                |config| config.overlay.scale.is_none(),
                |config, automatic| {
                    let current = config.game_ui_scale;
                    config.overlay.scale = (!automatic).then_some(current);
                },
            ),
        ));
    if config.scale.is_some() {
        let (min, max) = OVERLAY_SCALE_RANGE.into_inner();
        group = group.item(item(
            store,
            "overlay.scale",
            "Card scale",
            "1 is the regular size at 1080p",
            number(
                "Card scale",
                shortest(min)..=shortest(max),
                0.1,
                |config| config.overlay.scale.map_or(1.0, shortest),
                |config, value| {
                    if let Some(scale) = &mut config.overlay.scale {
                        *scale = value as f32;
                    }
                },
            ),
        ));
    }
    let (min, max) = UI_SCALE_RANGE.into_inner();
    group.item(item(
        store,
        "game_ui_scale",
        "Warframe UI scale",
        "As set in Warframe’s options, where 1 is 100%",
        number(
            "Warframe UI scale",
            shortest(min)..=shortest(max),
            0.05,
            |config| shortest(config.game_ui_scale),
            |config, scale| config.game_ui_scale = scale as f32,
        ),
    ))
}

const ANCHORS: [[OverlayAnchor; 3]; 3] = [
    [
        OverlayAnchor::TopLeft,
        OverlayAnchor::TopCenter,
        OverlayAnchor::TopRight,
    ],
    [
        OverlayAnchor::CenterLeft,
        OverlayAnchor::Center,
        OverlayAnchor::CenterRight,
    ],
    [
        OverlayAnchor::BottomLeft,
        OverlayAnchor::BottomCenter,
        OverlayAnchor::BottomRight,
    ],
];

/// The row and column in [`ANCHORS`].
fn cell(anchor: OverlayAnchor) -> (usize, usize) {
    let ix = ANCHORS
        .as_flattened()
        .iter()
        .position(|other| *other == anchor);
    let ix = ix.expect("every anchor has a cell");
    (ix / 3, ix % 3)
}

/// Keeps the distances that still apply. The others would push the cards away
/// from where they were just put.
fn move_to(overlay: &mut OverlayConfig, anchor: OverlayAnchor) {
    let (old, new) = (cell(overlay.anchor), cell(anchor));
    let [top, right, bottom, left] = &mut overlay.margin;
    if old.0 != new.0 {
        // Below Warframe's rewards rather than on top of them.
        *top = match new.0 {
            0 => OverlayConfig::default().margin[0],
            _ => 0,
        };
        *bottom = 0;
    }
    if old.1 != new.1 {
        (*left, *right) = (0, 0);
    }
    overlay.anchor = anchor;
}

fn anchor() -> SettingField<SharedString> {
    let select = |anchor, cx: &mut App| edit(cx, |config| move_to(&mut config.overlay, anchor));
    let is_moved = |config: &Config| {
        let (overlay, default) = (&config.overlay, OverlayConfig::default());
        (overlay.anchor, overlay.margin) != (default.anchor, default.margin)
    };
    SettingField::render(move |options, window, cx| {
        let current = config(cx).overlay.anchor;
        let mut radio = |anchor| {
            anchor_cell(anchor, anchor == current, window, cx)
                .disabled(options.is_disabled())
                .on_change(move |_, _, _, cx| select(anchor, cx))
        };
        let rows = ANCHORS.map(|row| h_flex().gap_1().children(row.map(&mut radio)));
        RadioGroup::new("anchor")
            .aria_label("Anchor")
            .v_flex()
            .gap_1()
            .p_1()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .children(rows)
    })
    .on_reset(
        move |cx| is_moved(config(cx)),
        |_, cx| {
            edit(cx, |config| {
                let default = OverlayConfig::default();
                config.overlay.anchor = default.anchor;
                config.overlay.margin = default.margin;
            });
        },
    )
}

fn anchor_cell(anchor: OverlayAnchor, checked: bool, window: &mut Window, cx: &mut App) -> Radio {
    let (row, column) = cell(anchor);
    let ix = row * 3 + column;
    let focus = window
        .use_keyed_state(("anchor-focus", ix), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    Radio::new(("anchor", ix))
        .accessibility_label(anchor_name(anchor))
        .set_position(ix + 1, 9)
        .checked(checked)
        .track_focus(&focus)
        .w_8()
        .h_5()
        .rounded_sm()
        .cursor_pointer()
        .bg(if checked {
            cx.theme().primary
        } else {
            cx.theme().secondary
        })
        .when(!checked, |this| {
            this.hover(|style| style.bg(cx.theme().secondary_hover))
        })
        .when(
            focus.is_focused(window) && window.last_input_was_keyboard(),
            |this| this.focus_ring_style(window, cx),
        )
}

fn anchor_name(anchor: OverlayAnchor) -> &'static str {
    match anchor {
        OverlayAnchor::TopLeft => "Top left",
        OverlayAnchor::TopCenter => "Top center",
        OverlayAnchor::TopRight => "Top right",
        OverlayAnchor::CenterLeft => "Center left",
        OverlayAnchor::Center => "Center",
        OverlayAnchor::CenterRight => "Center right",
        OverlayAnchor::BottomLeft => "Bottom left",
        OverlayAnchor::BottomCenter => "Bottom center",
        OverlayAnchor::BottomRight => "Bottom right",
    }
}

/// The margins that have an effect at the current anchor.
fn distances(overlay: &OverlayConfig) -> [SettingItem; 2] {
    let (row, column) = cell(overlay.anchor);
    [
        match row {
            0 => margin::<0>("Distance from top"),
            1 => offset::<0, 2>(
                "Vertical offset",
                "Negative moves up. Desktop mode may ignore this.",
            ),
            _ => margin::<2>("Distance from bottom"),
        },
        match column {
            0 => margin::<3>("Distance from left"),
            1 => offset::<3, 1>(
                "Horizontal offset",
                "Negative moves left. Desktop mode may ignore this.",
            ),
            _ => margin::<1>("Distance from right"),
        },
    ]
}

fn margin<const SIDE: usize>(title: &'static str) -> SettingItem {
    pixels(
        title,
        "In pixels at 1080p",
        |config| config.overlay.margin[SIDE].into(),
        |config, margin| config.overlay.margin[SIDE] = margin.round() as i32,
    )
}

/// Centered cards are moved by the difference between two margins.
fn offset<const START: usize, const END: usize>(
    title: &'static str,
    description: &'static str,
) -> SettingItem {
    pixels(
        title,
        description,
        |config| {
            let margin = config.overlay.margin;
            f64::from(margin[START]) - f64::from(margin[END])
        },
        |config, offset| {
            config.overlay.margin[START] = offset.round() as i32;
            config.overlay.margin[END] = 0;
        },
    )
}

fn pixels(
    title: &'static str,
    description: &'static str,
    get: fn(&Config) -> f64,
    set: fn(&mut Config, f64),
) -> SettingItem {
    // Reset together with the anchor.
    let field = number(title, -8000.0..=8000.0, 10.0, get, set).on_reset(|_| false, |_, _| {});
    SettingItem::new(title, field)
        .id(title)
        .description(description)
}

/// How shortcuts reach WFFP.
#[derive(Clone, Copy, PartialEq)]
enum ShortcutMode {
    Automatic,
    X11,
    Wayland,
    /// Different ones for the in-game HUD and desktop mode.
    Mixed,
}

impl ShortcutMode {
    fn of(config: &Config) -> Self {
        match (config.game_shortcut, config.shortcut.method) {
            (GameShortcut::Auto, ShortcutMethod::Portal) => Self::Automatic,
            (GameShortcut::X11, ShortcutMethod::X11) => Self::X11,
            (GameShortcut::Portal, ShortcutMethod::Portal) => Self::Wayland,
            _ => Self::Mixed,
        }
    }

    fn set(self, config: &mut Config) {
        (config.game_shortcut, config.shortcut.method) = match self {
            Self::Automatic => (GameShortcut::Auto, ShortcutMethod::Portal),
            Self::X11 => (GameShortcut::X11, ShortcutMethod::X11),
            Self::Wayland => (GameShortcut::Portal, ShortcutMethod::Portal),
            Self::Mixed => return,
        };
    }

    fn name(&self) -> SharedString {
        match self {
            Self::Automatic => "Automatic".into(),
            Self::X11 => "X11".into(),
            Self::Wayland => WAYLAND.into(),
            Self::Mixed => "Set in the file".into(),
        }
    }

    fn description(self, display: Option<GameDisplay>, on_hyprland: bool) -> &'static str {
        match (self, display) {
            (Self::Automatic, None) => {
                "Uses the shortcuts below for X11 or Wayland, whichever Warframe runs on"
            }
            (Self::Automatic, Some(GameDisplay::X11)) => {
                "Uses the shortcuts below for X11 or Wayland, whichever Warframe runs on. \
                 It last ran on X11."
            }
            (Self::Automatic, Some(GameDisplay::Wayland)) => {
                "Uses the shortcuts below for X11 or Wayland, whichever Warframe runs on. \
                 It last ran on Wayland."
            }
            (Self::X11, Some(GameDisplay::Wayland)) => {
                "Doesn’t work in-game, as Warframe last ran on Wayland"
            }
            (Self::X11, _) => "Only works while Warframe runs on X11 or Xwayland",
            (Self::Wayland, _) if on_hyprland => {
                "Uses global shortcuts. Bind these names in Hyprland’s config."
            }
            (Self::Wayland, _) => {
                "Uses global shortcuts. Your desktop decides the keys, and may ignore the ones \
                 set here."
            }
            (Self::Mixed, _) => "Different for the in-game HUD and desktop mode",
        }
    }
}

fn shortcuts(store: &ConfigStore) -> SettingGroup {
    let mode = ShortcutMode::of(store.config());
    let mut modes = vec![
        ShortcutMode::Automatic,
        ShortcutMode::X11,
        ShortcutMode::Wayland,
    ];
    if mode == ShortcutMode::Mixed {
        modes.push(mode);
    }
    let group = SettingGroup::new().item(item(
        store,
        "game_shortcut",
        "Mode",
        mode.description(store.game().display, store.on_hyprland()),
        choice(
            modes,
            ShortcutMode::name,
            ShortcutMode::of,
            |config, mode| {
                mode.set(config);
            },
        ),
    ));
    match mode {
        ShortcutMode::Automatic => {
            let group = group
                .item(heading(
                    "X11",
                    "WFFP listens for these keys in-game. Desktop mode uses the ones for Wayland.",
                ))
                .items(shortcut_keys(store));
            if store.on_hyprland() {
                group
                    .item(heading(
                        WAYLAND,
                        "Bind these names in Hyprland’s config. The keys above have no effect here.",
                    ))
                    .items(shortcut_names(store).map(|(item, _)| item))
            } else {
                group.item(heading(
                    WAYLAND,
                    "WFFP asks your desktop for the keys above. If it ignores them, choose keys in \
                     its settings.",
                ))
            }
        }
        ShortcutMode::Wayland if store.on_hyprland() => group
            .items(shortcut_names(store).map(|(item, description)| item.description(description))),
        _ => group.items(shortcut_keys(store)),
    }
}

const WAYLAND: &str = "Wayland (global shortcuts)";
const CAPTURE: (&str, &str) = ("Capture rewards", "Shows the reward cards, or closes them");
const THEME_TEST: (&str, &str) = (
    "Test theme detection",
    "For Warframe’s theme menu, in-game HUD only",
);

fn shortcut_keys(store: &ConfigStore) -> [SettingItem; 2] {
    let ((capture, capture_description), (test, test_description)) = (CAPTURE, THEME_TEST);
    [
        item(
            store,
            "shortcut.trigger",
            capture,
            capture_description,
            shortcut(
                capture,
                "shortcut.trigger",
                |config| &config.shortcut.trigger,
                |config, trigger| config.shortcut.trigger = trigger,
                |config| &config.test_shortcut_trigger,
            ),
        ),
        item(
            store,
            "test_shortcut_trigger",
            test,
            test_description,
            shortcut(
                test,
                "test_shortcut_trigger",
                |config| &config.test_shortcut_trigger,
                |config, trigger| config.test_shortcut_trigger = trigger,
                |config| &config.shortcut.trigger,
            ),
        ),
    ]
}

/// What Hyprland calls the shortcuts, and what they do. It ignores the keys that
/// apps ask for.
fn shortcut_names(store: &ConfigStore) -> [(SettingItem, &'static str); 2] {
    let id = &store.config().shortcut.id;
    [(CAPTURE, id.clone()), (THEME_TEST, theme_test_id(id))].map(|((title, description), id)| {
        let name = format!("{PORTAL_APP_ID}:{id}");
        let item = SettingItem::new(title, global_name(title, name))
            .id(SharedString::from(id))
            .layout(Axis::Vertical);
        (item, description)
    })
}

fn detection(store: &ConfigStore) -> SettingGroup {
    let group = SettingGroup::new()
        .item(item(
            store,
            "misc.detection_method",
            "Warframe theme",
            themes::detection_hint(store.config(), store.game()),
            themes::warframe_theme(),
        ))
        .item(item(
            store,
            "game_color_space",
            "Color encoding",
            "Set this if colors are wrong with HDR, in-game HUD only",
            choice(
                vec![
                    GameColorSpace::Auto,
                    GameColorSpace::Srgb,
                    GameColorSpace::Hdr10,
                    GameColorSpace::Scrgb,
                ],
                |encoding| match encoding {
                    GameColorSpace::Auto => "Automatic".into(),
                    GameColorSpace::Srgb => "sRGB".into(),
                    GameColorSpace::Hdr10 => "HDR10".into(),
                    GameColorSpace::Scrgb => "scRGB".into(),
                },
                |config| config.game_color_space,
                |config, encoding| config.game_color_space = encoding,
            ),
        ))
        .item(
            item(
                store,
                "ee_log",
                "EE.log",
                "Warframe’s log, watched to capture rewards automatically",
                path(
                    "EE.log",
                    |config| &config.ee_log,
                    |config, path| config.ee_log = path,
                ),
            )
            .layout(Axis::Vertical),
        );
    window_area(store, group)
}

fn window_area(store: &ConfigStore, group: SettingGroup) -> SettingGroup {
    let area = Geometry {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let group = group.item(
        SettingItem::new(
            "Window area",
            choice(
                vec![
                    GeometryMethod::Auto,
                    GeometryMethod::Hyprland,
                    GeometryMethod::Static(area),
                    GeometryMethod::Command(String::new()),
                ],
                |method| match method {
                    GeometryMethod::Auto => "Automatic".into(),
                    GeometryMethod::Hyprland => "Hyprland".into(),
                    GeometryMethod::Sway => "Sway".into(),
                    GeometryMethod::Kde => "KDE".into(),
                    GeometryMethod::Gnome => "GNOME".into(),
                    GeometryMethod::Unknown => "Unknown".into(),
                    GeometryMethod::Static(_) => "Fixed area".into(),
                    GeometryMethod::Command(_) => "Command".into(),
                },
                |config| config.geometry.method.clone(),
                |config, method| config.geometry.method = method,
            ),
        )
        .id("geometry.method")
        .description(
            "The part of the screen to capture in desktop mode. Automatic only works on Hyprland.",
        ),
    );
    match &store.config().geometry.method {
        GeometryMethod::Static(_) => group
            .item(area_side::<0>("Left"))
            .item(area_side::<1>("Top"))
            .item(area_side::<2>("Width"))
            .item(area_side::<3>("Height")),
        GeometryMethod::Command(_) => group.item(
            item(
                store,
                "geometry.method",
                "Command",
                "Prints the area as x,y,width,height",
                text(
                    "Command",
                    |config| match &config.geometry.method {
                        GeometryMethod::Command(command) => command,
                        _ => "",
                    },
                    |config, command| {
                        let method = &mut config.geometry.method;
                        // Resetting the page clears this after the window area.
                        if !command.is_empty() || matches!(method, GeometryMethod::Command(_)) {
                            *method = GeometryMethod::Command(command);
                        }
                    },
                ),
            )
            .id("geometry.command"),
        ),
        _ => group,
    }
}

fn area_side<const SIDE: usize>(title: &'static str) -> SettingItem {
    let min = if SIDE < 2 { 0.0 } else { 1.0 };
    let field = number(
        title,
        min..=16384.0,
        1.0,
        |config| match config.geometry.method {
            GeometryMethod::Static(area) => <[u32; 4]>::from(area)[SIDE].into(),
            _ => 0.0,
        },
        |config, value| {
            if let GeometryMethod::Static(area) = &mut config.geometry.method {
                let mut sides = <[u32; 4]>::from(*area);
                sides[SIDE] = value.round() as u32;
                *area = sides.into();
            }
        },
    );
    SettingItem::new(title, field).id(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_the_cards_puts_them_where_they_are_expected() {
        let mut overlay = OverlayConfig::default();
        let below_rewards = overlay.margin[0];
        for (anchor, margin) in [
            (OverlayAnchor::TopLeft, [below_rewards, 0, 0, 0]),
            (OverlayAnchor::CenterLeft, [0; 4]),
            (OverlayAnchor::BottomRight, [0; 4]),
            (OverlayAnchor::TopRight, [below_rewards, 0, 0, 0]),
        ] {
            move_to(&mut overlay, anchor);
            assert_eq!((overlay.anchor, overlay.margin), (anchor, margin));
        }

        overlay.margin = [50, 20, 0, 0];
        move_to(&mut overlay, OverlayAnchor::BottomRight);
        assert_eq!(overlay.margin, [0, 20, 0, 0], "still 20 from the right");
        move_to(&mut overlay, OverlayAnchor::BottomLeft);
        assert_eq!(overlay.margin, [0; 4]);
    }
}
