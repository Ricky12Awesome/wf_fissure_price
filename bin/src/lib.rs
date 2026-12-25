pub mod args;
pub mod cache;
pub mod geometry;
pub mod hud;
pub mod inventory;
pub mod overlay;
pub mod preview;
mod util;
pub mod watcher;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use image::DynamicImage;
use lib::config::{DetectionMethod, GeometryMethod};
use lib::last_seen::LastSeen;
use lib::ocr::reward_image_to_slots_scaled;
use lib::theme::{DEFAULT_THEMES, DefaultThemes, Theme};
use lib::util::{PIXEL_MARGIN_TOP, get_scale};
use lib::wfinfo::Items;
use log::{debug, warn};
use overlay::backend::{OverlayBackend, OverlayMethod, get_backend};
use overlay::{OverlayAnchor, OverlayConf, OverlayMargin};

use crate::overlay::Overlay;

#[derive(Debug, Clone)]
pub struct ShortcutSettings<'a> {
    pub id: &'a str,
    pub preferred_trigger: &'a str,
}

impl Default for ShortcutSettings<'_> {
    fn default() -> Self {
        Self {
            id: "wf_fissure_price_activate",
            preferred_trigger: "Home",
        }
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub enum X11Key {
    Mod(x11rb::protocol::xproto::ModMask),
    Keysym(xkbcommon::xkb::Keysym),
}

impl X11Key {
    pub fn to_mod(self) -> Option<x11rb::protocol::xproto::ModMask> {
        match self {
            X11Key::Mod(mod_mask) => Some(mod_mask),
            _ => None,
        }
    }

    pub fn to_keysym(self) -> Option<xkbcommon::xkb::Keysym> {
        match self {
            X11Key::Keysym(keysym) => Some(keysym),
            _ => None,
        }
    }
}

impl std::str::FromStr for X11Key {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        use x11rb::protocol::xproto::ModMask;
        use xkbcommon::xkb::keysyms::KEY_NoSymbol;
        use xkbcommon::xkb::{KEYSYM_CASE_INSENSITIVE, Keysym, keysym_from_name};

        let s = s.to_lowercase();

        match s.as_str() {
            // Modifiers
            "control" | "ctrl" => Ok(Self::Mod(ModMask::CONTROL)),
            "alt" | "m1" | "mod1" => Ok(Self::Mod(ModMask::M1)),
            "shift" => Ok(Self::Mod(ModMask::SHIFT)),
            "super" | "logo" | "meta" | "m4" | "mod4" => Ok(Self::Mod(ModMask::M4)),
            "m2" | "mod2" => Ok(Self::Mod(ModMask::M2)),
            "m3" | "mod3" => Ok(Self::Mod(ModMask::M3)),
            key => {
                let len = key.chars().size_hint().1.unwrap_or(0);
                let key = if len == 1 {
                    Keysym::from_char(key.chars().next().unwrap())
                } else {
                    keysym_from_name(key, KEYSYM_CASE_INSENSITIVE)
                };

                if key.raw() == KEY_NoSymbol {
                    Err(anyhow::anyhow!("{s} not a valid key"))
                } else {
                    Ok(Self::Keysym(key))
                }
            }
        }
    }
}

pub fn x11_shortcut_parser(
    shortcut: &str,
) -> anyhow::Result<(x11rb::protocol::xproto::ModMask, xkbcommon::xkb::Keysym)> {
    use std::str::FromStr;

    use x11rb::protocol::xproto::ModMask;

    use crate::util::SplitEveryOtherIterator;

    let mut keys = shortcut
        .split_every_other("+")
        .map(X11Key::from_str)
        .collect::<anyhow::Result<Vec<_>>>()?;

    keys.sort();

    let modifiers = keys
        .iter()
        .map_while(|key| key.to_mod())
        .fold(ModMask::from(0u8), |a, b| a | b);

    keys.retain(|key| matches!(key, X11Key::Keysym(_)));

    match keys.len() {
        1 => {
            let Some(key) = keys[0].to_keysym() else {
                return Err(anyhow::anyhow!("Not a key"));
            };

            Ok((modifiers, key))
        }
        0 => Err(anyhow::anyhow!("Not enough keys, must be exactly 1")),
        _ => Err(anyhow::anyhow!("Too many keys, must be exactly 1")),
    }
}

/// Spell a shortcut so that every shortcut source understands it, such as
/// "Ctrl+Page_Up" for "control+page_up". The Vulkan layer is the strictest one.
pub fn normalize_shortcut(shortcut: &str) -> anyhow::Result<String> {
    use x11rb::protocol::xproto::ModMask;

    let (modifiers, key) = x11_shortcut_parser(shortcut)?;
    let mut modifiers = u16::from(modifiers);
    let mut name = String::new();
    for (mask, modifier) in [
        (ModMask::CONTROL, "Ctrl+"),
        (ModMask::SHIFT, "Shift+"),
        (ModMask::M1, "Alt+"),
        (ModMask::M4, "Super+"),
    ] {
        let mask = u16::from(mask);
        if modifiers & mask != 0 {
            modifiers &= !mask;
            name.push_str(modifier);
        }
    }
    anyhow::ensure!(
        modifiers == 0,
        "only Ctrl, Shift, Alt and Super can be combined with a key"
    );
    name.push_str(match xkbcommon::xkb::keysym_get_name(key).as_str() {
        "Prior" => "Page_Up",
        "Next" => "Page_Down",
        key => key,
    });
    Ok(name)
}

/// The themes to use for an image of Warframe.
pub struct Themes<'a> {
    pub cards: Option<&'a Theme>,
    /// The one to recognize the rewards by.
    pub detection: Option<&'a Theme>,
    /// The one that Warframe seems to use.
    pub on_screen: Option<&'a Theme>,
}

/// `saved` is the theme in the [`inventory`], which can be outdated. It tells themes
/// apart that look the same where the theme is detected.
pub fn themes<'a>(
    overlay: Option<DefaultThemes>,
    detection: &'a DetectionMethod,
    image: &DynamicImage,
    scale: f32,
    saved: Option<DefaultThemes>,
) -> Themes<'a> {
    let on_screen = DEFAULT_THEMES
        .detect_theme(image, scale)
        .map(|theme| match saved {
            Some(saved) if saved.primary == theme.primary => saved.into(),
            _ => theme,
        });
    let cards = overlay.map(Into::into).or(on_screen);
    let detection = match detection {
        DetectionMethod::Auto => on_screen,
        DetectionMethod::Overlay => cards,
        DetectionMethod::Default(theme) => Some(&**theme),
        DetectionMethod::Custom(theme) => Some(theme),
    };
    Themes {
        cards,
        detection,
        on_screen,
    }
}

/// Tell the settings window about the game. Nothing else depends on it.
pub fn remember(path: Option<&Path>, change: impl FnOnce(&mut LastSeen)) {
    if let Some(path) = path
        && let Err(err) = LastSeen::update(path, change)
    {
        debug!("Could not write {}: {err}", path.display());
    }
}

/// Identifies WFFP to the desktop, which lists its global shortcuts under it.
pub const PORTAL_APP_ID: &str = "io.github.Ricky12Awesome.WFFissurePrice";

/// The global shortcut of the theme test, for the one that captures rewards.
pub fn theme_test_id(shortcut_id: &str) -> String {
    format!("{shortcut_id}_theme_test")
}

/// Every modifier state in which a shortcut should fire, as requested first.
///
/// X11 matches a grab's modifiers exactly and counts active lock keys, so those
/// need grabs of their own unless they are part of the shortcut.
fn x11_grab_masks(
    modifiers: x11rb::protocol::xproto::ModMask,
    num_lock: Option<x11rb::protocol::xproto::ModMask>,
) -> Vec<x11rb::protocol::xproto::ModMask> {
    use x11rb::protocol::xproto::ModMask;

    let mut masks = vec![modifiers];
    for lock in [Some(ModMask::LOCK), num_lock].into_iter().flatten() {
        if !masks.iter().any(|mask| *mask & lock == lock) {
            masks.extend(masks.clone().into_iter().map(|mask| mask | lock));
        }
    }
    masks
}

/// Find the modifier Num Lock is mapped to, which is not fixed by X11.
///
/// `modifiers` lists the keycodes of Shift, Lock, Control and Mod1 to Mod5, in
/// that order and with the same number of (possibly unused) entries for each.
fn x11_num_lock(
    modifiers: &[u8],
    num_lock_keycodes: &[u8],
) -> Option<x11rb::protocol::xproto::ModMask> {
    let keycodes_per_modifier = modifiers.len() / 8;
    modifiers
        .iter()
        .position(|keycode| num_lock_keycodes.contains(keycode))
        .map(|i| (1u16 << (i / keycodes_per_modifier)).into())
}

pub async fn x11_shortcut(
    settings: ShortcutSettings<'_>,
    callback: impl Fn(),
) -> anyhow::Result<()> {
    use x11rb::connection::Connection;
    use x11rb::errors::ReplyError;
    use x11rb::protocol::ErrorKind;
    use x11rb::protocol::xproto::*;
    use x11rb::rust_connection::RustConnection;
    use xkbcommon::xkb::keysyms::KEY_Num_Lock;

    let (conn, screen_num) = RustConnection::connect(None)?;
    let screen = &conn.setup().roots[screen_num];
    let min_keycode = conn.setup().min_keycode;
    let max_keycode = conn.setup().max_keycode;

    let mappings = conn
        .get_keyboard_mapping(min_keycode, max_keycode - min_keycode + 1)?
        .reply()?;

    let (modmask, keysym) = x11_shortcut_parser(settings.preferred_trigger)?;

    let keycodes = |keysym: u32| {
        mappings
            .keysyms
            .chunks(mappings.keysyms_per_keycode as usize)
            .enumerate()
            .filter(move |(_, keysyms)| keysyms.contains(&keysym))
            .map(|(i, _)| i as u8 + min_keycode)
    };

    let keycode = keycodes(keysym.raw())
        .next()
        .ok_or_else(|| anyhow::anyhow!("Couldn't find keycode for {keysym:?}"))?;

    let num_lock = x11_num_lock(
        &conn.get_modifier_mapping()?.reply()?.keycodes,
        &keycodes(KEY_Num_Lock).collect::<Vec<_>>(),
    );

    for (i, mask) in x11_grab_masks(modmask, num_lock).into_iter().enumerate() {
        let grab = conn.grab_key(
            false,
            screen.root,
            mask,
            keycode,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )?;

        let Err(error) = grab.check() else {
            continue;
        };
        let trigger = settings.preferred_trigger;
        let reason = match &error {
            ReplyError::X11Error(e) if e.error_kind == ErrorKind::Access => {
                "another program already uses it".to_string()
            }
            error => error.to_string(),
        };
        if i == 0 {
            anyhow::bail!("Could not grab shortcut {trigger}: {reason}");
        }
        warn!("Shortcut {trigger} will not work while {mask:?} is active: {reason}");
    }

    if let Err(error) = x11_detect_auto_repeat(&conn) {
        warn!("Holding {} may trigger it repeatedly: {error}", settings.preferred_trigger);
    }

    let mut held = false;
    loop {
        if x11_pressed(&conn.wait_for_event()?, keycode, &mut held) {
            callback();
        }
    }
}

/// Report a held key as repeated presses only. By default X11 also sends a release
/// before each one, which looks the same as pressing the key again.
fn x11_detect_auto_repeat(
    conn: &x11rb::rust_connection::RustConnection,
) -> Result<(), x11rb::errors::ReplyError> {
    use x11rb::protocol::xkb::{BoolCtrl, ConnectionExt, ID, PerClientFlag};

    let (flag, none) = (PerClientFlag::DETECTABLE_AUTO_REPEAT, BoolCtrl::default());
    conn.xkb_use_extension(1, 0)?.reply()?;
    conn.xkb_per_client_flags(ID::USE_CORE_KBD.into(), flag, flag, none, none, none)?
        .reply()?;
    Ok(())
}

/// Whether an event is a new press of the shortcut key. While it is held, X11 also
/// delivers its repeats and every other key to the program that grabbed it.
fn x11_pressed(event: &x11rb::protocol::Event, keycode: u8, held: &mut bool) -> bool {
    use x11rb::protocol::Event;

    match event {
        Event::KeyPress(key) if key.detail == keycode => !std::mem::replace(held, true),
        Event::KeyRelease(key) if key.detail == keycode => {
            *held = false;
            false
        }
        _ => false,
    }
}

pub async fn portal_shortcut(
    settings: ShortcutSettings<'_>,
    callback: impl Fn(),
) -> anyhow::Result<()> {
    portal_shortcuts(&[(settings, "Capture Warframe rewards")], |_| callback()).await
}

/// Bind related actions in one portal session, so the compositor can configure
/// both shortcuts together and activations are routed to the correct action.
pub async fn portal_shortcuts(
    settings: &[(ShortcutSettings<'_>, &str)],
    callback: impl Fn(&str),
) -> anyhow::Result<()> {
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
    use tokio_stream::StreamExt;

    let portal = GlobalShortcuts::new().await?;
    let session = portal.create_session().await?;
    let session_path: String = serde_json::from_value(serde_json::to_value(&session)?)?;

    let shortcuts = settings
        .iter()
        .map(|(settings, description)| {
            NewShortcut::new(settings.id, *description)
                .preferred_trigger(settings.preferred_trigger)
        })
        .collect::<Vec<_>>();
    let request = portal.bind_shortcuts(&session, &shortcuts, None).await?;

    let response = request.response()?;

    for sc in response.shortcuts() {
        debug!(
            "Shortcut bound: id = {}, description = {}, trigger_description = {:?}",
            sc.id(),
            sc.description(),
            sc.trigger_description(),
        );
    }

    let mut activated = portal.receive_activated().await?;

    while let Some(activation) = activated.next().await {
        if activation.session_handle().as_str() == session_path
            && settings
                .iter()
                .any(|(settings, _)| settings.id == activation.shortcut_id())
        {
            callback(activation.shortcut_id());
        }
    }

    Ok(())
}

pub async fn take_screenshot(method: GeometryMethod) -> anyhow::Result<DynamicImage> {
    use ashpd::desktop::screenshot::Screenshot;
    use std::time::Instant;

    let start = Instant::now();
    let ss = Screenshot::request()
        .interactive(false)
        .modal(false)
        .send()
        .await?;

    let ss = ss.response()?;
    let captured = start.elapsed();
    let image = image::open(ss.uri().path())?;
    let decoded = start.elapsed();
    let geometry = geometry::get_active_window_geometry(&method)?;
    let [x, y, w, h] = geometry.into();

    let image = image.crop_imm(x, y, w, h);

    debug!(
        "Screenshot timing: portal {:.2} ms, image decode {:.2} ms, geometry/crop {:.2} ms",
        captured.as_secs_f64() * 1000.0,
        (decoded - captured).as_secs_f64() * 1000.0,
        (start.elapsed() - decoded).as_secs_f64() * 1000.0
    );

    Ok(image)
}

pub async fn extract_reward_image<'a>(
    image: DynamicImage,
    items: &Items,
    theme: Option<&'a Theme>,
    scale: f32,
) -> anyhow::Result<Option<Overlay<'a>>> {
    let (items, theme) = reward_image_to_slots_scaled(items, image, theme, scale)?;

    if items.iter().all(Option::is_none) {
        warn!("No items detected");
        return Ok(None);
    }

    for item in items.iter().flatten() {
        debug!("Detected reward: {}", item.name);
    }

    let overlay = Overlay {
        scale,
        items,
        theme,
    };

    Ok(Some(overlay))
}

pub async fn activate_overlay(
    image: DynamicImage,
    settings: &ShowOverlaySettings,
) -> anyhow::Result<()> {
    let limits = (image.width(), image.height());
    let scale = get_scale(&image)? * settings.ui_scale;
    let theme = settings.detection_theme.as_ref();
    let Some(overlay) = extract_reward_image(image, &settings.items, theme, scale).await? else {
        return Ok(());
    };
    if let Some(theme) = settings.on_screen_theme {
        remember(settings.last_seen.as_deref(), |seen| seen.saw_theme(theme));
    }

    let overlay = Overlay {
        scale: settings.scale.unwrap_or(overlay.scale),
        theme: settings.overlay_theme.as_ref().unwrap_or(overlay.theme),
        ..overlay
    };

    show_overlay(overlay, settings, limits)
}

#[derive(Debug, Clone)]
pub struct ShowOverlaySettings {
    pub items: Arc<Items>,
    pub anchor: OverlayAnchor,
    pub margin: OverlayMargin,
    pub scale: Option<f32>,
    pub scale_margin: bool,
    /// Warframe's own UI scale, which moves and resizes the rewards
    pub ui_scale: f32,
    pub font: Option<PathBuf>,
    /// Set to cancel the overlay at any point. It is never cleared, so every
    /// activation needs a new one.
    pub close_handle: Arc<AtomicBool>,
    pub method: OverlayMethod,
    pub save_path: Option<PathBuf>,
    pub detection_theme: Option<Theme>,
    pub overlay_theme: Option<Theme>,
    /// Remembered in `last_seen` if rewards are recognized
    pub on_screen_theme: Option<DefaultThemes>,
    pub last_seen: Option<PathBuf>,
}

impl Default for ShowOverlaySettings {
    fn default() -> Self {
        Self {
            items: Default::default(),
            anchor: OverlayAnchor::TopCenter,
            margin: OverlayMargin::new_top(PIXEL_MARGIN_TOP as i32),
            scale_margin: true,
            scale: None,
            ui_scale: 1.0,
            font: None,
            close_handle: Arc::new(AtomicBool::new(false)),
            method: OverlayMethod::Auto,
            save_path: None,
            detection_theme: None,
            overlay_theme: None,
            on_screen_theme: None,
            last_seen: None,
        }
    }
}

fn show_overlay(
    overlay: Overlay,
    settings: &ShowOverlaySettings,
    limits: (u32, u32),
) -> anyhow::Result<()> {
    let scale = overlay.scale;
    let panel = hud::render(
        &overlay.items,
        overlay.theme,
        &hud::load_font(settings.font.as_deref())?,
        scale,
        limits,
    )?;
    if settings.close_handle.load(Ordering::SeqCst) {
        debug!("Cancelled before showing the overlay");
        return Ok(());
    }
    if let Some(path) = &settings.save_path {
        panel.save(path)?;
        return Ok(());
    }
    let margin = if settings.scale_margin {
        settings.margin.scale(scale)
    } else {
        settings.margin
    };

    let conf = OverlayConf {
        width: panel.width(),
        height: panel.height(),
        anchor: settings.anchor,
        margin,
        save_path: settings.save_path.clone(),
        close_handle: settings.close_handle.clone(),
    };

    let mut backend =
        get_backend(settings.method).ok_or_else(|| anyhow::anyhow!("Backend not found"))?;
    backend.run(
        conf,
        overlay::Panel {
            pixels: panel.into(),
            texture: None,
        },
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use x11rb::protocol::xproto::ModMask;

    use super::*;

    #[test]
    fn x11_grabs_cover_every_lock_combination() {
        let (caps, num, none) = (ModMask::LOCK, ModMask::M2, ModMask::from(0u8));
        assert_eq!(
            x11_grab_masks(none, Some(num)),
            [none, caps, num, caps | num]
        );
        let ctrl = ModMask::CONTROL;
        assert_eq!(
            x11_grab_masks(ctrl, Some(num)),
            [ctrl, ctrl | caps, ctrl | num, ctrl | caps | num]
        );
        assert_eq!(x11_grab_masks(none, None), [none, caps]);
        assert_eq!(x11_grab_masks(none, Some(caps)), [none, caps]);
    }

    #[test]
    fn x11_grabs_keep_explicitly_requested_modifiers() {
        let (caps, num) = (ModMask::LOCK, ModMask::M2);
        let (modifiers, _) = x11_shortcut_parser("Mod2+Home").unwrap();
        assert_eq!(x11_grab_masks(modifiers, Some(num)), [num, num | caps]);
        assert_eq!(
            x11_grab_masks(caps | num, Some(num)),
            [caps | num],
            "never fires without them"
        );
    }

    #[test]
    fn shortcuts_are_spelled_alike() {
        for (shortcut, expected) in [
            ("Home", "Home"),
            ("home", "Home"),
            ("ctrl+home", "Ctrl+Home"),
            ("F8+shift+CONTROL", "Ctrl+Shift+F8"),
            ("logo+alt+A", "Alt+Super+a"),
            ("Ctrl++", "Ctrl+plus"),
            ("page_up", "Page_Up"),
            ("shift+,", "Shift+comma"),
        ] {
            assert_eq!(normalize_shortcut(shortcut).unwrap(), expected);
            assert_eq!(normalize_shortcut(expected).unwrap(), expected);
        }
        for shortcut in ["", "Ctrl", "Hoome", "a+b", "Mod3+Home"] {
            assert!(normalize_shortcut(shortcut).is_err(), "{shortcut}");
        }
    }

    #[test]
    fn card_colors_do_not_have_to_match_warframe() {
        use lib::theme::DefaultThemes::{Lotus, Stalker};

        let image = DynamicImage::new_rgb8(1920, 1080);
        let names = |overlay, detection| {
            let themes = themes(overlay, &detection, &image, 1.0, None);
            [themes.cards, themes.detection].map(|theme| theme.map(|theme| theme.name.to_string()))
        };
        let (lotus, stalker) = (Some("Lotus".to_string()), Some("Stalker".to_string()));
        let [_, on_screen] = names(None, DetectionMethod::Auto);
        assert_ne!(on_screen, lotus);
        assert_eq!(
            names(Some(Lotus), DetectionMethod::Overlay),
            [lotus.clone(), lotus.clone()]
        );
        assert_eq!(
            names(Some(Lotus), DetectionMethod::Auto),
            [lotus.clone(), on_screen.clone()]
        );
        assert_eq!(
            names(Some(Lotus), DetectionMethod::Default(Stalker)),
            [lotus, stalker]
        );
        assert_eq!(
            names(None, DetectionMethod::Overlay),
            [on_screen.clone(), on_screen]
        );
    }

    #[test]
    fn themes_that_look_the_same_are_told_apart_by_the_saved_one() {
        use image::{Rgb, RgbImage};
        use lib::theme::DefaultThemes::{Conquera, Legacy, Lotus};

        let detect = |color, saved| {
            let image = RgbImage::from_pixel(1920, 1080, Rgb(color)).into();
            let themes = themes(None, &DetectionMethod::Overlay, &image, 1.0, saved);
            assert_eq!(themes.on_screen, themes.cards);
            assert_eq!(themes.on_screen, themes.detection);
            themes.on_screen.and_then(DefaultThemes::from_theme)
        };
        let white = [255; 3];
        assert_eq!(detect(white, None), Some(Conquera));
        assert_eq!(detect(white, Some(Legacy)), Some(Legacy));
        assert_eq!(detect(white, Some(Lotus)), Some(Conquera), "outdated");
        let corpus = [0x23, 0xc9, 0xf5];
        let expected = Some(DefaultThemes::Corpus);
        assert_eq!(detect(corpus, Some(Legacy)), expected, "outdated");
    }

    #[test]
    fn x11_held_shortcut_fires_once() {
        use x11rb::protocol::Event;
        use x11rb::protocol::xproto::KeyPressEvent;

        let event = |detail| KeyPressEvent {
            detail,
            ..Default::default()
        };
        let (press, release) = (
            |key| Event::KeyPress(event(key)),
            |key| Event::KeyRelease(event(key)),
        );
        let (home, other) = (110, 38);
        let mut held = false;
        let fired = [
            press(home),
            press(home),
            press(other),
            release(other),
            press(home),
            release(home),
            press(home),
        ]
        .map(|event| x11_pressed(&event, home, &mut held));
        assert_eq!(fired, [true, false, false, false, false, false, true]);
    }

    #[test]
    fn x11_num_lock_is_looked_up() {
        // Two keycodes for each modifier, 0 meaning unused.
        let mut modifiers = [0u8; 16];
        (modifiers[0], modifiers[1]) = (50, 62); // Shift
        modifiers[2] = 66; // Lock
        modifiers[8] = 77; // Mod2
        assert_eq!(x11_num_lock(&modifiers, &[77]), Some(ModMask::M2));
        modifiers.swap(8, 11); // Mod3, second entry
        assert_eq!(x11_num_lock(&modifiers, &[90, 77]), Some(ModMask::M3));
        assert_eq!(x11_num_lock(&modifiers, &[90]), None);
        assert_eq!(x11_num_lock(&modifiers, &[]), None);
        assert_eq!(x11_num_lock(&[], &[77]), None);
    }
}
