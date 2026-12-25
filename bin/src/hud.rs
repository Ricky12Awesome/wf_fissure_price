//! Shared reward panel for the Vulkan, desktop and image backends.
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use anyhow::{Context, bail, ensure};
use image::{Rgba, RgbaImage, imageops};
use lib::theme::Theme;
use lib::wfinfo::{Item, SetPart};
use palette::color_difference::Wcag21RelativeContrast;
use palette::encoding::{FromLinear, IntoLinear};
use palette::{FromColor, Hsl, Srgb};

use crate::inventory::{Inventory, Status};
use crate::overlay::{OverlayAnchor, OverlayMargin};

pub fn load_font(custom: Option<&Path>) -> anyhow::Result<FontArc> {
    let load = |bytes| FontArc::try_from_vec(bytes).context("not a TrueType/OpenType font");
    if let Some(path) = custom {
        return fs::read(path)
            .map_err(Into::into)
            .and_then(load)
            .with_context(|| format!("could not use the HUD font {}", path.display()));
    }
    for path in [
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf",
    ] {
        if let Ok(bytes) = fs::read(path) {
            return load(bytes);
        }
    }
    bail!("no HUD font found; set --game-font to a TrueType/OpenType font")
}
pub fn draw_text(
    image: &mut RgbaImage,
    font: &FontArc,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    color: [u8; 3],
) {
    let scaled = font.as_scaled(PxScale::from(size));
    let mut pen = x;
    let mut previous = None;
    for ch in text.chars() {
        let id = scaled.glyph_id(ch);
        if let Some(prev) = previous {
            pen += scaled.kern(prev, id);
        }
        let mut glyph = id.with_scale_and_position(size, point(pen, y + scaled.ascent()));
        glyph.position.x = glyph.position.x.round();
        if let Some(outline) = font.outline_glyph(glyph) {
            let bounds = outline.px_bounds();
            outline.draw(|gx, gy, coverage| {
                let px = gx as i32 + bounds.min.x as i32;
                let py = gy as i32 + bounds.min.y as i32;
                if px >= 0 && py >= 0 && (px as u32) < image.width() && (py as u32) < image.height()
                {
                    let dst = image.get_pixel_mut(px as u32, py as u32);
                    // Straight alpha, composited over the HUD panel in linear light.
                    let a = coverage;
                    let old_alpha = dst[3] as f32 / 255.0;
                    let alpha = a + old_alpha * (1.0 - a);
                    for k in 0..3 {
                        let foreground =
                            palette::encoding::Srgb::into_linear(color[k] as f32 / 255.0);
                        let background =
                            palette::encoding::Srgb::into_linear(dst[k] as f32 / 255.0);
                        let c = (foreground * a + background * old_alpha * (1.0 - a))
                            / alpha.max(0.001);
                        dst[k] = (<palette::encoding::Srgb as FromLinear<f32, f32>>::from_linear(c)
                            .clamp(0.0, 1.0)
                            * 255.0)
                            .round() as u8;
                    }
                    dst[3] = (alpha * 255.0).round() as u8;
                }
            });
        }
        pen += scaled.h_advance(id);
        previous = Some(id);
    }
}
pub fn text_width(font: &FontArc, text: &str, size: f32) -> f32 {
    let font = font.as_scaled(size);
    let mut previous = None;
    text.chars()
        .map(|ch| {
            let id = font.glyph_id(ch);
            let width = font.h_advance(id) + previous.map_or(0.0, |prev| font.kern(prev, id));
            previous = Some(id);
            width
        })
        .sum()
}

const WIDTH: f32 = lib::util::PIXEL_SINGLE_REWARD_WIDTH;
const HEIGHT: f32 = 256.0;
pub type Color = [u8; 3];
const GREEN: Color = [111, 225, 175];
const SILVER: Color = [120, 135, 154];

fn mix(a: Color, b: Color, weight: f32) -> Color {
    std::array::from_fn(|i| (a[i] as f32 * (1.0 - weight) + b[i] as f32 * weight).round() as u8)
}

/// The colors that cards have in a theme.
#[derive(Clone, Copy)]
pub struct CardPalette {
    pub accent: Color,
    pub panel: Color,
    best_panel: Color,
    inset: Color,
    row: Color,
    tile: Color,
    highlight: Color,
    /// Readable on `panel`, like `value`.
    pub label: Color,
    pub value: Color,
}

fn rgb(color: Hsl) -> Color {
    Srgb::from_color(color).into_format::<u8>().into()
}

fn contrast(a: Color, b: Color) -> f32 {
    let a: Srgb = Srgb::from(a).into_format();
    a.relative_contrast(Srgb::from(b).into_format())
}

// Preserve the game's exact text colors whenever they are legible. Adjust only
// lightness for low-contrast combinations, without changing the OCR palette.
fn readable(mut color: Hsl, background: Color, light_panel: bool) -> Color {
    let target = if light_panel { 0.0 } else { 1.0 };
    while contrast(rgb(color), background) < 4.5 && color.lightness != target {
        color.lightness =
            (color.lightness + if light_panel { -0.02 } else { 0.02 }).clamp(0.0, 1.0);
    }
    rgb(color)
}

impl CardPalette {
    pub fn new(theme: &Theme) -> Self {
        // The theme catalog contains foreground colors only. Equinox's panels
        // and alternating rows are sampled from the Customize UI Theme screen.
        let light = matches!(theme.name.as_ref(), "Tenno" | "Orokin");
        let accent = rgb(theme.secondary);
        let (panel, inset, row, tile, highlight) = if theme.name == "Equinox" {
            (
                [14, 6, 19],
                [3, 0, 3],
                [34, 31, 40],
                [34, 31, 40],
                [51, 51, 60],
            )
        } else {
            let mut base = theme.primary;
            if base.saturation < 0.05 {
                base = theme.secondary;
                base.saturation *= 0.25;
            }
            base.saturation = base.saturation.min(0.65);
            base.lightness = if light { 0.96 } else { 0.065 };
            let panel = rgb(base);
            let inset = mix(panel, if light { [255; 3] } else { [0; 3] }, 0.7);
            let row = mix(panel, rgb(theme.primary), 0.10);
            // White blueprint line art needs a darker tile on light themes.
            let tile = if light {
                mix(panel, rgb(theme.primary), 0.78)
            } else {
                row
            };
            let highlight = mix(panel, accent, if light { 0.75 } else { 0.18 });
            (panel, inset, row, tile, highlight)
        };
        let label = readable(theme.primary, row, light);
        let value = readable(theme.secondary, row, light);
        // Reduce the tint on low-contrast themes without changing any text.
        let best_panel = [0.075, 0.05, 0.025]
            .into_iter()
            .map(|weight| mix(panel, accent, weight))
            .find(|&bg| contrast(label, bg) >= 4.5 && contrast(value, bg) >= 4.5)
            .unwrap_or(panel);
        Self {
            accent,
            panel,
            best_panel,
            inset,
            row,
            tile,
            highlight,
            label,
            value,
        }
    }
}

static ICONS: LazyLock<RgbaImage> = LazyLock::new(|| {
    image::load_from_memory(include_bytes!("../../assets/reward-icons.png"))
        .expect("reward icons")
        .into_rgba8()
});

// Index into the 80px sprite strip and a short label for visually similar parts.
fn part_icon(part: &SetPart) -> (u32, &str) {
    let suffix = part
        .name
        .split_once(" Prime ")
        .map_or(part.name.as_str(), |(_, s)| s);
    let suffix = suffix.strip_suffix(" Blueprint").unwrap_or(suffix);
    match suffix {
        "Blueprint" => (2, "BP"),
        "Neuroptics" => (3, "Neuro"),
        "Cerebrum" => (3, "Cereb"),
        "Chassis" => (4, "Chassis"),
        "Carapace" => (4, "Shell"),
        "Systems" if part.name.starts_with("Odonata ") => (15, "Sys"),
        "Systems" => (5, "Sys"),
        "Barrel" => (6, "Barrel"),
        "Receiver" => (7, "Recv"),
        "Stock" | "String" | "Chain" => (8, suffix),
        "Lower Limb" => (9, "Lower"),
        "Upper Limb" => (9, "Upper"),
        "Blade" | "Blades" | "Head" | "Disc" | "Stars" => (9, suffix),
        "Handle" | "Hilt" | "Gauntlet" => (10, suffix),
        "Guard" | "Boot" => (11, suffix),
        "Link" | "Ornament" | "Buckle" => (12, suffix),
        "Grip" | "Pouch" | "Band" => (13, suffix),
        "Harness" => (14, "Harness"),
        "Wings" => (16, "Wings"),
        "Lex Prime" => (17, "Lex"),
        "Bronco Prime" => (18, "Bronco"),
        "Magnus Prime" => (19, "Magnus"),
        "Vasto Prime" => (20, "Vasto"),
        _ if part.name.ends_with(" Blueprint") => (2, "BP"),
        _ => (13, suffix),
    }
}

struct Card<'a> {
    panel: &'a mut RgbaImage,
    font: &'a FontArc,
    origin: f32,
    scale: f32,
    colors: CardPalette,
}

impl Card<'_> {
    // Coordinates are relative to one reward slot at 1080p.
    fn rect(&mut self, box_: [f32; 4], radius: f32, color: Color) {
        let [x, y, w, h] = box_;
        let s = self.scale;
        let (x, y) = ((self.origin + x * s).round() as u32, (y * s).round() as u32);
        let (w, h) = ((w * s).round() as u32, (h * s).round() as u32);
        let r = (radius * s).min(w.min(h) as f32 / 2.0);
        for dy in 0..h.min(self.panel.height().saturating_sub(y)) {
            let edge_y = (r - dy.min(h - 1 - dy) as f32 - 0.5).max(0.0);
            let inset = (r - (r * r - edge_y * edge_y).sqrt()).round() as u32;
            let end = (x + w - inset).min(self.panel.width());
            if x + inset < end {
                let row = self.panel.rows_mut().nth((y + dy) as usize).unwrap();
                for p in row
                    .skip((x + inset) as usize)
                    .take((end - x - inset) as usize)
                {
                    *p = Rgba([color[0], color[1], color[2], 255]);
                }
            }
        }
    }

    fn label(&mut self, text: &str, cx: f32, cy: f32, size: f32, width: f32, color: Color) {
        let size = size.min(width / text_width(self.font, text, 1.0).max(0.01)) * self.scale;
        let x = self.origin + cx * self.scale - text_width(self.font, text, size) / 2.0;
        draw_text(
            self.panel,
            self.font,
            text,
            x,
            cy * self.scale - size / 2.0,
            size,
            color,
        );
    }

    fn icon(&mut self, index: u32, cx: f32, cy: f32, size: f32) {
        let side = (size * self.scale).round().max(1.0) as u32;
        let src = imageops::crop_imm(&*ICONS, index * 80, 0, 80, 80);
        let icon = imageops::resize(&*src, side, side, imageops::FilterType::Triangle);
        let x = (self.origin + cx * self.scale - side as f32 / 2.0).round() as i64;
        let y = (cy * self.scale - side as f32 / 2.0).round() as i64;
        imageops::overlay(self.panel, &icon, x, y);
    }

    fn part(
        &mut self,
        part: &SetPart,
        cx: f32,
        width: f32,
        selected: bool,
        inv: Option<&Inventory>,
    ) {
        let (icon, label) = part_icon(part);
        let count = inv.and_then(|i| i.owned(part));
        let built = inv.is_some_and(|i| i.built(part));
        let enough = built || count.is_some_and(|n| n >= part.required);
        let colors = self.colors;
        let border = if selected {
            colors.accent
        } else if enough {
            GREEN
        } else {
            SILVER
        };
        let side = (width - 4.0).clamp(18.0, 44.0);
        let inset = if selected { 2.0 } else { 1.0 };
        self.rect([cx - side / 2.0, 150.0, side, 43.0], 8.0, border);
        self.rect(
            [
                cx - side / 2.0 + inset,
                150.0 + inset,
                side - 2.0 * inset,
                43.0 - 2.0 * inset,
            ],
            8.0 - inset,
            if selected {
                colors.highlight
            } else {
                colors.tile
            },
        );
        self.icon(icon, cx - 1.0, 170.0, (side - 5.0).min(35.0));
        let qty = match count {
            None => "?".into(),
            Some(n) if part.required > 1 => format!("{n}/{}", part.required),
            Some(n) => n.to_string(),
        };
        let badge = (text_width(self.font, &qty, 15.0) + 9.0).clamp(18.0, side);
        let right = cx + side / 2.0 + 1.0;
        self.rect([right - badge, 177.0, badge, 18.0], 5.0, colors.inset);
        self.label(
            &qty,
            right - badge / 2.0,
            186.0,
            15.0,
            badge - 4.0,
            colors.value,
        );
        if built {
            self.rect([cx - side / 2.0 - 1.0, 147.0, 16.0, 16.0], 6.0, GREEN);
            self.label("✓", cx - side / 2.0 + 7.0, 155.0, 15.0, 14.0, [3, 12, 8]);
        }
        self.label(
            label,
            cx,
            205.0,
            14.5,
            width - 3.0,
            if selected { colors.value } else { colors.label },
        );
    }

    fn draw(&mut self, item: &Item, best: bool, inv: Option<&Inventory>) {
        let colors = self.colors;
        let border = if best { colors.accent } else { SILVER };
        let bg = if best {
            colors.best_panel
        } else {
            colors.panel
        };
        self.rect([3.0, 2.0, 234.0, 252.0], 13.0, border);
        let inset = if best { 3.0 } else { 1.0 };
        self.rect(
            [
                3.0 + inset,
                2.0 + inset,
                234.0 - 2.0 * inset,
                252.0 - 2.0 * inset,
            ],
            13.0 - inset,
            bg,
        );
        if best {
            self.rect([84.0, 2.0, 72.0, 4.0], 2.0, border);
        }
        let set = item.set.as_deref();
        let selected = set.and_then(|s| s.parts.iter().find(|p| item.is_part(p)));
        if let Some((family, suffix)) = item.name.split_once(" Prime ") {
            let mut subtitle = suffix.to_owned();
            if selected.is_some_and(|p| p.built.is_some()) && !suffix.ends_with(" Blueprint") {
                subtitle.push_str(" Blueprint");
            }
            self.label(
                &format!("{family} Prime"),
                120.0,
                24.0,
                22.0,
                212.0,
                colors.label,
            );
            self.label(&subtitle, 120.0, 45.0, 18.0, 212.0, colors.value);
        } else {
            self.label(&item.name, 120.0, 34.0, 21.0, 212.0, colors.label);
        }
        let plat = item
            .platinum
            .map_or_else(|| "–".into(), |p| format!("{p:.0}"));
        let ducats = item.ducats.map_or_else(
            || if item.ignored { "–" } else { "?" }.into(),
            |d| d.to_string(),
        );
        self.icon(0, 51.0, 75.0, 26.0);
        self.label(&plat, 87.0, 75.0, 25.0, 44.0, colors.value);
        self.rect([119.5, 66.0, 1.0, 18.0], 0.0, mix(bg, colors.label, 0.38));
        self.icon(1, 148.0, 75.0, 25.0);
        self.label(&ducats, 185.0, 75.0, 25.0, 46.0, colors.value);
        if !item.ignored {
            let ratio = match (item.ducats, item.platinum) {
                (Some(d), Some(p)) if p > 0.0 => format!("{:.2}", d as f32 / p),
                _ => "?".into(),
            };
            let vaulted = match item.vaulted {
                Some(true) => "Vaulted",
                Some(false) => "Unvaulted",
                None => "Vault ?",
            };
            self.label(
                &format!("{ratio} D/P   ·   {vaulted}"),
                120.0,
                99.0,
                16.0,
                206.0,
                colors.label,
            );
        }
        let Some(set) = set else { return };
        let status = inv.and_then(|i| i.status(set));
        let (status, tint) = match status {
            Some(Status::Crafted) => ("Crafted", colors.value),
            Some(Status::Foundry) => ("In foundry", colors.value),
            Some(Status::Uncrafted) => ("Not crafted", colors.label),
            None => ("Unknown", colors.label),
        };
        let owned = selected
            .and_then(|p| Some(format!("{} / {}", inv?.owned(p)?, p.required)))
            .unwrap_or_else(|| "–".into());
        self.rect([18.0, 113.0, 204.0, 27.0], 8.0, colors.inset);
        self.rect([18.0, 113.0, 135.0, 27.0], 8.0, colors.row);
        self.label(status, 85.5, 126.5, 17.5, 124.0, tint);
        self.label(&owned, 187.5, 126.5, 17.5, 60.0, colors.value);
        if item.name == "Forma Blueprint" {
            self.icon(21, 120.0, 182.0, 56.0);
            if let Some(n) = inv.and_then(|i| i.completed(set)) {
                self.label(
                    &format!("{n} built"),
                    120.0,
                    230.0,
                    18.0,
                    200.0,
                    colors.label,
                );
            }
            return;
        }
        let step = (214.0 / set.parts.len() as f32).min(60.0);
        for (n, part) in set.parts.iter().enumerate() {
            let cx = 120.0 + (n as f32 - (set.parts.len() as f32 - 1.0) / 2.0) * step;
            self.part(part, cx, step, item.is_part(part), inv);
        }
        self.rect([20.0, 218.0, 200.0, 1.0], 0.0, mix(bg, colors.label, 0.26));
        self.label("SET", 80.0, 235.0, 16.0, 48.0, colors.label);
        self.icon(0, 116.0, 235.0, 20.0);
        let value = set
            .platinum
            .map_or_else(|| "–".into(), |p| format!("{p:.0}"));
        self.label(&value, 151.0, 235.0, 21.0, 50.0, colors.value);
    }
}

pub fn render(
    rewards: &[Option<Item>],
    theme: &Theme,
    font: &FontArc,
    scale: f32,
    limits: (u32, u32),
) -> anyhow::Result<RgbaImage> {
    render_with_inventory(
        rewards,
        theme,
        font,
        scale,
        limits,
        Inventory::load().as_ref(),
    )
}

/// The scale, width and height of a panel with this many cards. It's scaled
/// down if it doesn't fit.
pub fn panel_size(cards: usize, scale: f32, limits: (u32, u32)) -> (f32, u32, u32) {
    let row = WIDTH * cards as f32;
    let scale = scale
        .min(limits.0 as f32 / row)
        .min(limits.1 as f32 / HEIGHT);
    let width = (row * scale).round().max(1.0) as u32;
    let height = (HEIGHT * scale).round().max(1.0) as u32;
    (scale, width, height)
}

pub fn render_with_inventory(
    rewards: &[Option<Item>],
    theme: &Theme,
    font: &FontArc,
    scale: f32,
    limits: (u32, u32),
    inv: Option<&Inventory>,
) -> anyhow::Result<RgbaImage> {
    ensure!(
        !rewards.is_empty() && scale.is_finite() && scale > 0.0 && scale <= 12.0,
        "invalid HUD scale or slot count"
    );
    let (scale, width, height) = panel_size(rewards.len(), scale, limits);
    ensure!(
        u64::from(width) * u64::from(height) <= 4_194_304,
        "HUD exceeds 4 megapixels; reduce --overlay-scale"
    );
    let mut panel = RgbaImage::new(width, height);
    let best = rewards
        .iter()
        .flatten()
        .filter_map(|i| i.platinum)
        .reduce(f32::max);
    let colors = CardPalette::new(theme);
    for (index, item) in rewards.iter().enumerate() {
        let mut card = Card {
            panel: &mut panel,
            font,
            scale,
            origin: index as f32 * WIDTH * scale,
            colors,
        };
        if let Some(item) = item {
            card.draw(item, best.is_some() && item.platinum == best, inv);
        } else {
            card.rect([3.0, 2.0, 234.0, 46.0], 10.0, colors.panel);
            card.label("Unrecognized", 120.0, 25.0, 18.0, 210.0, colors.label);
        }
    }
    Ok(panel)
}

/// Where a panel's top left corner goes in the frame.
pub fn position(
    anchor: OverlayAnchor,
    frame: (u32, u32),
    panel: (u32, u32),
    margin: OverlayMargin,
) -> (u32, u32) {
    let (fw, fh) = (frame.0 as i64, frame.1 as i64);
    let (w, h) = (panel.0 as i64, panel.1 as i64);
    let x = match anchor {
        OverlayAnchor::TopLeft | OverlayAnchor::CenterLeft | OverlayAnchor::BottomLeft => {
            i64::from(margin.left)
        }
        OverlayAnchor::TopRight | OverlayAnchor::CenterRight | OverlayAnchor::BottomRight => {
            fw - w - i64::from(margin.right)
        }
        _ => (fw - w) / 2 + i64::from(margin.left) - i64::from(margin.right),
    };
    let y = if anchor.is_top() {
        i64::from(margin.top)
    } else if anchor.is_bottom() {
        fh - h - i64::from(margin.bottom)
    } else {
        (fh - h) / 2 + i64::from(margin.top) - i64::from(margin.bottom)
    };
    (
        x.clamp(0, (fw - w).max(0)) as u32,
        y.clamp(0, (fh - h).max(0)) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use lib::theme::{DEFAULT_THEMES, DefaultThemes};

    #[test]
    fn margins_are_physical_and_clamped_to_game_frame() {
        let margin = OverlayMargin::new(20, 10, 5, 30);
        assert_eq!(
            position(OverlayAnchor::TopCenter, (3840, 2160), (1920, 240), margin),
            (980, 20)
        );
        assert_eq!(
            position(OverlayAnchor::BottomRight, (1920, 1080), (960, 120), margin),
            (950, 955)
        );
        assert_eq!(
            position(OverlayAnchor::TopLeft, (100, 100), (100, 100), margin),
            (0, 0)
        );
    }

    #[test]
    fn equinox_matches_menu_colors() {
        let colors = CardPalette::new(&DefaultThemes::Equinox);
        assert_eq!(colors.panel, [14, 6, 19]);
        assert_eq!(colors.best_panel, [30, 23, 35]);
        assert_eq!(colors.inset, [3, 0, 3]);
        assert_eq!(colors.row, [34, 31, 40]);
        assert_eq!(colors.label, [158, 159, 167]);
        assert_eq!(colors.value, [232, 227, 227]);
    }

    #[test]
    fn labels_and_values_have_contrast_on_their_backings() {
        for theme in DEFAULT_THEMES.iter() {
            let colors = CardPalette::new(theme);
            assert_ne!(colors.panel, colors.best_panel, "{}", theme.name);
            for (text, bg) in [
                (colors.label, colors.panel),
                (colors.label, colors.best_panel),
                (colors.label, colors.row),
                (colors.value, colors.panel),
                (colors.value, colors.best_panel),
                (colors.value, colors.row),
                (colors.value, colors.inset),
            ] {
                assert!(
                    contrast(text, bg) >= 4.5,
                    "{} {text:?} on {bg:?}",
                    theme.name
                );
            }
        }
    }
}
