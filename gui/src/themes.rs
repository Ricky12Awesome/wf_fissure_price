//! Warframe's theme and the colors of the cards.
//!
//! The file stores the theme of the cards and how rewards are recognized, which
//! by default is by the theme of the cards. Here they are independent of each
//! other: other colors for the cards must not stop rewards from being recognized.

use bin::hud::{CardPalette, Color};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::setting::SettingField;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, ThemeStyled as _,
    h_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, App, Div, Hsla, SharedString, Window, div, px, rgb};
use lib::config::{Config, DetectionMethod};
use lib::theme::{DefaultThemes, Theme};

use crate::game::{Game, Source};
use crate::store::{config, edit, game};

/// Warframe's own default, for previews until its theme is known.
const EXAMPLE: DefaultThemes = DefaultThemes::Vitruvian;

/// The theme used in Warframe. Never `DetectionMethod::Overlay`.
fn in_warframe(config: &Config) -> DetectionMethod {
    match &config.misc.detection_method {
        DetectionMethod::Overlay => match config.overlay.theme {
            Some(theme) => DetectionMethod::Default(theme),
            None => DetectionMethod::Auto,
        },
        method => method.clone(),
    }
}

/// The theme of the cards, if it isn't the one used in Warframe.
fn of_cards(config: &Config) -> Option<DefaultThemes> {
    match config.misc.detection_method {
        DetectionMethod::Overlay => None,
        _ => config.overlay.theme,
    }
}

fn set(config: &mut Config, in_warframe: DetectionMethod, of_cards: Option<DefaultThemes>) {
    (config.overlay.theme, config.misc.detection_method) = match (in_warframe, of_cards) {
        (DetectionMethod::Auto, None) => (None, DetectionMethod::Overlay),
        (DetectionMethod::Default(theme), None) => (Some(theme), DetectionMethod::Overlay),
        (method, theme) => (theme, method),
    };
}

/// The theme of cards without colors of their own, as far as it's known.
fn automatic(config: &Config, game: Game) -> Option<Theme> {
    match in_warframe(config) {
        DetectionMethod::Default(theme) => Some(Theme::clone(&theme)),
        DetectionMethod::Custom(theme) => Some(theme),
        DetectionMethod::Auto | DetectionMethod::Overlay => {
            game.theme.map(|(theme, _)| Theme::clone(&theme))
        }
    }
}

/// The theme to preview the cards in, and where it's from unless it was chosen.
pub fn preview(config: &Config, game: Game) -> (Theme, Option<String>) {
    if let Some(theme) = of_cards(config) {
        return (Theme::clone(&theme), None);
    }
    if in_warframe(config) != DetectionMethod::Auto
        && let Some(theme) = automatic(config, game)
    {
        return (theme, None);
    }
    let (theme, origin) = match game.theme {
        Some((theme, Source::Account)) => (theme, "as set in Warframe"),
        Some((theme, Source::Screen)) => (theme, "as last seen in Warframe"),
        None => (EXAMPLE, "until WFFP has seen your theme on a reward screen"),
    };
    let origin = format!("{}, {origin}", name(&theme));
    (Theme::clone(&theme), Some(origin))
}

/// How well detection works, or what to do if it doesn't.
pub fn detection_hint(config: &Config, game: Game) -> String {
    match (in_warframe(config), game.theme) {
        (DetectionMethod::Auto, Some((theme, source))) => {
            let origin = match source {
                Source::Account => "Set in Warframe",
                Source::Screen => "Last seen",
            };
            let name = name(&theme);
            format!("{origin}: {name}. Choose yours if that’s wrong.")
        }
        _ => "Set this if rewards aren’t recognized".into(),
    }
}

/// Every theme in its own colors.
pub fn card_colors() -> SettingField<SharedString> {
    let select = |theme, cx: &mut App| {
        edit(cx, |config| set(config, in_warframe(config), theme));
    };
    SettingField::render(move |options, window, cx| {
        let current = of_cards(config(cx));
        let automatic = automatic(config(cx), game(cx));
        let themes = || std::iter::once(None).chain(DefaultThemes::ALL.map(Some));
        let count = themes().count();
        let columns = if window.viewport_size().width < px(880.) {
            3
        } else {
            4
        };
        let tiles: Vec<_> = themes()
            .enumerate()
            .map(|(ix, theme)| {
                let colors = theme.as_deref().or(automatic.as_ref());
                let label = theme.map_or("Automatic".into(), |theme| name(&theme));
                tile(ix, label, colors, theme == current, window, cx)
                    .set_position(ix + 1, count)
                    .disabled(options.is_disabled())
                    .on_change(move |_, _, _, cx| select(theme, cx))
            })
            .collect();
        RadioGroup::new("card-colors")
            .aria_label("Card colors")
            .grid()
            .grid_cols(columns)
            .gap_2()
            .children(tiles)
    })
    .on_reset(
        |cx| of_cards(config(cx)).is_some(),
        move |_, cx| select(None, cx),
    )
}

fn tile(
    ix: usize,
    label: SharedString,
    colors: Option<&Theme>,
    checked: bool,
    window: &mut Window,
    cx: &mut App,
) -> Radio {
    let focus = window
        .use_keyed_state(("theme-focus", ix), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let (background, foreground, accent) = match colors.map(CardPalette::new) {
        Some(palette) => (
            color(palette.panel),
            color(palette.label),
            color(palette.value),
        ),
        None => {
            let theme = cx.theme();
            (theme.background, theme.foreground, theme.foreground)
        }
    };
    Radio::new(("theme", ix))
        .accessibility_label(label.clone())
        .checked(checked)
        .track_focus(&focus)
        .h_flex()
        .justify_between()
        .gap_2()
        .h_10()
        .px_3()
        .min_w_0()
        .rounded(cx.theme().radius)
        .border_2()
        .border_color(if checked {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(background)
        .text_sm()
        .text_color(foreground)
        .cursor_pointer()
        .when(
            focus.is_focused(window) && window.last_input_was_keyboard(),
            |this| this.focus_ring_style(window, cx),
        )
        .child(div().min_w_0().truncate().child(label))
        .child(if checked {
            Icon::new(IconName::Check)
                .small()
                .flex_shrink_0()
                .text_color(accent)
                .into_any_element()
        } else {
            dot(accent)
                .when(colors.is_none(), |this| this.invisible())
                .into_any_element()
        })
}

/// A menu of every theme, with samples of their colors.
pub fn warframe_theme() -> SettingField<SharedString> {
    let select = |method, cx: &mut App| {
        edit(cx, |config| set(config, method, of_cards(config)));
    };
    SettingField::render(move |options, _, cx| {
        let current = in_warframe(config(cx));
        let game = game(cx);
        let mut methods = vec![DetectionMethod::Auto];
        methods.extend(DefaultThemes::ALL.map(DetectionMethod::Default));
        // Can only be written by hand, but shouldn't be a one-way choice.
        if matches!(current, DetectionMethod::Custom(_)) {
            methods.push(current.clone());
        }
        Button::new("warframe-theme")
            .outline()
            .accessibility_label(format!("Warframe theme: {}", method_name(&current)))
            .child(sample(&current, game, cx))
            .dropdown_caret(true)
            .disabled(options.is_disabled())
            .with_size(options.size())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                methods.iter().fold(menu.scrollable(true), |menu, method| {
                    let (shown, chosen) = (method.clone(), method.clone());
                    menu.item(
                        PopupMenuItem::element(move |_, cx| sample(&shown, game, cx))
                            .accessibility_label(method_name(method))
                            .checked(*method == current)
                            .on_click(move |_, _, cx| select(chosen.clone(), cx)),
                    )
                })
            })
    })
    .on_reset(
        |cx| in_warframe(config(cx)) != DetectionMethod::Auto,
        move |_, cx| select(DetectionMethod::Auto, cx),
    )
}

/// The name of a theme after its text colors.
fn sample(method: &DetectionMethod, game: Game, cx: &App) -> Div {
    let theme = match method {
        DetectionMethod::Default(theme) => Some(&**theme),
        DetectionMethod::Custom(theme) => Some(theme),
        DetectionMethod::Auto | DetectionMethod::Overlay => {
            game.theme.as_ref().map(|(theme, _)| &**theme)
        }
    };
    h_flex()
        .gap_2()
        .children(theme.map(|theme| {
            let palette = CardPalette::new(theme);
            h_flex()
                .gap_1()
                .px_1()
                .h_4()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .bg(color(palette.panel))
                .child(dot(color(palette.label)))
                .child(dot(color(palette.value)))
        }))
        .child(method_name(method))
}

fn dot(color: Hsla) -> Div {
    div().flex_shrink_0().size_2().rounded(px(4.)).bg(color)
}

fn color([r, g, b]: Color) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

fn method_name(method: &DetectionMethod) -> SharedString {
    match method {
        DetectionMethod::Auto | DetectionMethod::Overlay => "Automatic".into(),
        DetectionMethod::Default(theme) => name(theme),
        DetectionMethod::Custom(theme) => format!("{} (custom)", theme.name).into(),
    }
}

/// "ZephyrHarrier" as "Zephyr Harrier"
fn name(theme: &Theme) -> SharedString {
    if theme.name == "Pom2" {
        return "POM-2".into();
    }
    let mut name = String::new();
    for c in theme.name.chars() {
        if c.is_uppercase() && !name.is_empty() {
            name.push(' ');
        }
        name.push(c);
    }
    name.into()
}

#[cfg(test)]
mod tests {
    use lib::theme::DefaultThemes::{Lotus, Stalker};

    use super::*;

    fn stalker(source: Source) -> Game {
        Game {
            theme: Some((Stalker, source)),
            display: None,
        }
    }

    #[test]
    fn card_colors_and_warframes_theme_are_independent() {
        let (auto, lotus) = (DetectionMethod::Auto, DetectionMethod::Default(Lotus));
        let custom = DetectionMethod::Custom(Theme::clone(&Stalker));
        for warframe in [&auto, &lotus, &custom] {
            for cards in [None, Some(Lotus), Some(Stalker)] {
                let mut config = Config::default();
                set(&mut config, warframe.clone(), cards);
                assert_eq!(in_warframe(&config), *warframe);
                assert_eq!(of_cards(&config), cards);
            }
        }
    }

    #[test]
    fn only_the_defaults_are_stored_as_defaults() {
        let mut config = Config::default();
        assert_eq!(in_warframe(&config), DetectionMethod::Auto);
        assert_eq!(of_cards(&config), None);
        set(&mut config, DetectionMethod::Auto, Some(Lotus));
        assert_eq!(config.misc.detection_method, DetectionMethod::Auto);
        set(&mut config, DetectionMethod::Auto, None);
        assert_eq!(config, Config::default());
    }

    #[test]
    fn a_theme_from_the_command_lines_defaults_is_warframes() {
        // `--overlay-theme lotus` alone also recognizes rewards by it.
        let mut config = Config::default();
        config.overlay.theme = Some(Lotus);
        assert_eq!(in_warframe(&config), DetectionMethod::Default(Lotus));
        assert_eq!(of_cards(&config), None);
        assert_eq!(
            preview(&config, stalker(Source::Account)),
            (Theme::clone(&Lotus), None)
        );
    }

    #[test]
    fn automatic_colors_are_warframes() {
        let mut config = Config::default();
        assert_eq!(preview(&config, Game::default()).0, *EXAMPLE);
        for (source, expected) in [
            (Source::Account, "Stalker, as set in Warframe"),
            (Source::Screen, "Stalker, as last seen in Warframe"),
        ] {
            let (theme, origin) = preview(&config, stalker(source));
            assert_eq!(theme, *Stalker);
            assert_eq!(origin.as_deref(), Some(expected));
        }
        set(&mut config, DetectionMethod::Auto, Some(Lotus));
        assert_eq!(
            preview(&config, stalker(Source::Screen)),
            (Theme::clone(&Lotus), None)
        );
    }
}
