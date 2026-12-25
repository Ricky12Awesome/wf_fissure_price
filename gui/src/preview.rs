//! Shows the reward cards as the settings would draw and place them.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use bin::hud::{panel_size, position};
use bin::overlay::OverlayMargin;
use bin::preview::{CARDS, cards};
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Div, ImageSource, ObjectFit, RenderImage, Role, SharedString, TestSupportExt as _, Window,
    div, img, px, relative,
};
use image::Frame;
use lib::config::Config;
use lib::theme::Theme;
use lib::util::{
    PIXEL_REWARD_HEIGHT, PIXEL_REWARD_LINE_HEIGHT, PIXEL_REWARD_WIDTH, PIXEL_REWARD_Y,
    PIXEL_SINGLE_REWARD_WIDTH,
};

use crate::store::{config, game};
use crate::themes;

/// Margins are given for this resolution.
const SCREEN: (u32, u32) = (1920, 1080);
/// Fits in the smallest window.
const SCREEN_WIDTH: f32 = 480.0;
const CARDS_WIDTH: f32 = 640.0;

/// The cards in the chosen colors and font.
pub fn appearance(window: &mut Window, cx: &mut App) -> Div {
    let scale = CARDS_WIDTH / PIXEL_REWARD_WIDTH;
    let (theme, origin) = themes::preview(config(cx), game(cx));
    v_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(match picture("appearance", theme, scale, window, cx) {
            Ok(picture) => div()
                .id("appearance")
                .test_support()
                .role(Role::Image)
                .aria_label("Preview of the reward cards")
                .w_full()
                .max_w(px(CARDS_WIDTH))
                .h(px(CARDS_WIDTH * 256.0 / PIXEL_REWARD_WIDTH))
                .child(
                    img(ImageSource::Render(picture))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element(),
            Err(reason) => failure(reason, cx).into_any_element(),
        })
        .children(origin.map(|origin| note(origin, cx)))
}

/// Where the cards end up on the screen, and Warframe's rewards for comparison.
pub fn placement(window: &mut Window, cx: &mut App) -> Div {
    let place = Placement::new(config(cx));
    let ratio = SCREEN_WIDTH / SCREEN.0 as f32;
    let theme = themes::preview(config(cx), game(cx)).0;
    let picture = picture("placement", theme, place.scale * ratio, window, cx);
    let border = cx.theme().border;
    v_flex()
        .w_full()
        .gap_2()
        .items_center()
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .w(px(SCREEN_WIDTH))
                .h(px(SCREEN_WIDTH * SCREEN.1 as f32 / SCREEN.0 as f32))
                .overflow_hidden()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(border)
                .bg(cx.theme().muted)
                .children(place.rewards().map(|reward| {
                    on_screen(reward)
                        .flex()
                        .flex_col()
                        .justify_end()
                        .rounded_sm()
                        .border_1()
                        .border_color(border)
                        .bg(cx.theme().background)
                        // Where the name of the reward is.
                        .child(
                            div()
                                .w_full()
                                .h(relative(PIXEL_REWARD_LINE_HEIGHT / PIXEL_REWARD_HEIGHT))
                                .bg(border),
                        )
                }))
                .child(match picture {
                    Ok(picture) => on_screen(place.cards)
                        .id("placement")
                        .test_support()
                        .role(Role::Image)
                        .aria_label("Preview of the reward cards on the screen")
                        .child(img(ImageSource::Render(picture)).size_full())
                        .into_any_element(),
                    Err(reason) => failure(reason, cx).p_4().into_any_element(),
                }),
        )
        .child(note("The empty boxes are Warframe’s rewards", cx))
}

/// Left, top, width and height in pixels of [`SCREEN`].
type Area = [f32; 4];

struct Placement {
    ui_scale: f32,
    scale: f32,
    cards: Area,
}

impl Placement {
    /// Follows the in-game HUD.
    fn new(config: &Config) -> Self {
        let ui_scale = config.game_ui_scale;
        let scale = config.overlay.scale.unwrap_or(ui_scale);
        let margin = OverlayMargin::from(config.overlay.margin);
        let margin = if config.overlay.scale_margin {
            margin.scale(scale)
        } else {
            margin
        };
        let anchor = bin::args::overlay_anchor(config.overlay.anchor);
        let (scale, width, height) = panel_size(CARDS, scale, SCREEN);
        let (left, top) = position(anchor, SCREEN, (width, height), margin);
        Self {
            ui_scale,
            scale,
            cards: [left, top, width, height].map(|side| side as f32),
        }
    }

    fn rewards(&self) -> [Area; CARDS] {
        let gap = 6.0;
        std::array::from_fn(|ix| {
            let left = ix as f32 * PIXEL_SINGLE_REWARD_WIDTH - PIXEL_REWARD_WIDTH / 2.0 + gap;
            [
                SCREEN.0 as f32 / 2.0 + left * self.ui_scale,
                PIXEL_REWARD_Y * self.ui_scale,
                (PIXEL_SINGLE_REWARD_WIDTH - 2.0 * gap) * self.ui_scale,
                PIXEL_REWARD_HEIGHT * self.ui_scale,
            ]
        })
    }
}

fn on_screen([left, top, width, height]: Area) -> Div {
    let (screen_width, screen_height) = (SCREEN.0 as f32, SCREEN.1 as f32);
    div()
        .absolute()
        .left(relative(left / screen_width))
        .top(relative(top / screen_height))
        .w(relative(width / screen_width))
        .h(relative(height / screen_height))
}

fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn failure(reason: SharedString, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().danger)
        .child(format!("No preview: {reason}"))
}

/// What a picture shows. It's only drawn again when this changes.
#[derive(PartialEq)]
struct Subject {
    theme: Theme,
    font: Option<PathBuf>,
    scale: f32,
}

type Picture = Result<Arc<RenderImage>, SharedString>;

fn picture(
    id: &'static str,
    theme: Theme,
    scale: f32,
    window: &mut Window,
    cx: &mut App,
) -> Picture {
    let subject = Subject {
        theme,
        font: config(cx).game_font.clone(),
        scale: scale * window.scale_factor(),
    };
    let state = window.use_keyed_state(id, cx, |window, cx| {
        // The window keeps its copy of a picture until told otherwise.
        cx.on_release_in(
            window,
            |drawn: &mut Option<(Subject, Picture)>, window, cx| {
                if let Some((_, Ok(picture))) = drawn.take() {
                    cx.drop_image(picture, Some(window));
                }
            },
        )
        .detach();
        None
    });
    if let Some((drawn, picture)) = state.read(cx)
        && *drawn == subject
    {
        return picture.clone();
    }
    let picture = draw(&subject).map_err(|err| format!("{err:#}").into());
    let replaced = state.update(cx, |drawn, _| drawn.replace((subject, picture.clone())));
    if let Some((_, Ok(replaced))) = replaced {
        cx.drop_image(replaced, Some(window));
    }
    picture
}

fn draw(subject: &Subject) -> anyhow::Result<Arc<RenderImage>> {
    let font = bin::hud::load_font(subject.font.as_deref())?;
    let mut pixels = cards(&subject.theme, &font, subject.scale, (u32::MAX, u32::MAX))
        .context("the cards couldn’t be drawn")?;
    // GPUI wants BGRA.
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

#[cfg(test)]
mod tests {
    use lib::config::OverlayAnchor;

    use super::*;

    #[test]
    fn cards_are_below_the_rewards_by_default() {
        for ui_scale in [0.5, 0.8, 1.0] {
            let place = Placement::new(&Config {
                game_ui_scale: ui_scale,
                ..Default::default()
            });
            let [left, top, width, _] = place.cards;
            let [first, .., last] = place.rewards();
            assert!(top >= last[1] + last[3], "covers the rewards at {ui_scale}");
            assert!(left <= first[0] && left + width >= last[0] + last[2]);
        }
    }

    #[test]
    fn a_custom_size_does_not_move_warframes_rewards() {
        let mut config = Config::default();
        let automatic = Placement::new(&config);
        config.overlay.scale = Some(0.5);
        config.overlay.anchor = OverlayAnchor::BottomRight;
        config.overlay.margin = [0, 20, 40, 0];
        let custom = Placement::new(&config);
        assert_eq!(custom.rewards(), automatic.rewards());
        assert_eq!(custom.cards, [1430.0, 932.0, 480.0, 128.0]);
    }
}
