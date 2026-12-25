use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

use image::{DynamicImage, Rgb, RgbImage};
use log::{debug, error};
use palette::{FromColor, Hsl, Srgb};
use tesseract::{PageSegMode, Tesseract};

use crate::theme::{DEFAULT_THEMES, Theme, Themes, capture_primary, primary_color_difference};
use crate::util::{
    FILTER_BACKGROUND, FILTER_FOREGROUND, PIXEL_REWARD_HEIGHT, PIXEL_REWARD_LINE_HEIGHT,
    PIXEL_REWARD_WIDTH, PIXEL_REWARD_Y, get_scale,
};
use crate::wfinfo::{Item, Items};

type OcrEngine = Mutex<Option<Tesseract>>;
static OCR: Mutex<Weak<OcrEngine>> = Mutex::new(Weak::new());

/// Keep the OCR language model alive across calls, including calls on different
/// worker threads. The last session releases it before Tesseract shuts down.
/// Model loading remains lazy, so creating a session does not delay startup.
pub struct OcrSession {
    engine: Arc<OcrEngine>,
}

impl Default for OcrSession {
    fn default() -> Self {
        let mut shared = OCR.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let engine = shared.upgrade().unwrap_or_else(|| {
            let engine = Arc::new(Mutex::new(None));
            *shared = Arc::downgrade(&engine);
            engine
        });
        Self { engine }
    }
}

pub fn extract_parts(image: &DynamicImage, theme: &Theme, scale: f32) -> Vec<DynamicImage> {
    let width = image.width() as f32;
    let reward_y = PIXEL_REWARD_Y * scale;
    let reward_width = PIXEL_REWARD_WIDTH * scale;
    let reward_height = PIXEL_REWARD_HEIGHT * scale;
    let reward_line = PIXEL_REWARD_LINE_HEIGHT * scale;

    // top left corner
    let x = (width / 2.0) - (reward_width / 2.0);
    let y = reward_y + reward_height - reward_line;

    // Keep the original text pixels: downsampling changes colors and erases thin strokes.
    let partial_screenshot =
        image.crop_imm(x as u32, y as u32, reward_width as u32, reward_line as u32);

    let theme = captured_theme(
        theme,
        image,
        scale,
        DEFAULT_THEMES.detect_theme(image, scale),
    );
    filter_and_separate_parts_from_part_box(partial_screenshot, &theme)
}

fn header_crop(image: &DynamicImage, scale: f32) -> Option<DynamicImage> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let (x, y, w, h) = (
        (187.5 * scale) as u32,
        (45.0 * scale) as u32,
        (675.0 * scale) as u32,
        (45.0 * scale) as u32,
    );
    if w == 0
        || h == 0
        || x.saturating_add(w) > image.width()
        || y.saturating_add(h) > image.height()
    {
        return None;
    }
    Some(image.crop_imm(x, y, w, h))
}

fn captured_theme(
    theme: &Theme,
    image: &DynamicImage,
    scale: f32,
    detected: Option<&Theme>,
) -> Theme {
    let mut filter = theme.clone();
    if let Some(color) = capture_primary(image, scale) {
        if theme.primary.saturation <= 0.05 || detected.is_some_and(|t| t.name == theme.name) {
            let [r, g, b] = color.0;
            filter.primary = Hsl::from_color(Srgb::new(r, g, b).into_format::<f32>());
            if theme.primary.saturation <= 0.05 {
                // Near-white pixels have unstable HSL hue/saturation. Preserve
                // their anti-aliased edges using lightness rather than hue.
                filter.primary_threshold = [360.0, 1.0, filter.primary_threshold[2].max(0.18)];
            }
        }
    }
    if theme.secondary.saturation > 0.15 {
        if let Some(header) = header_crop(image, scale) {
            // The accent-colored suffix is in the right quarter of the header,
            // matching the secondary-color sample in generate_theme_colors.rs.
            let rgb: Srgb = Srgb::from_color(theme.secondary);
            let peak = rgb.red.max(rgb.green).max(rgb.blue);
            let spread = (peak - rgb.red.min(rgb.green).min(rgb.blue)) / peak.max(f32::EPSILON);
            let mut colors = HashMap::<[u8; 3], usize>::new();
            let header = header.to_rgb8();
            for (x, _, pixel) in header.enumerate_pixels() {
                if x < header.width() * 3 / 4 {
                    continue;
                }
                let max = pixel.0.iter().copied().max().unwrap_or(0) as f32 / 255.0;
                let min = pixel.0.iter().copied().min().unwrap_or(0) as f32 / 255.0;
                // Avoid background colors and pale anti-aliasing fringes. Core
                // text colors repeat, even when HDR changes their HSL values.
                if max >= peak * 0.5
                    && (max - min) / max.max(f32::EPSILON) >= spread * 0.5
                    && primary_color_difference(theme.secondary, *pixel) <= 0.4
                {
                    *colors.entry(pixel.0).or_default() += 1;
                }
            }
            if let Some((color, count)) = colors
                .iter()
                .max_by_key(|(color, count)| (**count, **color))
            {
                if *count >= 3 {
                    let [r, g, b] = *color;
                    filter.secondary = Hsl::from_color(Srgb::new(r, g, b).into_format::<f32>());
                }
            }
        }
    }
    filter
}

#[derive(Debug)]
pub struct HeaderDetection {
    /// A name is reported only when the text colors distinguish it from others.
    pub theme: Option<String>,
    pub candidates: Vec<String>,
    pub text: String,
    pub distance: usize,
}

fn rgb_distance(a: Rgb<u8>, b: Rgb<u8>) -> u32 {
    a.0.iter()
        .zip(b.0)
        .map(|(a, b)| u32::from(a.abs_diff(b)))
        .sum()
}

/// Find repeated stroke interiors, rather than the most common background color.
/// Text differs from the background on both sides of a thin stroke; a smooth
/// gradient does not. Both light and dark lettering are supported.
fn header_text_color(header: &RgbImage, left: u32, right: u32, scale: f32) -> Option<Rgb<u8>> {
    let radius = (4.0 * scale).round().max(2.0) as u32;
    if right - left <= radius * 2 || header.height() <= radius * 2 {
        return None;
    }
    let mut colors = HashMap::<[u8; 3], usize>::new();
    for y in radius..header.height() - radius {
        for x in left + radius..right - radius {
            let pixel = *header.get_pixel(x, y);
            // Gaps between neighboring letters can also look like thin strokes.
            // Reject colors that continue into the blank top/bottom margins,
            // including a solid background behind resampled, nonuniform text.
            if rgb_distance(pixel, *header.get_pixel(x, 0)) < 24
                || rgb_distance(pixel, *header.get_pixel(x, header.height() - 1)) < 24
            {
                continue;
            }
            let horizontal = (
                header.get_pixel(x - radius, y),
                header.get_pixel(x + radius, y),
            );
            let vertical = (
                header.get_pixel(x, y - radius),
                header.get_pixel(x, y + radius),
            );
            if [horizontal, vertical].iter().any(|(a, b)| {
                let contrast = rgb_distance(pixel, **a).min(rgb_distance(pixel, **b));
                contrast >= 72 && rgb_distance(**a, **b) * 100 < contrast * 65
            }) {
                *colors.entry(pixel.0).or_default() += 1;
            }
        }
    }
    colors
        .into_iter()
        .filter(|(_, count)| *count >= (12.0 * scale * scale).max(3.0) as usize)
        .max_by_key(|(color, count)| (*count, *color))
        .map(|(color, _)| Rgb(color))
}

fn header_theme_candidates(primary: Rgb<u8>, secondary: Rgb<u8>) -> Vec<String> {
    let mut scores = DEFAULT_THEMES
        .iter()
        .map(|theme| {
            let score = primary_color_difference(theme.primary, primary)
                + primary_color_difference(theme.secondary, secondary);
            (theme, score)
        })
        .collect::<Vec<_>>();
    scores.sort_by(|(a, sa), (b, sb)| sa.total_cmp(sb).then_with(|| a.name.cmp(&b.name)));
    let best = scores[0].1;
    // HDR can shift colors considerably, but a remote nearest neighbor is not
    // evidence of a theme. Keep close alternatives instead of breaking ties by
    // OCR quality: identical letters cannot distinguish similarly colored themes.
    if best > 0.85 {
        return vec![];
    }
    let next = scores[1].1;
    let decisive = next - best >= 0.15 || (best <= 0.025 && next - best >= 0.05);
    let mut candidates = scores
        .into_iter()
        .take_while(|(_, score)| *score <= best + if decisive { 0.0 } else { 0.2 })
        .map(|(theme, _)| theme.name.to_string())
        .collect::<Vec<_>>();
    candidates.sort();
    candidates
}

struct HeaderText {
    primary: Option<Rgb<u8>>,
    secondary: Option<Rgb<u8>>,
    text: String,
}

fn read_header(header: &RgbImage, scale: f32) -> crate::Result<HeaderText> {
    let split = header.width() * 3 / 4;
    let primary = header_text_color(header, 0, split, scale);
    let secondary = header_text_color(header, split, header.width(), scale);
    let mut filtered = header.clone();
    for pixel in filtered.pixels_mut() {
        *pixel = if [primary, secondary]
            .into_iter()
            .flatten()
            .any(|color| rgb_distance(*pixel, color) <= 96)
        {
            FILTER_FOREGROUND
        } else {
            FILTER_BACKGROUND
        };
    }
    let text = if primary.is_some() || secondary.is_some() {
        image_to_string(&filtered.into())?
    } else {
        String::new()
    };
    Ok(HeaderText {
        primary,
        secondary,
        text,
    })
}

/// Read the title of any screen from its header alone. Empty, without running OCR,
/// if nothing in the header looks like lettering.
pub fn screen_title(header: &RgbImage, scale: f32) -> crate::Result<String> {
    Ok(read_header(header, scale)?.text)
}

/// Whether a title is "VOID FISSURE/REWARDS". The first half is often misread, because
/// its color is close to the scenery behind it, so most of the evidence is in the second
/// half. That is also what tells it apart from the title of the relic selection.
pub fn is_reward_title(title: &str) -> bool {
    let letters: String = title
        .chars()
        .filter_map(|c| match c {
            '0' => Some('O'),
            '1' => Some('I'),
            c => c.is_ascii_alphabetic().then(|| c.to_ascii_uppercase()),
        })
        .collect();
    let ends_with = |end: usize, text: &str, errors: usize| {
        (text.len() - errors..=end.min(text.len() + errors))
            .any(|length| levenshtein::levenshtein(text, &letters[end - length..end]) <= errors)
    };
    (1..=letters.len())
        .any(|end| ends_with(end, "REWARDS", 2) && ends_with(end, "VOIDFISSUREREWARDS", 6))
}

/// Recognize only the title after the '+' and identify its primary/accent text
/// colors. OCR validates the menu text; it is not a vote for a particular theme.
pub fn detect_header_theme(image: &DynamicImage, scale: f32) -> crate::Result<HeaderDetection> {
    let _session = OcrSession::default();
    let start = Instant::now();
    let header = header_crop(image, scale)
        .ok_or(crate::Error::InvalidImageFormat)?
        .to_rgb8();
    let HeaderText {
        primary,
        secondary,
        text,
    } = read_header(&header, scale)?;
    let expected = normalize_string("CUSTOMIZE UI THEME/THEME").to_ascii_uppercase();
    let distance =
        levenshtein::levenshtein(&expected, &normalize_string(&text).to_ascii_uppercase());
    let candidates = match (primary, secondary) {
        (Some(primary), Some(secondary)) if distance <= expected.len() / 5 => {
            header_theme_candidates(primary, secondary)
        }
        _ => vec![],
    };
    let theme = if candidates.len() == 1 {
        Some(candidates[0].clone())
    } else {
        None
    };
    debug!(
        "Theme test colors: primary={primary:?}, accent={secondary:?}, candidates={candidates:?}"
    );
    debug!(
        "Theme test timing: text sampling/OCR {:.2} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    Ok(HeaderDetection {
        theme,
        candidates,
        text,
        distance,
    })
}

pub fn filter_and_separate_parts_from_part_box(
    image: DynamicImage,
    theme: &Theme,
) -> Vec<DynamicImage> {
    let (filtered, (total_even, total_odd)) = theme.filter(image);

    #[cfg(debug_assertions)]
    save_debug_image("filtered.png", &filtered);

    if total_even == 0.0 && total_odd == 0.0 {
        return vec![];
    }

    let _total = total_even + total_odd;
    // debug!("Even: {}", total_even / total);
    // debug!("Odd: {}", total_odd / total);

    let box_width = filtered.width() / 4;
    let box_height = filtered.height();
    let pixel_scale = filtered.width() as f32 * filtered.height() as f32
        / (PIXEL_REWARD_WIDTH * PIXEL_REWARD_LINE_HEIGHT);

    let mut curr_left = 0;
    let mut player_count = 4;

    if total_odd > total_even {
        curr_left = box_width / 2;
        player_count = 3;
    }

    let mut images = Vec::new();

    let dynamic_image = DynamicImage::ImageRgb8(filtered);

    for i in 0..player_count {
        let cropped = dynamic_image.crop_imm(curr_left + i * box_width, 0, box_width, box_height);
        let mut cropped = cropped.to_rgb8();

        let top_half = cropped.height() / 2;

        let mut top_half_count = 0;
        let mut bottom_half_count = 0;

        for (_, y, pixel) in cropped.enumerate_pixels() {
            if *pixel == FILTER_FOREGROUND {
                if y < top_half {
                    top_half_count += 1;
                } else {
                    bottom_half_count += 1;
                }
            }
        }

        debug!("[Part: {i}] top half count: {top_half_count}");

        // A sparse upper half is usually artwork above a single-line name.
        if top_half_count > 0
            && (top_half_count as f32 <= 300.0 * pixel_scale
                || top_half_count * 2 < bottom_half_count)
        {
            for (_, y, pixel) in cropped.enumerate_pixels_mut() {
                if y < top_half {
                    *pixel = FILTER_BACKGROUND;
                }
            }
        }

        #[cfg(debug_assertions)]
        save_debug_image(&format!("part-{i}.png"), &cropped);

        images.push(cropped.into());
    }

    images
}

// A game backend must not leave debug images in the game's working directory.
#[cfg(debug_assertions)]
fn save_debug_image(name: &str, image: &RgbImage) {
    if let Some(dir) = std::env::var_os("WFFP_OCR_DEBUG_DIR") {
        let dir = std::path::PathBuf::from(dir);
        let path = dir.join(name);
        if let Err(error) = std::fs::create_dir_all(&dir)
            .and_then(|_| image.save(&path).map_err(std::io::Error::other))
        {
            debug!(
                "Failed to write OCR debug image {}: {error}",
                path.display()
            );
        }
    }
}

#[allow(unused)]
pub fn normalize_string(string: &str) -> String {
    string.replace(|c: char| !c.is_ascii_alphabetic(), "")
}

pub fn image_to_string(image: &DynamicImage) -> crate::Result<String> {
    let image = image.to_rgb8();
    let mut padded =
        RgbImage::from_pixel(image.width() + 20, image.height() + 20, FILTER_BACKGROUND);
    image::imageops::replace(&mut padded, &image, 10, 10);

    let session = OcrSession::default();
    let mut cached = session
        .engine
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut ocr = match cached.take() {
        Some(ocr) => ocr,
        None => {
            let start = Instant::now();
            let mut ocr =
                Tesseract::new(None, Some("eng"))?.set_variable("classify_enable_learning", "0")?;
            ocr.set_page_seg_mode(PageSegMode::PsmSingleBlock);
            debug!(
                "OCR engine initialized in {:.2} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
            ocr
        }
    };

    ocr = ocr.set_frame(
        padded.as_raw(),
        padded.width() as i32,
        padded.height() as i32,
        3,
        3 * padded.width() as i32,
    )?;

    let result = ocr
        .get_text()?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    *cached = Some(ocr);

    Ok(result)
}

pub fn reward_image_to_reward_names<'a>(
    image: DynamicImage,
    themes: Option<&'a Themes>,
    theme: Option<&'a Theme>,
) -> crate::Result<(Vec<String>, &'a Theme)> {
    let scale = get_scale(&image)?;
    reward_image_to_reward_names_scaled(image, themes, theme, scale)
}

/// Extract using the physical game UI scale, independent of compositor scaling.
pub fn reward_image_to_reward_names_scaled<'a>(
    image: DynamicImage,
    themes: Option<&'a Themes>,
    theme: Option<&'a Theme>,
    scale: f32,
) -> crate::Result<(Vec<String>, &'a Theme)> {
    let _session = OcrSession::default();
    let start = Instant::now();
    let themes = themes.unwrap_or(&DEFAULT_THEMES);

    let theme = theme
        .or_else(|| themes.detect_theme(&image, scale))
        .ok_or(crate::Error::UnknownTheme)?;

    let parts = extract_parts(&image, theme, scale);
    let extraction = start.elapsed();

    debug!("Extracted part images");

    let text = parts
        .iter()
        .enumerate()
        .map(|(i, image)| {
            let text = image_to_string(image)?;
            debug!("[Part: {i}] OCR: {text:?}");
            Ok(text)
        })
        .collect::<Result<_, _>>();

    debug!(
        "Reward timing: filter/extract {:.2} ms, OCR {:.2} ms ({} crops)",
        extraction.as_secs_f64() * 1000.0,
        (start.elapsed() - extraction).as_secs_f64() * 1000.0,
        parts.len()
    );

    match text {
        Ok(text) => Ok((text, theme)),
        Err(e) => {
            error!("Error extracting part images: {e}");
            Err(e)
        }
    }
}

pub fn reward_image_to_items<'a>(
    items: &Items,
    image: DynamicImage,
    theme: Option<&'a Theme>,
) -> crate::Result<(Vec<Item>, &'a Theme)> {
    let scale = get_scale(&image)?;
    reward_image_to_items_scaled(items, image, theme, scale)
}

pub fn reward_image_to_items_scaled<'a>(
    items: &Items,
    image: DynamicImage,
    theme: Option<&'a Theme>,
    scale: f32,
) -> crate::Result<(Vec<Item>, &'a Theme)> {
    let (slots, theme) = reward_image_to_slots_scaled(items, image, theme, scale)?;
    // Callers that require a complete row must never shift rewards to the left.
    let items = slots
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    Ok((items, theme))
}

/// Preserve each on-screen position even when a reward can't be identified.
pub fn reward_image_to_slots_scaled<'a>(
    items: &Items,
    image: DynamicImage,
    theme: Option<&'a Theme>,
    scale: f32,
) -> crate::Result<(Vec<Option<Item>>, &'a Theme)> {
    let (text, theme) = reward_image_to_reward_names_scaled(image, None, theme, scale)?;
    let start = Instant::now();

    let mut result = Vec::with_capacity(text.len());
    for item_og in text {
        let item = items.find_item(&item_og);
        if let Some(item) = &item {
            debug!("Matched OCR text {item_og:?} to {:?}", item.name);
        } else {
            debug!("No reliable item match for OCR text: {item_og:?}");
        }
        result.push(item);
    }

    debug!(
        "Item matching timing: {:.2} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    Ok((result, theme))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_palette_pairs_remain_identifiable_including_white_primaries() {
        for theme in DEFAULT_THEMES.iter() {
            let color = |hsl| {
                let rgb: Srgb<u8> = Srgb::from_color(hsl).into_format();
                Rgb([rgb.red, rgb.green, rgb.blue])
            };
            assert_eq!(
                header_theme_candidates(color(theme.primary), color(theme.secondary)),
                [theme.name.to_string()],
                "{}",
                theme.name
            );
        }
        assert!(header_theme_candidates(Rgb([0; 3]), Rgb([0; 3])).is_empty());
    }

    #[test]
    fn reward_titles_survive_misread_letters_but_other_screens_do_not_match() {
        for title in [
            "VOID FISSURE/REWARDS",
            "+ VOID FISSURE/REWARDS",
            "OID FISSURE/REWARDS _",
            "~ VO1D FlSSURE REVVARDS",
            "FISSUREREWARD",
            // Read from real screens with a translucent title.
            "BEV0ID RINSUEEY REWARDS",
            "EEV0ID FINSUBBY/REWARDS",
            "STV 04 RISSURE/REWARDS",
        ] {
            assert!(is_reward_title(title), "{title}");
        }
        for title in [
            "",
            "REWARDS",
            "VOID FISSURE",
            "VOID FISSURE/SELECT RELIC",
            "FISSURE/SELECT RI",
            "L VOID FISSURE/SELECT RE",
            "MISSION REWARDS",
            "INVASION/REWARDS",
            "CUSTOMIZE UI THEME/THEME",
            "ÉÈ",
        ] {
            assert!(!is_reward_title(title), "{title}");
        }
    }
}
