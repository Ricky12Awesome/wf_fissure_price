//! The game backend never creates a surface or requests a desktop screenshot.
//! A private directory carries immutable, atomically replaced RGBA messages to
//! the in-process Vulkan layer. OCR, fonts and price lookups stay outside the game.
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use anyhow::{Context, bail, ensure};
use bin::args::{ArgDetectionMethod, Args};
use bin::overlay::OverlayAnchor;
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use lib::theme::DEFAULT_THEMES;
use lib::wfinfo::Items;
use log::{debug, error, info, warn};
use palette::encoding::{FromLinear, IntoLinear};
use palette::{FromColor, Srgb};

type OcrResult = (String, u64, anyhow::Result<Option<Vec<u8>>>);

const MAX_PIXELS: u64 = 33_177_600; // 8K, with bounded allocations on both sides.

struct Frame {
    image: DynamicImage,
    request: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaptureKind {
    Rewards,
    ThemeTest,
}

#[derive(Default)]
struct AutomaticCapture {
    pending: Option<(Instant, u64)>,
}

impl AutomaticCapture {
    fn schedule(&mut self, sequence: u64, now: Instant) {
        self.pending = Some((now + bin::watcher::AUTO_CAPTURE_DELAY, sequence));
    }

    fn deadline(&self) -> Instant {
        self.pending
            .map_or_else(|| Instant::now() + Duration::from_secs(3600), |(at, _)| at)
    }

    fn take_due(&mut self, sequence: u64, now: Instant) -> bool {
        if self.pending.is_some_and(|(at, _)| now >= at) {
            let (_, scheduled_sequence) = self.pending.take().unwrap();
            return scheduled_sequence == sequence;
        }
        false
    }
}

fn capture_kind(dir: &Path, request: u64) -> CaptureKind {
    if fs::read_to_string(dir.join("test-capture"))
        .ok()
        .and_then(|s| s.parse().ok())
        == Some(request)
    {
        CaptureKind::ThemeTest
    } else {
        CaptureKind::Rewards
    }
}
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn decode_frame(bytes: &[u8]) -> anyhow::Result<Frame> {
    ensure!(
        bytes.len() >= 20 && (&bytes[..4] == b"WFF1" || &bytes[..4] == b"WFF2"),
        "invalid frame header"
    );
    let (w, h) = (u32_at(bytes, 4), u32_at(bytes, 8));
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PIXELS,
        "invalid frame size"
    );
    let request = u64::from(u32_at(bytes, 12)) | (u64::from(u32_at(bytes, 16)) << 32);
    let image = if &bytes[..4] == b"WFF1" {
        ensure!(
            bytes.len() == 20 + w as usize * h as usize * 4,
            "truncated frame"
        );
        RgbaImage::from_raw(w, h, bytes[20..].to_vec()).context("invalid RGBA frame")?
    } else {
        // WFF2: original dimensions/request, region count, then interleaved
        // x/y/w/h + tightly packed RGBA data. Validate before allocating a frame.
        ensure!(bytes.len() >= 24, "truncated region header");
        let count = u32_at(bytes, 20);
        ensure!((1..=3).contains(&count), "invalid capture region count");
        let mut offset = 24;
        let mut regions = Vec::new();
        let mut pixels = 0u64;
        for _ in 0..count {
            ensure!(bytes.len() - offset >= 16, "truncated capture region");
            let (x, y, rw, rh) = (
                u32_at(bytes, offset),
                u32_at(bytes, offset + 4),
                u32_at(bytes, offset + 8),
                u32_at(bytes, offset + 12),
            );
            ensure!(
                rw > 0 && rh > 0 && x < w && y < h && rw <= w - x && rh <= h - y,
                "capture region outside frame"
            );
            pixels += u64::from(rw) * u64::from(rh);
            ensure!(pixels <= MAX_PIXELS, "oversized capture regions");
            offset += 16;
            let length = rw as usize * rh as usize * 4;
            ensure!(length <= bytes.len() - offset, "truncated region pixels");
            regions.push((x, y, rw, rh, offset));
            offset += length;
        }
        ensure!(offset == bytes.len(), "trailing capture data");
        // Sparse reconstruction lets the existing OCR geometry use physical
        // coordinates without changing text pixels or allocating region copies.
        let mut image = RgbaImage::new(w, h);
        for (x, y, rw, rh, offset) in regions {
            let row_bytes = rw as usize * 4;
            for row in 0..rh as usize {
                let dst = ((y as usize + row) * w as usize + x as usize) * 4;
                let src = offset + row * row_bytes;
                image.as_mut()[dst..dst + row_bytes].copy_from_slice(&bytes[src..src + row_bytes]);
            }
        }
        image
    };
    Ok(Frame {
        image: image.into(),
        request,
    })
}
fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("no parent directory")?)?;
    temp.write_all(bytes)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
fn request_capture(dir: &Path, sequence: &AtomicU64) -> anyhow::Result<u64> {
    request_capture_kind(dir, sequence, CaptureKind::Rewards)
}

fn request_capture_kind(
    dir: &Path,
    sequence: &AtomicU64,
    kind: CaptureKind,
) -> anyhow::Result<u64> {
    let n = sequence.fetch_add(1, Ordering::SeqCst) + 1;
    clear_huds(dir);
    if kind == CaptureKind::ThemeTest {
        atomic_write(&dir.join("test-capture"), n.to_string().as_bytes())?;
    } else {
        let _ = fs::remove_file(dir.join("test-capture"));
    }
    atomic_write(&dir.join("capture"), n.to_string().as_bytes())?;
    Ok(n)
}
fn clear_huds(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("hud-") {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}
fn toggle(dir: &Path, sequence: &AtomicU64) -> anyhow::Result<()> {
    toggle_kind(dir, sequence, CaptureKind::Rewards)
}

fn toggle_kind(dir: &Path, sequence: &AtomicU64, kind: CaptureKind) -> anyhow::Result<()> {
    let visible = fs::read_dir(dir)?
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("hud-"));
    let pending = fs::read_to_string(dir.join("capture"))
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|n| n != 0);
    if (visible || pending) && capture_kind(dir, sequence.load(Ordering::SeqCst)) == kind {
        // Invalidate any OCR already in flight, even when closing.
        sequence.fetch_add(1, Ordering::SeqCst);
        clear_huds(dir);
        let _ = fs::remove_file(dir.join("test-capture"));
        atomic_write(&dir.join("capture"), b"0")?;
    } else {
        request_capture_kind(dir, sequence, kind)?;
    }
    Ok(())
}
fn find_layer(args: &Args) -> anyhow::Result<PathBuf> {
    if let Some(dir) = args
        .game_layer_dir
        .clone()
        .or_else(|| std::env::var_os("WFFP_LAYER_DIR").map(PathBuf::from))
    {
        ensure!(
            dir.join("VkLayer_wffp.json").is_file()
                || dir.join("wffp64.json").is_file()
                || dir.join("wffp32.json").is_file(),
            "no WFFP layer manifest in {}",
            dir.display()
        );
        return dir.canonicalize().context("invalid Vulkan layer directory");
    }
    let exe = std::env::current_exe()?;
    let prefix = exe
        .parent()
        .and_then(Path::parent)
        .context("invalid executable path")?;
    let mut candidates = vec![];
    if let Some(dir) = &args.game_layer_dir {
        candidates.push(dir.clone());
    }
    if let Some(dir) = std::env::var_os("WFFP_LAYER_DIR") {
        candidates.push(dir.into());
    }
    candidates.push(prefix.join("share/wffp/vulkan"));
    candidates.push(prefix.join("share/vulkan/implicit_layer.d"));
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".local/share/wffp/vulkan"));
    }
    // Development builds have their own manifest next to the shared library.
    if let Some(target) = exe.parent() {
        candidates.push(target.join("../layer"));
    }
    for dir in candidates {
        if dir.join("VkLayer_wffp.json").is_file()
            || dir.join("wffp64.json").is_file()
            || dir.join("wffp32.json").is_file()
        {
            return dir.canonicalize().context("invalid Vulkan layer directory");
        }
    }
    bail!(
        "WFFP Vulkan layer not installed; build/install with scripts/install-hud, or set --game-layer-dir"
    )
}
fn prepend_path(dir: &Path, name: &str) -> anyhow::Result<OsString> {
    let mut paths = vec![dir.to_owned()];
    if let Some(existing) = std::env::var_os(name) {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).context("invalid Vulkan search path")
}
fn load_font(args: &Args) -> anyhow::Result<FontArc> {
    let candidates = if let Some(path) = &args.game_font {
        vec![path.clone()]
    } else {
        vec![
            "/usr/share/fonts/TTF/DejaVuSans.ttf".into(),
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf".into(),
            "/usr/share/fonts/dejavu/DejaVuSans.ttf".into(),
            "/usr/share/fonts/liberation-sans/LiberationSans-Regular.ttf".into(),
        ]
    };
    for path in candidates {
        if let Ok(bytes) = fs::read(&path) {
            return FontArc::try_from_vec(bytes).context("invalid HUD font");
        }
    }
    bail!("no HUD font found; set --game-font to a TrueType/OpenType font")
}
fn draw_text(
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
fn text_width(font: &FontArc, text: &str, size: f32) -> f32 {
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
fn position(
    anchor: OverlayAnchor,
    frame: (u32, u32),
    panel: (u32, u32),
    margin: bin::overlay::OverlayMargin,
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
fn render_hud(
    frame: Frame,
    args: &Args,
    items: &Items,
    font: &FontArc,
) -> anyhow::Result<Option<Vec<u8>>> {
    let (fw, fh) = (frame.image.width(), frame.image.height());
    let ui_scale = lib::util::get_scale(&frame.image)? * args.game_ui_scale;
    ensure!(
        960.0 * ui_scale <= fw as f32 && 460.0 * ui_scale <= fh as f32,
        "reward UI extends outside the captured frame at this UI scale"
    );
    let theme = args
        .overlay
        .theme
        .map(|t| t.into())
        .or_else(|| DEFAULT_THEMES.detect_theme(&frame.image, ui_scale));
    let detection = match &args.misc.detection_method {
        ArgDetectionMethod::Overlay => theme,
        ArgDetectionMethod::Default(t) => Some(&**t),
        ArgDetectionMethod::Custom(t) => Some(t),
    };
    let (rewards, detected_theme) =
        lib::ocr::reward_image_to_slots_scaled(items, frame.image, detection, ui_scale)?;
    if rewards.iter().all(Option::is_none) {
        return Ok(None);
    }
    let theme = theme.unwrap_or(detected_theme);
    let primary: Srgb = Srgb::from_color(theme.primary);
    let secondary: Srgb = Srgb::from_color(theme.secondary);
    let primary = primary.into_format::<u8>().into_components();
    let secondary = secondary.into_format::<u8>().into_components();
    let primary = [primary.0, primary.1, primary.2];
    let secondary = [secondary.0, secondary.1, secondary.2];
    let scale = args.overlay.scale.unwrap_or(ui_scale);
    ensure!(
        scale.is_finite() && scale > 0.0 && scale <= 12.0,
        "invalid HUD scale"
    );
    let width = ((240.0 * rewards.len() as f32 * scale).round() as u32).clamp(1, fw);
    let height = ((120.0 * scale).round() as u32).clamp(1, fh);
    ensure!(
        u64::from(width) * u64::from(height) <= 4_194_304,
        "HUD exceeds 4 megapixels; reduce --overlay-scale"
    );
    let mut panel = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 160]));
    let column = width as f32 / rewards.len() as f32;
    let best = rewards
        .iter()
        .flatten()
        .filter_map(|i| i.platinum)
        .fold(0.0, f32::max);
    for (index, item) in rewards.iter().enumerate() {
        let Some(item) = item else {
            let label = "Unrecognized";
            let size = 17.0 * scale;
            let x = index as f32 * column + (column - text_width(font, label, size)) / 2.0;
            draw_text(&mut panel, font, label, x, 6.0 * scale, size, primary);
            continue;
        };
        info!("Detected reward: {}", item.name);
        let lines = [
            item.name.clone(),
            format!(
                "Platinum: {}",
                item.platinum.map_or("?".into(), |p| format!("{p:.0}"))
            ),
            format!(
                "Ducats: {}",
                item.ducats.map_or("?".into(), |v| v.to_string())
            ),
            format!(
                "Ducats/Platinum: {}",
                match (item.ducats, item.platinum) {
                    (Some(d), Some(p)) if p > 0.0 => format!("{:.2}", d as f32 / p),
                    _ => "?".into(),
                }
            ),
            format!("Vaulted: {}", item.vaulted_label()),
        ];
        let mut size = 17.0 * scale;
        for line in &lines {
            size = size.min(
                size * (column - 12.0 * scale).max(1.0) / text_width(font, line, size).max(1.0),
            );
        }
        for (row, line) in lines.iter().enumerate() {
            let color = if row == 0 && item.platinum == Some(best) {
                secondary
            } else {
                primary
            };
            let x = index as f32 * column + (column - text_width(font, line, size)) / 2.0;
            draw_text(
                &mut panel,
                font,
                line,
                x,
                (6.0 + row as f32 * 21.0) * scale,
                size,
                color,
            );
        }
    }
    Ok(Some(encode_hud(panel, (fw, fh), args, scale)))
}

fn encode_hud(panel: RgbaImage, frame: (u32, u32), args: &Args, scale: f32) -> Vec<u8> {
    let (width, height) = panel.dimensions();
    let (fw, fh) = frame;
    let margin = if args.overlay.scale_margin {
        args.overlay.margin.scale(scale)
    } else {
        args.overlay.margin
    };
    let (x, y) = position(args.overlay.anchor, (fw, fh), (width, height), margin);
    let mut bytes = b"WFH1".to_vec();
    for value in [x, y, width, height, fw, fh] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes.extend_from_slice(panel.as_raw());
    bytes
}

fn render_test_hud(frame: &Frame, args: &Args, font: &FontArc) -> anyhow::Result<Option<Vec<u8>>> {
    let ui_scale = lib::util::get_scale(&frame.image)? * args.game_ui_scale;
    let scale = args.overlay.scale.unwrap_or(ui_scale);
    ensure!(
        scale.is_finite() && scale > 0.0 && scale <= 12.0,
        "invalid HUD scale"
    );
    let lines = match lib::ocr::detect_header_theme(&frame.image, ui_scale) {
        Ok(report) => {
            let name = report
                .theme
                .as_deref()
                .unwrap_or(if report.candidates.is_empty() {
                    "Unknown"
                } else {
                    "Ambiguous"
                });
            info!(
                "Theme test: detected={name}, OCR={:?}, distance={}, candidates={:?}",
                report.text, report.distance, report.candidates
            );
            vec![
                "Theme / OCR test".to_string(),
                format!("Detected theme: {name}"),
                format!(
                    "OCR: {}",
                    if report.text.is_empty() {
                        "(no text)"
                    } else {
                        &report.text
                    }
                ),
                if report.candidates.len() > 1 {
                    format!("Similar colors: {}", report.candidates.join(" / "))
                } else if report.theme.is_some() {
                    format!("Menu header recognized (distance {})", report.distance)
                } else {
                    "Open Customize UI Theme / Theme to test detection".to_string()
                },
            ]
        }
        Err(error) => {
            warn!("Theme test OCR failed: {error}");
            vec![
                "Theme / OCR test".into(),
                "Detected theme: Unknown".into(),
                format!("OCR error: {error}"),
            ]
        }
    };
    let (fw, fh) = frame.image.dimensions();
    let width = ((760.0 * scale).round() as u32).clamp(1, fw);
    let height = ((170.0 * scale).round() as u32).clamp(1, fh);
    ensure!(
        u64::from(width) * u64::from(height) <= 4_194_304,
        "HUD exceeds 4 megapixels; reduce --overlay-scale"
    );
    let mut panel = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 210]));
    let close = format!("Press {} again to close", args.test_shortcut_trigger);
    for (row, line) in lines.iter().chain(std::iter::once(&close)).enumerate() {
        let size = (21.0 * scale)
            .min((width as f32 - 24.0 * scale).max(1.0) / text_width(font, line, 1.0).max(0.001));
        draw_text(
            &mut panel,
            font,
            line,
            12.0 * scale,
            (10.0 + row as f32 * 29.0) * scale,
            size,
            if row == 0 {
                [160, 220, 255]
            } else {
                [255, 255, 255]
            },
        );
    }
    Ok(Some(encode_hud(panel, (fw, fh), args, scale)))
}

async fn start_portal(
    session: &Path,
    sequence: &Arc<AtomicU64>,
    args: &Args,
) -> anyhow::Result<()> {
    super::portal::init().await?;
    let (session, sequence, trigger, test_trigger, id) = (
        session.to_owned(),
        sequence.clone(),
        args.shortcut.trigger.clone(),
        args.test_shortcut_trigger.clone(),
        args.shortcut.id.clone(),
    );
    tokio::spawn(async move {
        let test_id = format!("{id}_theme_test");
        let settings = [
            (
                bin::ShortcutSettings {
                    id: &id,
                    preferred_trigger: &trigger,
                },
                "Capture Warframe rewards",
            ),
            (
                bin::ShortcutSettings {
                    id: &test_id,
                    preferred_trigger: &test_trigger,
                },
                "Test Warframe theme and header OCR",
            ),
        ];
        if let Err(e) = bin::portal_shortcuts(&settings, |activated| {
            let kind = if activated == test_id {
                CaptureKind::ThemeTest
            } else {
                CaptureKind::Rewards
            };
            let result = match kind {
                CaptureKind::Rewards => toggle(&session, &sequence),
                CaptureKind::ThemeTest => toggle_kind(&session, &sequence, kind),
            };
            if let Err(e) = result {
                error!("{e:#}");
            }
        })
        .await
        {
            error!("Game shortcut failed: {e:#}");
        }
    });
    Ok(())
}

pub async fn run(args: Args) -> anyhow::Result<()> {
    let ocr_session = lib::ocr::OcrSession::default();
    ensure!(
        !args.command.is_empty(),
        "--overlay-method game requires COMMAND [ARGS...]"
    );
    ensure!(
        args.image.is_none() && args.output.is_none(),
        "game mode reads the game's frames; --image/--output belong to offline image mode"
    );
    let layer = find_layer(&args)?;
    let font = Arc::new(load_font(&args)?);
    let items = Arc::new(
        bin::cache::get_items(args.misc.prices.clone(), args.misc.filtered_items.clone()).await?,
    );
    let dir = tempfile::Builder::new()
        .prefix("wffp-hud-")
        .tempdir_in(std::env::temp_dir())?;
    let session = dir.path().to_owned();
    let sequence = Arc::new(AtomicU64::new(0));
    let shortcut = match args.game_shortcut.as_str() {
        // The layer observes the game's display environment, which can differ
        // from this launcher under gamescope/Proton. A native Wayland surface
        // asks for the portal below, after it actually exists.
        "auto" => "x11",
        method => method,
    };
    let mut portal_started = false;
    if shortcut == "portal" {
        start_portal(&session, &sequence, &args).await?;
        portal_started = true;
    }
    // Deliver log transitions promptly; the main loop owns the delayed capture,
    // so closes and manual shortcuts can cancel it while the delay is running.
    let (auto_tx, mut auto_rx) = tokio::sync::mpsc::unbounded_channel();
    let log = bin::watcher::get_default_ee_log_path();
    std::thread::spawn(move || {
        let ready_tx = auto_tx.clone();
        if let Err(e) = bin::watcher::log_watcher(
            log,
            move || {
                let _ = ready_tx.send(bin::watcher::RewardEvent::Ready);
            },
            move || {
                let _ = auto_tx.send(bin::watcher::RewardEvent::Closed);
            },
        ) {
            warn!("EE.log watcher: {e:#}");
        }
    });
    let existing = std::env::var("VK_INSTANCE_LAYERS").unwrap_or_default();
    let layers = if existing.split(':').any(|s| s == "VK_LAYER_WFFP_hud") {
        existing
    } else if existing.is_empty() {
        "VK_LAYER_WFFP_hud".into()
    } else {
        format!("VK_LAYER_WFFP_hud:{existing}")
    };
    let mut child = tokio::process::Command::new(&args.command[0]);
    child.kill_on_drop(true);
    if let Some(path) = &args.log {
        // Proton may redirect stderr again; the layer appends its own messages
        // directly to this absolute path, independent of the game's working directory.
        child.env("WFFP_LOG_FILE", std::env::current_dir()?.join(path));
    }
    child
        .args(&args.command[1..])
        .env("WFFP_HUD", "1")
        .env("WFFP_SESSION", &session)
        .env("WFFP_GAME_SHORTCUT", shortcut)
        .env("WFFP_HOTKEY", &args.shortcut.trigger)
        .env("WFFP_TEST_HOTKEY", &args.test_shortcut_trigger)
        .env("WFFP_GAME_COLOR_SPACE", &args.game_color_space)
        .env("WFFP_GAME_UI_SCALE", args.game_ui_scale.to_string())
        .env("VK_INSTANCE_LAYERS", layers)
        .env("VK_LAYER_PATH", prepend_path(&layer, "VK_LAYER_PATH")?)
        .env(
            "VK_ADD_IMPLICIT_LAYER_PATH",
            prepend_path(&layer, "VK_ADD_IMPLICIT_LAYER_PATH")?,
        );
    if log::log_enabled!(log::Level::Debug) {
        child.env("WFFP_TIMINGS", "1");
    }
    let mut child = child.spawn().context("could not launch game command")?;
    let args = Arc::new(args);
    let mut interval = tokio::time::interval(Duration::from_millis(30));
    let mut toggles = HashMap::<PathBuf, String>::new();
    let mut frames = HashMap::<PathBuf, std::time::SystemTime>::new();
    let mut jobs: tokio::task::JoinSet<OcrResult> = tokio::task::JoinSet::new();
    let start = Instant::now();
    let mut attached = false;
    let mut warned = false;
    let mut automatic = AutomaticCapture::default();
    if args.now {
        request_capture(&session, &sequence)?;
    }
    let status = loop {
        tokio::select! {
            biased;
            status = child.wait() => break status?,
            signal = tokio::signal::ctrl_c() => {
                signal?;
                let _ = child.start_kill();
                break child.wait().await?;
            }
            Some(event) = auto_rx.recv() => {
                match event {
                    bin::watcher::RewardEvent::Ready => {
                        let pending = fs::read_to_string(session.join("capture"))
                            .ok().and_then(|s| s.parse::<u64>().ok()).is_some_and(|n| n != 0);
                        if !pending {
                            automatic.schedule(sequence.load(Ordering::SeqCst), Instant::now());
                            debug!("Automatic reward capture scheduled after 1500 ms");
                        } else {
                            debug!("Automatic reward capture skipped: capture/HUD already active");
                        }
                    }
                    bin::watcher::RewardEvent::Closed => {
                        automatic.pending = None;
                        sequence.fetch_add(1, Ordering::SeqCst);
                        clear_huds(&session);
                        atomic_write(&session.join("capture"), b"0")?;
                        debug!("Reward selection closed; cancelled automatic capture and HUD");
                    }
                }
            }
            _ = tokio::time::sleep_until(automatic.deadline().into()), if automatic.pending.is_some() => {
                if automatic.take_due(sequence.load(Ordering::SeqCst), Instant::now()) {
                    let request = request_capture(&session, &sequence)?;
                    debug!("Automatic reward capture requested: request={request}");
                } else {
                    debug!("Automatic reward capture cancelled by manual action");
                }
            }
            Some(result) = jobs.join_next(), if !jobs.is_empty() => {
                match result {
                    Ok((pid,request,result)) if sequence.load(Ordering::SeqCst) == request => {
                        match result {
                            Ok(Some(bytes)) => atomic_write(&session.join(format!("hud-{pid}")),&bytes)?,
                            empty_or_error => {
                                if let Err(e)=empty_or_error { warn!("Game OCR: {e:#}"); }
                                debug!("No reward HUD produced for request={request}");
                                atomic_write(&session.join("capture"),b"0")?;
                            }
                        }
                    }
                    Err(e) => warn!("Game OCR worker: {e}"),
                    _ => {}
                }
            }
            _ = interval.tick() => {
                if !attached && !warned && start.elapsed() > Duration::from_secs(20) {
                    warn!("No supported Vulkan swapchain attached yet; the game's launcher may still be open. If the game is running, check the Vulkan layer log for swapchain rejection details or installation problems."); warned=true;
                }
                for entry in fs::read_dir(&session)?.flatten() {
                    let path = entry.path(); let name = entry.file_name(); let name = name.to_string_lossy();
                    if name.starts_with("layer-") { attached=true; }
                    if name.starts_with("wayland-") && args.game_shortcut == "auto" && !portal_started {
                        start_portal(&session,&sequence,&args).await?;
                        portal_started=true;
                    }
                    if (name.starts_with("toggle-") || name.starts_with("test-toggle-")) && !name.contains('.') {
                        let value = fs::read_to_string(&path)?;
                        if toggles.get(&path) != Some(&value) {
                            toggles.insert(path.clone(),value);
                            let kind = if name.starts_with("test-toggle-") { CaptureKind::ThemeTest } else { CaptureKind::Rewards };
                            toggle_kind(&session,&sequence,kind)?;
                        }
                    }
                    if let Some(pid) = name.strip_prefix("frame-").filter(|s| s.chars().all(|c| c.is_ascii_digit())) {
                        let modified=entry.metadata()?.modified()?;
                        if frames.get(&path) == Some(&modified) || !jobs.is_empty() { continue; }
                        frames.insert(path.clone(),modified);
                        let metadata=entry.metadata()?;
                        if metadata.len() > 24+3*16+MAX_PIXELS*4 { warn!("oversized layer frame ignored"); continue; }
                        let read_start = Instant::now();
                        let frame=match fs::read(&path).context("read game frame").and_then(|bytes|decode_frame(&bytes)) {
                            Ok(frame)=>frame,
                            Err(e)=>{warn!("Ignoring invalid layer frame: {e:#}");continue;}
                        };
                        debug!("Frame read/decode timing: request={}, {:.2} ms, {} bytes", frame.request, read_start.elapsed().as_secs_f64()*1000.0, metadata.len());
                        if frame.request != sequence.load(Ordering::SeqCst) { continue; }
                        let (args,items,font,pid)=(args.clone(),items.clone(),font.clone(),pid.to_owned());
                        let kind = capture_kind(&session, frame.request);
                        jobs.spawn_blocking(move || {
                            let start = Instant::now();
                            let request = frame.request;
                            let bytes=match kind {
                                CaptureKind::Rewards => render_hud(frame,&args,&items,&font),
                                CaptureKind::ThemeTest => render_test_hud(&frame,&args,&font),
                            };
                            debug!("OCR/HUD timing: request={request}, {:.2} ms", start.elapsed().as_secs_f64()*1000.0);
                            (pid,request,bytes)
                        });
                    }
                }
            }
        }
    };
    clear_huds(&session);
    jobs.shutdown().await;
    drop(dir);
    drop(ocr_session);
    std::process::exit(
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_capture_keeps_delay_and_cancels_on_manual_actions_or_selection_close() {
        let now = Instant::now();
        let mut automatic = AutomaticCapture::default();
        automatic.schedule(10, now);
        assert!(!automatic.take_due(10, now + Duration::from_millis(1499)));
        assert!(automatic.take_due(10, now + Duration::from_millis(1500)));
        assert!(
            !automatic.take_due(10, now + Duration::from_secs(2)),
            "must fire once"
        );
        automatic.schedule(10, now);
        assert!(
            !automatic.take_due(11, now + Duration::from_secs(2)),
            "manual capture supersedes automatic"
        );
        automatic.schedule(11, now);
        automatic.pending = None;
        assert!(
            !automatic.take_due(12, now + Duration::from_secs(2)),
            "selection close cancels delay"
        );
        automatic.schedule(12, now + Duration::from_secs(3));
        assert!(!automatic.take_due(12, now + Duration::from_millis(4499)));
        assert!(
            automatic.take_due(12, now + Duration::from_millis(4500)),
            "next cycle still activates"
        );
    }

    fn region_message(image: &DynamicImage, request: u64, rewards: bool, scale: f32) -> Vec<u8> {
        let mut regions = vec![(
            (187.5 * scale) as u32,
            (45.0 * scale) as u32,
            (675.0 * scale) as u32,
            (45.0 * scale) as u32,
        )];
        if rewards {
            regions.insert(0, ((105.0 * scale) as u32 - 1, (85.0 * scale) as u32, 3, 3));
            regions.push((
                (image.width() as f32 / 2.0 - 960.0 * scale / 2.0) as u32,
                (220.0 * scale + 240.0 * scale - 48.0 * scale) as u32,
                (960.0 * scale) as u32,
                (48.0 * scale) as u32,
            ));
        }
        let mut bytes = b"WFF2".to_vec();
        for value in [
            image.width(),
            image.height(),
            request as u32,
            (request >> 32) as u32,
            regions.len() as u32,
        ] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        for (x, y, w, h) in regions {
            for value in [x, y, w, h] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            bytes.extend_from_slice(image.crop_imm(x, y, w, h).to_rgba8().as_raw());
        }
        bytes
    }

    #[test]
    fn nidus_hdr_secondary_color_is_used_for_reward_ocr() {
        let mut image = image::load_from_memory(include_bytes!(
            "../../lib/tests/fixtures/nidus-hdr-header.png"
        ))
        .unwrap()
        .to_rgba8();
        let args = <Args as clap::Parser>::parse_from(["wffp-cli"]);
        let font = load_font(&args).unwrap();
        let scale = image.height() as f32 / 1080.0;
        for player in 0..4 {
            let text = "Braton Prime Barrel";
            let size = 24.0 * scale;
            let column = 240.0 * scale;
            let x = (image.width() as f32 - 960.0 * scale) / 2.0
                + player as f32 * column
                + (column - text_width(&font, text, size)) / 2.0;
            let color = if player % 2 == 0 {
                [140, 30, 93]
            } else {
                [244, 59, 88]
            };
            draw_text(&mut image, &font, text, x, 430.0 * scale, size, color);
        }
        let frame = decode_frame(&region_message(&image.into(), 1, true, scale)).unwrap();
        let (names, theme) =
            lib::ocr::reward_image_to_reward_names_scaled(frame.image, None, None, scale).unwrap();
        assert_eq!(theme.name, "Nidus");
        assert_eq!(names, ["Braton Prime Barrel"; 4]);
    }

    #[test]
    fn theme_test_switches_modes_and_cancels_pending_results() {
        let dir = tempfile::tempdir().unwrap();
        let sequence = AtomicU64::new(0);
        toggle(dir.path(), &sequence).unwrap();
        let reward_request = sequence.load(Ordering::SeqCst);
        toggle_kind(dir.path(), &sequence, CaptureKind::ThemeTest).unwrap();
        let test_request = sequence.load(Ordering::SeqCst);
        assert!(test_request > reward_request);
        assert!(capture_kind(dir.path(), reward_request) == CaptureKind::Rewards);
        assert!(capture_kind(dir.path(), test_request) == CaptureKind::ThemeTest);
        fs::write(dir.path().join("hud-1"), b"test overlay").unwrap();
        toggle_kind(dir.path(), &sequence, CaptureKind::ThemeTest).unwrap();
        assert!(sequence.load(Ordering::SeqCst) > test_request);
        assert!(!dir.path().join("hud-1").exists());
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "0");
        toggle_kind(dir.path(), &sequence, CaptureKind::ThemeTest).unwrap();
        toggle(dir.path(), &sequence).unwrap();
        assert!(capture_kind(dir.path(), sequence.load(Ordering::SeqCst)) == CaptureKind::Rewards);
        assert!(!dir.path().join("test-capture").exists());
        assert_ne!(fs::read_to_string(dir.path().join("capture")).unwrap(), "0");
    }

    #[test]
    fn theme_test_overlay_displays_the_detected_theme() {
        let image = image::load_from_memory(include_bytes!(
            "../../lib/tests/fixtures/theme-menu-header.png"
        ))
        .unwrap();
        let args = <Args as clap::Parser>::parse_from([
            "wffp-cli",
            "--overlay-method",
            "game",
            "--overlay-theme",
            "grineer",
        ]);
        let font = load_font(&args).unwrap();
        let scale = lib::util::get_scale(&image).unwrap();
        let frame = decode_frame(&region_message(&image, 1, false, scale)).unwrap();
        let hud = render_test_hud(&frame, &args, &font).unwrap().unwrap();
        let (width, height) = (u32_at(&hud, 12), u32_at(&hud, 16));
        assert_eq!(&hud[..4], b"WFH1");
        assert_eq!(hud.len(), 28 + width as usize * height as usize * 4);
        let mut panel: DynamicImage = RgbaImage::from_raw(width, height, hud[28..].to_vec())
            .unwrap()
            .into();
        panel.invert();
        let text = lib::ocr::image_to_string(&panel).unwrap();
        assert!(text.contains("Detected theme: Equinox"), "{text}");
        assert!(text.contains("F8"), "{text}");
    }

    #[test]
    fn theme_test_overlay_explains_ambiguous_header_colors() {
        let image = image::load_from_memory(include_bytes!(
            "../../lib/tests/fixtures/deadlock-a-header.png"
        ))
        .unwrap();
        let args = <Args as clap::Parser>::parse_from(["wffp-cli", "--overlay-method", "game"]);
        let font = load_font(&args).unwrap();
        let scale = lib::util::get_scale(&image).unwrap();
        let frame = decode_frame(&region_message(&image, 1, false, scale)).unwrap();
        let hud = render_test_hud(&frame, &args, &font).unwrap().unwrap();
        let (width, height) = (u32_at(&hud, 12), u32_at(&hud, 16));
        let mut panel: DynamicImage = RgbaImage::from_raw(width, height, hud[28..].to_vec())
            .unwrap()
            .into();
        panel.invert();
        let text = lib::ocr::image_to_string(&panel).unwrap();
        assert!(text.contains("Detected theme: Ambiguous"), "{text}");
        assert!(text.contains("Similar colors:"), "{text}");
        assert!(!text.contains("Open Customize"), "{text}");
    }

    #[test]
    fn actual_ocr_produces_hud_at_render_and_ui_scales() {
        let _ = env_logger::builder().is_test(true).try_init();
        use lib::wfinfo::{FilteredItems, PriceItem};
        let filtered: FilteredItems = serde_json::from_value(serde_json::json!({
            "errors":[],"relics":{"Lith":{},"Meso":{},"Neo":{},"Axi":{}},
            "ignored_items":{},"eqmt":{"Test":{"type":"Primary","vaulted":false,
            "parts":{"Braton Prime Barrel":{"ducats":15}}}}
        }))
        .unwrap();
        let items = Items::new(
            vec![PriceItem {
                name: "Braton Prime Barrel".into(),
                custom_avg: 12.0,
            }],
            filtered,
        );
        let mut args = <Args as clap::Parser>::parse_from([
            "wffp-cli",
            "--overlay-method",
            "game",
            "--overlay-theme",
            "legacy",
        ]);
        // parse_from bypasses Args::parse's margin normalization.
        args.overlay.margin = bin::overlay::OverlayMargin::new_top(620);
        let font = load_font(&args).unwrap();
        for (width, height, ui) in [
            (1920, 1080, 1.0),
            (2560, 1440, 0.8),
            (3840, 2160, 1.0),
            (3440, 1440, 1.0),
        ] {
            args.game_ui_scale = ui;
            let scale = height as f32 / 1080.0 * ui;
            let mut screenshot = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 255]));
            // Warframe's profile reference and reward-name row, all physical pixels.
            screenshot.put_pixel(
                (105.0 * scale) as u32,
                (85.0 * scale) as u32,
                Rgba([255, 255, 255, 255]),
            );
            let column = 240.0 * scale;
            for player in 0..4 {
                let text = "Braton Prime Barrel";
                let size = 24.0 * scale;
                let x = (width as f32 - 960.0 * scale) / 2.0
                    + player as f32 * column
                    + (column - text_width(&font, text, size)) / 2.0;
                draw_text(
                    &mut screenshot,
                    &font,
                    text,
                    x,
                    430.0 * scale,
                    size,
                    [255, 255, 255],
                );
            }
            let frame = decode_frame(&region_message(&screenshot.into(), 1, true, scale)).unwrap();
            let hud = render_hud(frame, &args, &items, &font)
                .unwrap()
                .expect("OCR should recognize the synthetic rewards");
            assert_eq!(&hud[..4], b"WFH1");
            assert_eq!(u32_at(&hud, 20), width);
            assert_eq!(u32_at(&hud, 24), height);
            assert_eq!(u32_at(&hud, 12), (960.0 * scale).round() as u32);
            assert!(
                hud[28..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] > 0 || p[1] > 0 || p[2] > 0)
            );
        }
    }
    #[test]
    fn rejects_invalid_frame_messages() {
        assert!(decode_frame(b"WFF1").is_err());
        let mut msg = b"WFF1".to_vec();
        for n in [2u32, 1, 5, 0] {
            msg.extend_from_slice(&n.to_le_bytes());
        }
        assert!(decode_frame(&msg).is_err());
        msg.extend_from_slice(&[0, 1, 2, 255, 3, 4, 5, 255]);
        let frame = decode_frame(&msg).unwrap();
        assert_eq!(frame.request, 5);
        assert_eq!(frame.image.width(), 2);
        msg[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_frame(&msg).is_err());
    }
    #[test]
    fn sparse_frames_preserve_coordinates_and_reject_invalid_regions() {
        let mut image = RgbaImage::new(1920, 1080);
        image.put_pixel(105, 85, Rgba([1, 2, 3, 255]));
        image.put_pixel(480, 412, Rgba([4, 5, 6, 255]));
        let request = (1u64 << 40) + 7;
        let bytes = region_message(&image.into(), request, true, 1.0);
        let frame = decode_frame(&bytes).unwrap();
        assert_eq!(frame.request, request);
        assert_eq!(frame.image.dimensions(), (1920, 1080));
        assert_eq!(frame.image.get_pixel(105, 85), Rgba([1, 2, 3, 255]));
        assert_eq!(frame.image.get_pixel(480, 412), Rgba([4, 5, 6, 255]));
        assert_eq!(frame.image.get_pixel(0, 0), Rgba([0; 4]));
        assert!(decode_frame(&bytes[..23]).is_err());
        assert!(decode_frame(&bytes[..bytes.len() - 1]).is_err());
        for (offset, value) in [
            (20, 0),
            (20, 4),
            (24, u32::MAX),
            (32, 0),
            (32, 1920),
            (36, u32::MAX),
        ] {
            let mut invalid = bytes.clone();
            invalid[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(
                decode_frame(&invalid).is_err(),
                "offset={offset}, value={value}"
            );
        }
        let mut trailing = bytes;
        trailing.push(0);
        assert!(decode_frame(&trailing).is_err());
    }
    #[test]
    fn margins_are_physical_and_clamped_to_game_frame() {
        let margin = bin::overlay::OverlayMargin::new(20, 10, 5, 30);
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
    fn toggle_cancels_ocr_before_a_hud_exists() {
        let dir = tempfile::tempdir().unwrap();
        let sequence = AtomicU64::new(0);
        toggle(dir.path(), &sequence).unwrap();
        toggle(dir.path(), &sequence).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "0");
        assert_eq!(sequence.load(Ordering::SeqCst), 2);
        toggle(dir.path(), &sequence).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "3");
    }
    #[test]
    fn toggle_invalidates_pending_ocr_and_closes_without_recapture() {
        let dir = tempfile::tempdir().unwrap();
        let sequence = AtomicU64::new(0);
        toggle(dir.path(), &sequence).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "1");
        fs::write(dir.path().join("hud-1"), b"test").unwrap();
        toggle(dir.path(), &sequence).unwrap();
        assert_eq!(sequence.load(Ordering::SeqCst), 2);
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "0");
        assert!(!dir.path().join("hud-1").exists());
    }
}
