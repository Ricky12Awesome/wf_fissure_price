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
use image::{DynamicImage, Rgba, RgbaImage};
use lib::theme::DEFAULT_THEMES;
use lib::wfinfo::Items;
use log::{error, info, warn};
use palette::encoding::{FromLinear, IntoLinear};
use palette::{FromColor, Srgb};

type OcrResult = (String, u64, anyhow::Result<Option<Vec<u8>>>);

const MAX_PIXELS: u64 = 33_177_600; // 8K, with bounded allocations on both sides.

struct Frame {
    image: DynamicImage,
    request: u64,
}
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn decode_frame(bytes: &[u8]) -> anyhow::Result<Frame> {
    ensure!(
        bytes.len() >= 20 && &bytes[..4] == b"WFF1",
        "invalid frame header"
    );
    let (w, h) = (u32_at(bytes, 4), u32_at(bytes, 8));
    ensure!(
        w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PIXELS,
        "invalid frame size"
    );
    ensure!(
        bytes.len() == 20 + w as usize * h as usize * 4,
        "truncated frame"
    );
    let request = u64::from(u32_at(bytes, 12)) | (u64::from(u32_at(bytes, 16)) << 32);
    let image = RgbaImage::from_raw(w, h, bytes[20..].to_vec()).context("invalid RGBA frame")?;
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
    let n = sequence.fetch_add(1, Ordering::SeqCst) + 1;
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
    let visible = fs::read_dir(dir)?
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("hud-"));
    let pending = fs::read_to_string(dir.join("capture"))
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|n| n != 0);
    clear_huds(dir);
    // Invalidate any OCR already in flight, even when closing.
    let n = sequence.fetch_add(1, Ordering::SeqCst) + 1;
    let value = if visible || pending {
        "0".to_owned()
    } else {
        n.to_string()
    };
    atomic_write(&dir.join("capture"), value.as_bytes())?;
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
    frame: &Frame,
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
        lib::ocr::reward_image_to_items_scaled(items, frame.image.clone(), detection, ui_scale)?;
    if rewards.is_empty() {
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
        .filter_map(|i| i.platinum)
        .fold(0.0, f32::max);
    for (index, item) in rewards.iter().enumerate() {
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
            format!("Vaulted: {}", item.vaulted),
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
    Ok(Some(bytes))
}

async fn start_portal(
    session: &Path,
    sequence: &Arc<AtomicU64>,
    args: &Args,
) -> anyhow::Result<()> {
    super::portal::init().await?;
    let (session, sequence, trigger, id) = (
        session.to_owned(),
        sequence.clone(),
        args.shortcut.trigger.clone(),
        args.shortcut.id.clone(),
    );
    tokio::spawn(async move {
        let settings = bin::ShortcutSettings {
            id: &id,
            preferred_trigger: &trigger,
        };
        if let Err(e) = bin::portal_shortcut(settings, || {
            if let Err(e) = toggle(&session, &sequence) {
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
    ensure!(
        !args.command.is_empty(),
        "--overlay-method game requires -- COMMAND [ARGS...]"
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
    // A missing EE.log does not disable manual capture or delay launching the game.
    let log = bin::watcher::get_default_ee_log_path();
    if log.exists() {
        let (session, sequence) = (session.clone(), sequence.clone());
        std::thread::spawn(move || {
            let capture_dir = session.clone();
            let close_dir = session.clone();
            let close_sequence = sequence.clone();
            if let Err(e) = bin::watcher::log_watcher(
                log,
                move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    if let Err(e) = request_capture(&capture_dir, &sequence) {
                        warn!("{e:#}");
                    }
                },
                move || {
                    close_sequence.fetch_add(1, Ordering::SeqCst);
                    clear_huds(&close_dir);
                    let _ = atomic_write(&close_dir.join("capture"), b"0");
                },
            ) {
                warn!("EE.log watcher: {e:#}");
            }
        });
    }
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
    child
        .args(&args.command[1..])
        .env("WFFP_HUD", "1")
        .env("WFFP_SESSION", &session)
        .env("WFFP_GAME_SHORTCUT", shortcut)
        .env("WFFP_HOTKEY", &args.shortcut.trigger)
        .env("VK_INSTANCE_LAYERS", layers)
        .env("VK_LAYER_PATH", prepend_path(&layer, "VK_LAYER_PATH")?)
        .env(
            "VK_ADD_IMPLICIT_LAYER_PATH",
            prepend_path(&layer, "VK_ADD_IMPLICIT_LAYER_PATH")?,
        );
    let mut child = child.spawn().context("could not launch game command")?;
    let args = Arc::new(args);
    let mut interval = tokio::time::interval(Duration::from_millis(30));
    let mut toggles = HashMap::<PathBuf, String>::new();
    let mut frames = HashMap::<PathBuf, std::time::SystemTime>::new();
    let mut jobs: tokio::task::JoinSet<OcrResult> = tokio::task::JoinSet::new();
    let start = Instant::now();
    let mut attached = false;
    let mut warned = false;
    if args.now {
        request_capture(&session, &sequence)?;
    }
    let status = loop {
        tokio::select! {
            status = child.wait() => break status?,
            signal = tokio::signal::ctrl_c() => {
                signal?;
                let _ = child.start_kill();
                break child.wait().await?;
            }
            Some(result) = jobs.join_next(), if !jobs.is_empty() => {
                match result {
                    Ok((pid,request,result)) if sequence.load(Ordering::SeqCst) == request => {
                        match result {
                            Ok(Some(bytes)) => atomic_write(&session.join(format!("hud-{pid}")),&bytes)?,
                            empty_or_error => {
                                if let Err(e)=empty_or_error { warn!("Game OCR: {e:#}"); }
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
                    warn!("No Vulkan swapchain attached yet. Check the game's Vulkan layer log and 32/64-bit installation; OpenGL and native Windows graphics are not supported."); warned=true;
                }
                for entry in fs::read_dir(&session)?.flatten() {
                    let path = entry.path(); let name = entry.file_name(); let name = name.to_string_lossy();
                    if name.starts_with("layer-") { attached=true; }
                    if name.starts_with("wayland-") && args.game_shortcut == "auto" && !portal_started {
                        start_portal(&session,&sequence,&args).await?;
                        portal_started=true;
                    }
                    if name.starts_with("toggle-") && !name.contains('.') {
                        let value = fs::read_to_string(&path)?;
                        if toggles.get(&path) != Some(&value) { toggles.insert(path.clone(),value); toggle(&session,&sequence)?; }
                    }
                    if let Some(pid) = name.strip_prefix("frame-").filter(|s| s.chars().all(|c| c.is_ascii_digit())) {
                        let modified=entry.metadata()?.modified()?;
                        if frames.get(&path) == Some(&modified) || !jobs.is_empty() { continue; }
                        frames.insert(path.clone(),modified);
                        let metadata=entry.metadata()?;
                        if metadata.len() > 20+MAX_PIXELS*4 { warn!("oversized layer frame ignored"); continue; }
                        let frame=match fs::read(&path).context("read game frame").and_then(|bytes|decode_frame(&bytes)) {
                            Ok(frame)=>frame,
                            Err(e)=>{warn!("Ignoring invalid layer frame: {e:#}");continue;}
                        };
                        if frame.request != sequence.load(Ordering::SeqCst) { continue; }
                        let (args,items,font,pid)=(args.clone(),items.clone(),font.clone(),pid.to_owned());
                        jobs.spawn_blocking(move || {
                            let bytes=render_hud(&frame,&args,&items,&font);
                            (pid,frame.request,bytes)
                        });
                    }
                }
            }
        }
    };
    clear_huds(&session);
    jobs.shutdown().await;
    drop(dir);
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
        for (width, height, ui) in [(1920, 1080, 1.0), (2560, 1440, 0.8), (3840, 2160, 1.0)] {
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
            let frame = Frame {
                image: screenshot.into(),
                request: 1,
            };
            let hud = render_hud(&frame, &args, &items, &font)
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
