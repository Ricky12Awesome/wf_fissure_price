//! The game backend never creates a surface or requests a desktop screenshot.
//! A private directory carries immutable, atomically replaced RGBA messages to
//! the in-process Vulkan layer. OCR, fonts and price lookups stay outside the game.
mod choice;
mod debug;
mod screen;

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ab_glyph::FontArc;
use anyhow::{Context, bail, ensure};
use bin::args::Args;
use bin::cache::GameItems;
use bin::hud::{self, draw_text, load_font, position, text_width};
use bin::inventory::{Inventory, MissionInventory, Pickup};
use bin::watcher::RewardEvent;
use choice::Choice;
use debug::Recorder;
use image::{DynamicImage, GenericImageView, Rgba, RgbaImage};
use lib::config::GameShortcut;
use lib::last_seen::{GameDisplay, LastSeen};
use lib::theme::DefaultThemes;
use lib::wfinfo::Items;
use log::{debug, error, info, warn};
use screen::{Change, Screen, Title};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::{JoinError, JoinSet};

struct Hud {
    bytes: Vec<u8>,
    slots: Vec<Option<Pickup>>,
    /// What Warframe seems to use, whatever the settings say.
    theme: Option<DefaultThemes>,
    /// How many reward names could be read, and how many could not.
    read: usize,
    missing: usize,
}

struct OcrResult {
    pid: String,
    request: u64,
    hud: anyhow::Result<Option<Hud>>,
    /// The captured frame, if debug pictures were asked for.
    picture: Option<DynamicImage>,
}

/// Gives the rewards time to appear after the title. If that is not enough, the
/// capture is repeated.
const TITLE_CAPTURE_DELAY: Duration = Duration::from_millis(1000);
const RETRY_DELAY: Duration = Duration::from_millis(500);
/// Some rewards never have a name, for example with fewer than three players.
const MAX_INCOMPLETE_RETRIES: u32 = 3;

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
    /// The latest one that was started.
    request: u64,
}

impl AutomaticCapture {
    fn schedule(&mut self, sequence: u64, at: Instant) {
        // The title and EE.log can both ask for the same screen.
        if self
            .pending
            .is_none_or(|(earlier, scheduled)| scheduled != sequence || at < earlier)
        {
            self.pending = Some((at, sequence));
        }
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
struct Region<'a> {
    x: u32,
    y: u32,
    pixels: image::ImageBuffer<Rgba<u8>, &'a [u8]>,
}

struct Capture<'a> {
    width: u32,
    height: u32,
    request: u64,
    regions: Vec<Region<'a>>,
}

// Selection samples use the regions directly without allocating a full frame.
fn parse_capture(bytes: &[u8]) -> anyhow::Result<Capture<'_>> {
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
    let mut regions = Vec::new();
    if &bytes[..4] == b"WFF1" {
        ensure!(
            bytes.len() == 20 + w as usize * h as usize * 4,
            "truncated frame"
        );
        regions.push(Region {
            x: 0,
            y: 0,
            pixels: image::ImageBuffer::from_raw(w, h, &bytes[20..])
                .context("invalid RGBA frame")?,
        });
    } else {
        // WFF2: original dimensions/request, region count, then interleaved
        // x/y/w/h + tightly packed RGBA data. Validate before allocating a frame.
        ensure!(bytes.len() >= 24, "truncated region header");
        let count = u32_at(bytes, 20);
        ensure!((1..=4).contains(&count), "invalid capture region count");
        let mut offset = 24;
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
            regions.push(Region {
                x,
                y,
                pixels: image::ImageBuffer::from_raw(rw, rh, &bytes[offset..offset + length])
                    .context("invalid RGBA region")?,
            });
            offset += length;
        }
        ensure!(offset == bytes.len(), "trailing capture data");
    }
    Ok(Capture {
        width: w,
        height: h,
        request,
        regions,
    })
}

fn decode_frame(bytes: &[u8]) -> anyhow::Result<Frame> {
    let capture = parse_capture(bytes)?;
    // Reconstruct the original coordinates for the OCR crop geometry.
    let mut image = RgbaImage::new(capture.width, capture.height);
    for region in capture.regions {
        image::imageops::replace(&mut image, &region.pixels, region.x.into(), region.y.into());
    }
    Ok(Frame {
        image: image.into(),
        request: capture.request,
    })
}

fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("no parent directory")?)?;
    temp.write_all(bytes)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
fn request_capture(dir: &Path, sequence: &mut u64, kind: CaptureKind) -> anyhow::Result<u64> {
    *sequence += 1;
    if kind == CaptureKind::ThemeTest {
        atomic_write(&dir.join("test-capture"), sequence.to_string().as_bytes())?;
    } else {
        let _ = fs::remove_file(dir.join("test-capture"));
    }
    atomic_write(&dir.join("capture"), sequence.to_string().as_bytes())?;
    Ok(*sequence)
}
// The layer reads a missing request as idle, so closing also works on a full disk.
fn end_capture(dir: &Path) -> anyhow::Result<()> {
    let path = dir.join("capture");
    atomic_write(&path, b"0").or_else(|_| Ok(fs::remove_file(path)?))
}
fn capture_pending(dir: &Path) -> bool {
    fs::read_to_string(dir.join("capture"))
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|n| n != 0)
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
fn toggle(dir: &Path, sequence: &mut u64, kind: CaptureKind) -> anyhow::Result<()> {
    let visible = fs::read_dir(dir)?
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("hud-"));
    if (visible || capture_pending(dir)) && capture_kind(dir, *sequence) == kind {
        // Invalidate any OCR already in flight, even when closing.
        *sequence += 1;
        clear_huds(dir);
        let _ = fs::remove_file(dir.join("test-capture"));
        end_capture(dir)
    } else {
        clear_huds(dir);
        request_capture(dir, sequence, kind).map(drop)
    }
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
fn render_hud(
    frame: Frame,
    args: &Args,
    items: &Items,
    font: &FontArc,
    inventory: Option<&Inventory>,
) -> anyhow::Result<Option<Hud>> {
    let (fw, fh) = (frame.image.width(), frame.image.height());
    let ui_scale = lib::util::get_scale(&frame.image)? * args.game_ui_scale;
    ensure!(
        960.0 * ui_scale <= fw as f32 && 460.0 * ui_scale <= fh as f32,
        "reward UI extends outside the captured frame at this UI scale"
    );
    let themes = bin::themes(
        args.overlay.theme,
        &args.misc.detection_method,
        &frame.image,
        ui_scale,
        inventory.and_then(|inventory| inventory.theme),
    );
    let (rewards, detected_theme) =
        lib::ocr::reward_image_to_slots_scaled(items, frame.image, themes.detection, ui_scale)?;
    if rewards.iter().all(Option::is_none) {
        return Ok(None);
    }
    let theme = themes.cards.unwrap_or(detected_theme);
    for item in rewards.iter().flatten() {
        info!("Detected reward: {}", item.name);
    }
    let scale = args.overlay.scale.unwrap_or(ui_scale);
    let panel = hud::render_with_inventory(&rewards, theme, font, scale, (fw, fh), inventory)?;
    let slots = rewards
        .iter()
        .map(|item| inventory?.pickup(item.as_ref()?))
        .collect();
    let read = rewards.iter().flatten().count();
    Ok(Some(Hud {
        bytes: encode_hud(panel, (fw, fh), args, scale),
        slots,
        theme: themes.on_screen.and_then(DefaultThemes::from_theme),
        read,
        missing: rewards.len() - read,
    }))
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

fn render_test_hud(frame: &Frame, args: &Args, font: &FontArc) -> anyhow::Result<Option<Hud>> {
    let ui_scale = lib::util::get_scale(&frame.image)? * args.game_ui_scale;
    let scale = args.overlay.scale.unwrap_or(ui_scale);
    ensure!(
        scale.is_finite() && scale > 0.0 && scale <= 12.0,
        "invalid HUD scale"
    );
    let mut theme = None;
    let lines = match lib::ocr::detect_header_theme(&frame.image, ui_scale) {
        Ok(report) => {
            theme = report
                .theme
                .as_deref()
                .and_then(|name| DefaultThemes::ALL.into_iter().find(|t| t.name == name))
                // Rewards have less to go by, so there the white ones look alike.
                .filter(|theme| theme.primary.saturation > 0.0);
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
    Ok(Some(Hud {
        bytes: encode_hud(panel, (fw, fh), args, scale),
        slots: vec![],
        theme,
        read: 0,
        missing: 0,
    }))
}

/// Portal failures only cost the shortcut, never the game or automatic capture.
fn start_portal(args: &Args, shortcuts: UnboundedSender<CaptureKind>) {
    let (trigger, test_trigger, id) = (
        args.shortcut.trigger.clone(),
        args.test_shortcut_trigger.clone(),
        args.shortcut.id.clone(),
    );
    tokio::spawn(async move {
        let test_id = bin::theme_test_id(&id);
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
        let result = async {
            super::portal::init().await?;
            bin::portal_shortcuts(&settings, |activated| {
                let _ = shortcuts.send(if activated == test_id {
                    CaptureKind::ThemeTest
                } else {
                    CaptureKind::Rewards
                });
            })
            .await
        };
        if let Err(e) = result.await {
            error!("Portal shortcuts are unavailable: {e:#}");
        }
    });
}

/// Owns all capture state. Shortcuts, log events and OCR results are handled one
/// at a time, so a finished result can never slip in behind a cancellation.
struct HudSession {
    dir: PathBuf,
    args: Arc<Args>,
    items: GameItems,
    font: Arc<FontArc>,
    shortcuts: UnboundedSender<CaptureKind>,
    sequence: u64,
    automatic: AutomaticCapture,
    mission: MissionInventory,
    selecting: bool,
    choice: Option<Choice>,
    screen: Screen,
    /// The title was recognized since EE.log last reported the end of a selection.
    recognized: bool,
    titles: JoinSet<anyhow::Result<Title>>,
    /// How often prices that cover only some of the rewards were read again.
    retries: u32,
    /// The request whose prices are on display, and how many rewards they cover.
    shown: Option<(u64, usize)>,
    recorder: Option<Recorder>,
    jobs: JoinSet<OcrResult>,
    toggles: HashMap<PathBuf, String>,
    frames: HashMap<PathBuf, std::time::SystemTime>,
    portal_started: bool,
    capture_on_ready: bool,
    start: Instant,
    attached: bool,
    warned: bool,
    display: Option<GameDisplay>,
    last_seen: Option<PathBuf>,
}

impl HudSession {
    fn new(
        dir: PathBuf,
        args: Arc<Args>,
        items: GameItems,
        font: Arc<FontArc>,
        shortcuts: UnboundedSender<CaptureKind>,
        last_seen: Option<PathBuf>,
    ) -> Self {
        Self {
            dir,
            items,
            font,
            shortcuts,
            sequence: 0,
            automatic: AutomaticCapture::default(),
            mission: MissionInventory::default(),
            selecting: false,
            choice: None,
            screen: Screen::default(),
            recognized: false,
            titles: JoinSet::new(),
            retries: 0,
            shown: None,
            recorder: args.debug_dir.clone().map(Recorder::new),
            jobs: JoinSet::new(),
            toggles: HashMap::new(),
            frames: HashMap::new(),
            portal_started: false,
            capture_on_ready: args.now,
            start: Instant::now(),
            attached: false,
            warned: false,
            display: None,
            last_seen,
            args,
        }
    }

    /// Runs until `stop` closes. An error means the HUD cannot continue; failures
    /// of single actions, such as a full disk, are reported and retried on demand.
    async fn run(
        mut self,
        mut events: UnboundedReceiver<RewardEvent>,
        mut shortcuts: UnboundedReceiver<CaptureKind>,
        mut stop: oneshot::Receiver<()>,
    ) -> anyhow::Result<()> {
        if self.args.game_shortcut == GameShortcut::Portal {
            self.start_portal();
        }
        if let Err(e) = self.watch_title() {
            warn!("Cannot watch the screen title, relying on EE.log: {e:#}");
        }
        let mut interval = tokio::time::interval(Duration::from_millis(30));
        let result = loop {
            let action = tokio::select! {
                biased;
                _ = &mut stop => break Ok(()),
                Some(event) = events.recv() => self.reward_event(event),
                Some(kind) = shortcuts.recv() => self.toggle(kind),
                _ = tokio::time::sleep_until(self.automatic.deadline().into()), if self.automatic.pending.is_some() => {
                    self.automatic_capture()
                }
                Some(result) = self.jobs.join_next(), if !self.jobs.is_empty() => self.finish_ocr(result),
                Some(result) = self.titles.join_next(), if !self.titles.is_empty() => self.finish_title(result),
                _ = interval.tick() => match self.poll() {
                    Ok(()) => Ok(()),
                    // The layer can no longer reach us, and never will again.
                    Err(e) => break Err(e).context("lost the HUD session directory"),
                },
            };
            if let Err(e) = action {
                warn!("Reward HUD: {e:#}");
            }
        };
        self.jobs.shutdown().await;
        self.titles.shutdown().await;
        let _ = fs::remove_file(self.dir.join("watch"));
        result
    }

    fn start_portal(&mut self) {
        start_portal(&self.args, self.shortcuts.clone());
        self.portal_started = true;
    }

    fn toggle(&mut self, kind: CaptureKind) -> anyhow::Result<()> {
        // The theme test only reads the menu header, so it needs no item data.
        if kind == CaptureKind::Rewards && self.items.borrow().is_none() {
            warn!("Cannot capture rewards: no price or item data is available yet");
            return Ok(());
        }
        // Without prices on display, the player wants them, not to cancel reading them.
        if kind == CaptureKind::Rewards
            && self.screen.open
            && self.automatic.request == self.sequence
            && self.shown() == 0
            && capture_pending(&self.dir)
        {
            debug!("Shortcut ignored: the rewards are already being read");
            return Ok(());
        }
        let result = toggle(&self.dir, &mut self.sequence, kind);
        if kind == CaptureKind::Rewards {
            self.screen.dismissed = self.screen.open && !capture_pending(&self.dir);
        }
        result
    }

    /// Closes the HUD and cancels every capture that has not produced one yet.
    fn hide(&mut self) -> anyhow::Result<()> {
        self.automatic.pending = None;
        self.sequence += 1;
        clear_huds(&self.dir);
        end_capture(&self.dir)
    }

    /// The layer samples the title for as long as this file exists.
    fn watch_title(&self) -> anyhow::Result<()> {
        let interval = self.screen.interval_ms().to_string();
        atomic_write(&self.dir.join("watch"), interval.as_bytes())
    }

    fn finish_title(
        &mut self,
        result: Result<anyhow::Result<Title>, JoinError>,
    ) -> anyhow::Result<()> {
        let title = match result.map_err(Into::into).flatten() {
            Ok(title) => title,
            Err(e) => {
                // It would fail again for every sample.
                let _ = fs::remove_file(self.dir.join("watch"));
                return Err(e).context("cannot read the screen title, relying on EE.log");
            }
        };
        let change = self.screen.update(lib::ocr::is_reward_title(&title.text));
        if change == Some(Change::Opened) {
            debug!("Reward screen recognized by its title {:?}", title.text);
        }
        if change.is_some() {
            // At worst the interval stays as it is.
            let _ = self.watch_title();
        }
        if let Some(recorder) = &mut self.recorder {
            recorder.title(title);
        }
        match change {
            Some(Change::Opened) => {
                self.recognized = true;
                self.retries = 0;
                if capture_pending(&self.dir) {
                    debug!("Automatic reward capture skipped: capture/HUD already active");
                } else {
                    self.automatic
                        .schedule(self.sequence, Instant::now() + TITLE_CAPTURE_DELAY);
                }
            }
            Some(Change::Closed) => {
                debug!("Reward screen title is gone");
                if let Some(recorder) = &mut self.recorder {
                    recorder.save_titles("closed");
                }
                // Not while the theme test is on display.
                if !capture_pending(&self.dir)
                    || capture_kind(&self.dir, self.sequence) == CaptureKind::Rewards
                {
                    let tracked = self.sequence;
                    let hidden = self.hide();
                    // EE.log may still report that the selection ended normally.
                    if let Some(choice) = &mut self.choice
                        && choice.request == tracked
                    {
                        choice.request = self.sequence;
                    }
                    hidden?;
                }
            }
            None => {}
        }
        Ok(())
    }

    /// The rewards can appear a while after the title, or be hidden behind a menu.
    /// Keep trying for as long as the title says that they should be there.
    fn retry(&mut self, nothing: bool) {
        if self.screen.open && (nothing || self.retries < MAX_INCOMPLETE_RETRIES) {
            self.retries = if nothing { 0 } else { self.retries + 1 };
            self.automatic
                .schedule(self.sequence, Instant::now() + RETRY_DELAY);
            debug!("Not all reward names are readable yet, trying again");
        }
    }

    /// Rewards covered by the prices on display.
    fn shown(&self) -> usize {
        self.shown
            .filter(|(request, _)| *request == self.sequence)
            .map_or(0, |(_, rewards)| rewards)
    }

    fn reward_event(&mut self, event: RewardEvent) -> anyhow::Result<()> {
        match event {
            RewardEvent::Ready => {
                self.selecting = true;
                if capture_pending(&self.dir) {
                    debug!("Automatic reward capture skipped: capture/HUD already active");
                } else if self.screen.dismissed {
                    debug!("Automatic reward capture skipped: closed by the player");
                } else {
                    self.automatic.schedule(
                        self.sequence,
                        Instant::now() + bin::watcher::AUTO_CAPTURE_DELAY,
                    );
                    debug!("Automatic reward capture scheduled after 1500 ms");
                }
            }
            RewardEvent::Selected | RewardEvent::Closed | RewardEvent::MissionReset => {
                if event == RewardEvent::MissionReset {
                    self.mission = MissionInventory::default();
                    self.choice = None;
                    if !self.selecting {
                        return Ok(());
                    }
                }
                if self.selecting && !self.recognized {
                    debug!("EE.log reported a reward screen whose title was not recognized");
                    if let Some(recorder) = &mut self.recorder {
                        recorder.save_titles("missed");
                    }
                }
                self.recognized = false;
                self.selecting = false;
                if let Some(tracked) = self.choice.take()
                    && event == RewardEvent::Selected
                    && tracked.request == self.sequence
                    && let Some(pickup) = tracked.finish(self.args.game_ui_scale)
                {
                    self.mission.record(pickup);
                    debug!("Recorded selected reward for this mission");
                }
                self.hide()?;
                debug!("Reward selection closed; cancelled automatic capture and HUD");
            }
        }
        Ok(())
    }

    fn automatic_capture(&mut self) -> anyhow::Result<()> {
        if !self.automatic.take_due(self.sequence, Instant::now()) {
            debug!("Automatic reward capture cancelled by manual action");
        } else if self.items.borrow().is_none() {
            debug!("Automatic reward capture skipped: no price or item data yet");
            self.retry(true);
        } else {
            // Prices that cover only some of the rewards stay up while reading again.
            let shown = self.shown();
            if shown == 0 {
                clear_huds(&self.dir);
            }
            let request = request_capture(&self.dir, &mut self.sequence, CaptureKind::Rewards)?;
            self.automatic.request = request;
            if shown > 0 {
                self.shown = Some((request, shown));
                if let Some(choice) = &mut self.choice {
                    choice.follow(request);
                }
            }
            debug!("Automatic reward capture requested: request={request}");
        }
        Ok(())
    }

    fn finish_ocr(&mut self, result: Result<OcrResult, JoinError>) -> anyhow::Result<()> {
        let OcrResult {
            pid,
            request,
            hud: result,
            picture,
        } = result.context("game OCR worker")?;
        if let (Some(recorder), Some(picture)) = (&mut self.recorder, picture) {
            let outcome = match &result {
                Ok(Some(hud)) => format!("{}of{}", hud.read, hud.read + hud.missing),
                Ok(None) => "unreadable".into(),
                Err(_) => "failed".into(),
            };
            recorder.save(&format!("capture-{request}-{outcome}"), picture);
        }
        if request != self.sequence {
            debug!("Capture result dropped, request={request} was cancelled");
            return Ok(());
        }
        let shown = self.shown();
        match &result {
            Ok(Some(hud)) if hud.missing > 0 => self.retry(false),
            Ok(None) => self.retry(shown == 0),
            _ => {}
        }
        match result {
            // Reading again did not help. The prices on display are still correct.
            Ok(Some(hud)) if shown > 0 && hud.read <= shown => return Ok(()),
            Ok(None) | Err(_) if shown > 0 => return Ok(()),
            Ok(Some(hud)) => {
                if let Some(theme) = hud.theme {
                    bin::remember(self.last_seen.as_deref(), |seen| seen.saw_theme(theme));
                }
                // A manual capture can precede the buffered Ready line.
                // Only a subsequent Ready/Selected cycle can credit it.
                if hud.slots.iter().any(Option::is_some) {
                    match Choice::start(&self.dir, &pid, request, hud.slots) {
                        Ok(tracked) => self.choice = Some(tracked),
                        Err(e) => warn!("Cannot track relic choice: {e:#}"),
                    }
                }
                match atomic_write(&self.dir.join(format!("hud-{pid}")), &hud.bytes) {
                    Ok(()) => {
                        self.shown = Some((request, hud.read));
                        return Ok(());
                    }
                    Err(e) => warn!("Cannot show the reward HUD: {e:#}"),
                }
            }
            Ok(None) => {}
            Err(e) => warn!("Game OCR: {e:#}"),
        }
        debug!("No reward HUD produced for request={request}");
        end_capture(&self.dir)
    }

    /// Reads what the layer left in the session directory. Files can be replaced
    /// or removed at any time, so only losing the directory itself is an error.
    fn poll(&mut self) -> std::io::Result<()> {
        if self.capture_on_ready && self.items.borrow().is_some() {
            self.capture_on_ready = false;
            if let Err(e) = request_capture(&self.dir, &mut self.sequence, CaptureKind::Rewards) {
                warn!("Cannot request a capture: {e:#}");
            }
        }
        if let Some(tracked) = &mut self.choice {
            if tracked.request == self.sequence {
                tracked.sample(self.args.game_ui_scale);
            } else {
                self.choice = None;
            }
        }
        if !self.attached && !self.warned && self.start.elapsed() > Duration::from_secs(20) {
            warn!(
                "No supported Vulkan swapchain attached yet; the game's launcher may still be open. If the game is running, check the Vulkan layer log for swapchain rejection details or installation problems."
            );
            self.warned = true;
        }
        let (mut attached, mut wayland) = (false, false);
        for entry in fs::read_dir(&self.dir)?.flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            let name = name.to_string_lossy();
            if name.starts_with("layer-") {
                attached = true;
            } else if name.starts_with("wayland-") {
                wayland = true;
                if self.args.game_shortcut == GameShortcut::Auto && !self.portal_started {
                    self.start_portal();
                }
            } else if name.contains('.') {
                // An unfinished atomic write.
            } else if name.starts_with("toggle-") {
                self.layer_toggle(path, CaptureKind::Rewards);
            } else if name.starts_with("test-toggle-") {
                self.layer_toggle(path, CaptureKind::ThemeTest);
            } else if let Some(pid) = name.strip_prefix("frame-") {
                self.layer_frame(path, pid);
            } else if name.starts_with("title-") {
                self.layer_title(path);
            }
        }
        self.attached |= attached;
        // The layer announces Wayland first, and nothing at all for X11.
        let display = match (wayland, attached) {
            (true, _) => Some(GameDisplay::Wayland),
            (false, true) => Some(GameDisplay::X11),
            (false, false) => None,
        };
        if display.is_some() && display != self.display {
            self.display = display;
            bin::remember(self.last_seen.as_deref(), |seen| seen.display = display);
        }
        Ok(())
    }

    fn layer_toggle(&mut self, path: PathBuf, kind: CaptureKind) {
        let Ok(value) = fs::read_to_string(&path) else {
            return;
        };
        if self.toggles.get(&path) == Some(&value) {
            return;
        }
        self.toggles.insert(path, value);
        if let Err(e) = self.toggle(kind) {
            warn!("Cannot toggle the HUD: {e:#}");
        }
    }

    fn layer_title(&mut self, path: PathBuf) {
        let Ok(modified) = fs::metadata(&path).and_then(|m| m.modified()) else {
            return;
        };
        if self.frames.get(&path) == Some(&modified) || !self.titles.is_empty() {
            return;
        }
        if self.frames.insert(path.clone(), modified).is_none() {
            debug!("Watching the screen title to recognize the reward screen");
        }
        let ui = self.args.game_ui_scale;
        self.titles
            .spawn_blocking(move || Title::read(&fs::read(&path)?, ui));
    }

    fn layer_frame(&mut self, path: PathBuf, pid: &str) {
        let Ok((length, modified)) = fs::metadata(&path).and_then(|m| Ok((m.len(), m.modified()?)))
        else {
            return;
        };
        if self.frames.get(&path) == Some(&modified) || !self.jobs.is_empty() {
            return;
        }
        self.frames.insert(path.clone(), modified);
        if length > 24 + 4 * 16 + MAX_PIXELS * 4 {
            warn!("oversized layer frame ignored");
            return;
        }
        let read_start = Instant::now();
        let frame = match fs::read(&path)
            .context("read game frame")
            .and_then(|bytes| decode_frame(&bytes))
        {
            Ok(frame) => frame,
            Err(e) => {
                warn!("Ignoring invalid layer frame: {e:#}");
                return;
            }
        };
        debug!(
            "Frame read/decode timing: request={}, {:.2} ms, {length} bytes",
            frame.request,
            read_start.elapsed().as_secs_f64() * 1000.0
        );
        if frame.request != self.sequence {
            return;
        }
        let kind = capture_kind(&self.dir, frame.request);
        let inventory = match kind {
            CaptureKind::Rewards => self.mission.load(),
            CaptureKind::ThemeTest => None,
        };
        let (args, font, pid) = (self.args.clone(), self.font.clone(), pid.to_owned());
        let items = self.items.borrow().clone();
        let record = self.recorder.is_some() && kind == CaptureKind::Rewards;
        self.jobs.spawn_blocking(move || {
            let start = Instant::now();
            let request = frame.request;
            let picture = record.then(|| frame.image.clone());
            let hud = match kind {
                CaptureKind::Rewards => items
                    .context("no price or item data")
                    .and_then(|items| render_hud(frame, &args, &items, &font, inventory.as_ref())),
                CaptureKind::ThemeTest => render_test_hud(&frame, &args, &font),
            };
            debug!(
                "OCR/HUD timing: request={request}, {:.2} ms",
                start.elapsed().as_secs_f64() * 1000.0
            );
            OcrResult {
                pid,
                request,
                hud,
                picture,
            }
        });
    }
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
    let font = Arc::new(load_font(args.game_font.as_deref())?);
    let items = bin::cache::game_items(args.misc.prices.clone(), args.misc.filtered_items.clone());
    let dir = tempfile::Builder::new()
        .prefix("wffp-hud-")
        .tempdir_in(std::env::temp_dir())?;
    let session = dir.path().to_owned();
    let shortcut = match args.game_shortcut {
        // The layer observes the game's display environment, which can differ
        // from this launcher under gamescope/Proton. A native Wayland surface
        // asks for the portal later, after it actually exists.
        GameShortcut::Auto => GameShortcut::X11,
        method => method,
    };
    // Deliver log transitions promptly; the HUD session owns the delayed capture,
    // so closes and manual shortcuts can cancel it while the delay is running.
    let (event_tx, event_rx) = unbounded_channel();
    let log = bin::watcher::ee_log_path(args.ee_log.as_deref());
    std::thread::spawn(move || {
        if let Err(e) = bin::watcher::watch_events(log, move |event| {
            let _ = event_tx.send(event);
        }) {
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
    // Hand-written shortcuts can have a spelling that the layer doesn't know.
    let hotkey = |shortcut: &str| {
        bin::normalize_shortcut(shortcut).unwrap_or_else(|err| {
            warn!("Shortcut {shortcut} may not work: {err:#}");
            shortcut.into()
        })
    };
    // Not killed on drop: only the player may end the game, not a failure here.
    let mut child = tokio::process::Command::new(&args.command[0]);
    if let Some(path) = &args.log {
        // Proton may redirect stderr again; the layer appends its own messages
        // directly to this absolute path, independent of the game's working directory.
        child.env("WFFP_LOG_FILE", std::env::current_dir()?.join(path));
    }
    child
        .args(&args.command[1..])
        .env("WFFP_HUD", "1")
        .env("WFFP_SESSION", &session)
        .env("WFFP_GAME_SHORTCUT", shortcut.as_str())
        .env("WFFP_HOTKEY", hotkey(&args.shortcut.trigger))
        .env("WFFP_TEST_HOTKEY", hotkey(&args.test_shortcut_trigger))
        .env("WFFP_GAME_COLOR_SPACE", args.game_color_space.as_str())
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

    // From here on the HUD is optional: it runs in its own task, whose errors and
    // panics are reported while the game keeps running.
    let (shortcut_tx, shortcut_rx) = unbounded_channel();
    let (stop, stopped) = oneshot::channel();
    let hud = HudSession::new(
        session.clone(),
        Arc::new(args),
        items,
        font,
        shortcut_tx,
        LastSeen::default_path(),
    );
    let hud = tokio::spawn(async move {
        let result = tokio::spawn(hud.run(event_rx, shortcut_rx, stopped)).await;
        clear_huds(&session);
        if let Err(e) = result.map_err(Into::into).flatten() {
            let _ = end_capture(&session);
            error!("Reward HUD disabled, the game keeps running: {e:#}");
        }
    });
    let status = tokio::select! {
        biased;
        status = child.wait() => status,
        Ok(()) = tokio::signal::ctrl_c() => {
            let _ = child.start_kill();
            child.wait().await
        }
    };
    drop(stop);
    let _ = hud.await;
    drop(dir);
    drop(ocr_session);
    let status = status.context("could not wait for the game")?;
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
        let delay = bin::watcher::AUTO_CAPTURE_DELAY;
        automatic.schedule(10, now + delay);
        assert!(!automatic.take_due(10, now + Duration::from_millis(1499)));
        assert!(automatic.take_due(10, now + Duration::from_millis(1500)));
        assert!(
            !automatic.take_due(10, now + Duration::from_secs(2)),
            "must fire once"
        );
        automatic.schedule(10, now + delay);
        assert!(
            !automatic.take_due(11, now + Duration::from_secs(2)),
            "manual capture supersedes automatic"
        );
        automatic.schedule(11, now + delay);
        automatic.pending = None;
        assert!(
            !automatic.take_due(12, now + Duration::from_secs(2)),
            "selection close cancels delay"
        );
        automatic.schedule(12, now + Duration::from_secs(3) + delay);
        automatic.schedule(12, now + Duration::from_secs(9));
        assert!(!automatic.take_due(12, now + Duration::from_millis(4499)));
        assert!(
            automatic.take_due(12, now + Duration::from_millis(4500)),
            "next cycle still activates"
        );
    }

    fn test_session(dir: &Path, items: Option<Items>) -> HudSession {
        let args = <Args as clap::Parser>::parse_from(["wffp-cli", "--overlay-method", "game"]);
        let font = load_font(args.game_font.as_deref()).unwrap();
        HudSession::new(
            dir.to_owned(),
            Arc::new(args),
            tokio::sync::watch::channel(items.map(Arc::new)).1,
            Arc::new(font),
            unbounded_channel().0,
            None,
        )
    }

    fn ocr_result(request: u64) -> Result<OcrResult, JoinError> {
        let hud = Hud {
            bytes: b"finished".to_vec(),
            slots: vec![],
            theme: Some(DefaultThemes::Equinox),
            read: 4,
            missing: 0,
        };
        Ok(OcrResult {
            pid: "1".into(),
            request,
            hud: Ok(Some(hud)),
            picture: None,
        })
    }

    #[test]
    fn finished_ocr_never_revives_a_cancelled_hud() {
        let dir = tempfile::tempdir().unwrap();
        let hud = dir.path().join("hud-1");
        let mut session = test_session(dir.path(), Some(Items::default()));
        type Cancel = fn(&mut HudSession) -> anyhow::Result<()>;
        let cancels: [Cancel; 2] = [
            |session| session.toggle(CaptureKind::Rewards),
            |session| session.reward_event(RewardEvent::Closed),
        ];
        for cancel in cancels {
            session.toggle(CaptureKind::Rewards).unwrap();
            let request = session.sequence;
            cancel(&mut session).unwrap();
            session.finish_ocr(ocr_result(request)).unwrap();
            assert!(!hud.exists() && !capture_pending(dir.path()));

            session.toggle(CaptureKind::Rewards).unwrap();
            session.finish_ocr(ocr_result(session.sequence)).unwrap();
            assert!(hud.exists(), "a current result is still shown");
            cancel(&mut session).unwrap();
            assert!(!hud.exists() && !capture_pending(dir.path()));
        }
    }

    fn show_title(session: &mut HudSession, text: &str) {
        session
            .finish_title(Ok(Ok(Title {
                text: text.into(),
                image: image::RgbImage::new(1, 1),
            })))
            .unwrap();
    }

    #[test]
    fn the_title_leaves_other_captures_alone() {
        let dir = tempfile::tempdir().unwrap();
        let hud = dir.path().join("hud-1");
        let mut session = test_session(dir.path(), Some(Items::default()));

        // The player was faster.
        session.toggle(CaptureKind::Rewards).unwrap();
        show_title(&mut session, "VOID FISSURE/REWARDS");
        assert!(session.automatic.pending.is_none());
        session.finish_ocr(ocr_result(session.sequence)).unwrap();
        assert!(hud.exists());

        // The theme test is not about this screen, so it outlives it.
        session.toggle(CaptureKind::ThemeTest).unwrap();
        fs::write(&hud, "theme test").unwrap();
        for _ in 0..3 {
            show_title(&mut session, "");
        }
        assert!(!session.screen.open && hud.exists() && capture_pending(dir.path()));
    }

    #[test]
    fn an_unreadable_capture_is_repeated_only_while_the_title_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = test_session(dir.path(), Some(Items::default()));
        let unreadable = |session: &mut HudSession| {
            session.toggle(CaptureKind::Rewards).unwrap();
            let mut result = ocr_result(session.sequence).unwrap();
            result.hud = Ok(None);
            session.finish_ocr(Ok(result)).unwrap();
            assert!(!capture_pending(dir.path()));
            session.automatic.pending.take().is_some()
        };
        assert!(!unreadable(&mut session));
        show_title(&mut session, "VOID FISSURE/REWARDS");
        for _ in 0..10 {
            assert!(unreadable(&mut session));
        }
        show_title(&mut session, "");
        show_title(&mut session, "");
        assert!(!unreadable(&mut session));
    }

    #[test]
    fn the_shortcut_does_not_cancel_rewards_that_are_still_being_read() {
        let dir = tempfile::tempdir().unwrap();
        let hud = dir.path().join("hud-1");
        let mut session = test_session(dir.path(), Some(Items::default()));
        show_title(&mut session, "VOID FISSURE/REWARDS");
        session.automatic.pending = Some((Instant::now(), session.sequence));
        session.automatic_capture().unwrap();
        let request = session.sequence;
        session.toggle(CaptureKind::Rewards).unwrap();
        session.finish_ocr(ocr_result(request)).unwrap();
        assert!(hud.exists());
        session.toggle(CaptureKind::Rewards).unwrap();
        assert!(!hud.exists() && !capture_pending(dir.path()));
        session.reward_event(RewardEvent::Ready).unwrap();
        assert!(session.automatic.pending.is_none(), "reopened by the log");
        // Its own capture can still be cancelled.
        session.toggle(CaptureKind::Rewards).unwrap();
        session.toggle(CaptureKind::Rewards).unwrap();
        assert!(!capture_pending(dir.path()));
    }

    #[test]
    fn a_title_that_cannot_be_read_stops_the_samples() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("watch"), "500").unwrap();
        let mut session = test_session(dir.path(), Some(Items::default()));
        let result = Title::read(b"not a sample", 1.0).map(|_| unreachable!());
        assert!(session.finish_title(Ok(result)).is_err());
        assert!(!dir.path().join("watch").exists());
    }

    #[test]
    fn remembers_the_games_theme_and_display() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let path = state.path().join("last-seen.toml");
        let mut session = test_session(dir.path(), Some(Items::default()));
        session.last_seen = Some(path.clone());
        session.portal_started = true; // Not for real.
        session.poll().unwrap();
        assert!(!path.exists(), "the game hasn't shown anything yet");

        fs::write(dir.path().join("layer-1"), "1").unwrap();
        session.poll().unwrap();
        assert_eq!(LastSeen::read(&path).display, Some(GameDisplay::X11));
        fs::write(dir.path().join("wayland-2"), "1").unwrap();
        session.poll().unwrap();
        assert_eq!(LastSeen::read(&path).display, Some(GameDisplay::Wayland));

        session.toggle(CaptureKind::Rewards).unwrap();
        session.finish_ocr(ocr_result(session.sequence)).unwrap();
        let seen = LastSeen::read(&path);
        assert_eq!(seen.theme, Some(DefaultThemes::Equinox));
        assert_eq!(seen.display, Some(GameDisplay::Wayland));
    }

    #[test]
    fn theme_test_works_without_item_data() {
        let dir = tempfile::tempdir().unwrap();
        let mut session = test_session(dir.path(), None);
        session.toggle(CaptureKind::Rewards).unwrap();
        assert!(!capture_pending(dir.path()));
        // Exercise the layer's own shortcut path as well as the portal's.
        fs::write(dir.path().join("test-toggle-1"), "1").unwrap();
        session.poll().unwrap();
        assert!(capture_pending(dir.path()));
        assert!(capture_kind(dir.path(), session.sequence) == CaptureKind::ThemeTest);
        fs::write(dir.path().join("toggle-1"), "1").unwrap();
        session.poll().unwrap();
        assert!(
            capture_kind(dir.path(), session.sequence) == CaptureKind::ThemeTest,
            "an unavailable reward capture must not replace the theme test"
        );
        session.toggle(CaptureKind::ThemeTest).unwrap();
        assert!(!capture_pending(dir.path()));
    }

    #[tokio::test]
    async fn only_losing_the_session_directory_stops_the_hud() {
        let dir = tempfile::tempdir().unwrap();
        let session = test_session(dir.path(), Some(Items::default()));
        // Requests cannot be written while a directory occupies their path.
        fs::create_dir(dir.path().join("capture")).unwrap();
        let (events, event_rx) = unbounded_channel();
        let (shortcuts, shortcut_rx) = unbounded_channel();
        let (_stop, stopped) = oneshot::channel();
        let hud = tokio::spawn(session.run(event_rx, shortcut_rx, stopped));
        shortcuts.send(CaptureKind::Rewards).unwrap();
        events.send(RewardEvent::Closed).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!hud.is_finished(), "a failed action ended the HUD");
        fs::remove_dir(dir.path().join("capture")).unwrap();
        shortcuts.send(CaptureKind::Rewards).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(capture_pending(dir.path()), "the HUD did not recover");
        dir.close().unwrap();
        let error = tokio::time::timeout(Duration::from_secs(5), hud)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(format!("{error:#}").contains("session directory"));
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
        let font = load_font(args.game_font.as_deref()).unwrap();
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
        let mut sequence = 0;
        toggle(dir.path(), &mut sequence, CaptureKind::Rewards).unwrap();
        let reward_request = sequence;
        toggle(dir.path(), &mut sequence, CaptureKind::ThemeTest).unwrap();
        let test_request = sequence;
        assert!(test_request > reward_request);
        assert!(capture_kind(dir.path(), reward_request) == CaptureKind::Rewards);
        assert!(capture_kind(dir.path(), test_request) == CaptureKind::ThemeTest);
        fs::write(dir.path().join("hud-1"), b"test overlay").unwrap();
        toggle(dir.path(), &mut sequence, CaptureKind::ThemeTest).unwrap();
        assert!(sequence > test_request);
        assert!(!dir.path().join("hud-1").exists());
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "0");
        toggle(dir.path(), &mut sequence, CaptureKind::ThemeTest).unwrap();
        toggle(dir.path(), &mut sequence, CaptureKind::Rewards).unwrap();
        assert!(capture_kind(dir.path(), sequence) == CaptureKind::Rewards);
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
        let font = load_font(args.game_font.as_deref()).unwrap();
        let scale = lib::util::get_scale(&image).unwrap();
        let frame = decode_frame(&region_message(&image, 1, false, scale)).unwrap();
        let hud = render_test_hud(&frame, &args, &font).unwrap().unwrap();
        assert_eq!(hud.theme, Some(DefaultThemes::Equinox));
        let hud = hud.bytes;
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
        let font = load_font(args.game_font.as_deref()).unwrap();
        let scale = lib::util::get_scale(&image).unwrap();
        let frame = decode_frame(&region_message(&image, 1, false, scale)).unwrap();
        let hud = render_test_hud(&frame, &args, &font).unwrap().unwrap();
        assert_eq!(hud.theme, None);
        let hud = hud.bytes;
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
        let font = load_font(args.game_font.as_deref()).unwrap();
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
            let hud = render_hud(frame, &args, &items, &font, None)
                .unwrap()
                .expect("OCR should recognize the synthetic rewards")
                .bytes;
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
    fn toggle_cancels_ocr_before_a_hud_exists() {
        let dir = tempfile::tempdir().unwrap();
        let mut sequence = 0;
        toggle(dir.path(), &mut sequence, CaptureKind::Rewards).unwrap();
        toggle(dir.path(), &mut sequence, CaptureKind::Rewards).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "0");
        assert_eq!(sequence, 2);
        toggle(dir.path(), &mut sequence, CaptureKind::Rewards).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "3");
    }
    #[test]
    fn toggle_invalidates_pending_ocr_and_closes_without_recapture() {
        let dir = tempfile::tempdir().unwrap();
        let mut sequence = 0;
        toggle(dir.path(), &mut sequence, CaptureKind::Rewards).unwrap();
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "1");
        fs::write(dir.path().join("hud-1"), b"test").unwrap();
        toggle(dir.path(), &mut sequence, CaptureKind::Rewards).unwrap();
        assert_eq!(sequence, 2);
        assert_eq!(fs::read_to_string(dir.path().join("capture")).unwrap(), "0");
        assert!(!dir.path().join("hud-1").exists());
    }
}
