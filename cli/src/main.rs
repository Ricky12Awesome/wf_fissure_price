mod activation;
mod game;
mod logging;
mod portal;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use activation::{Activation, CloseHandle, Overlays};
use bin::args::{Args, backend_method};
use bin::cache::get_items;
use bin::inventory::Inventory;
use bin::watcher::{AUTO_CAPTURE_DELAY, ee_log_path, log_watcher};
use bin::{ShortcutSettings, ShowOverlaySettings, take_screenshot};
use lib::config::{OverlayMethod, ShortcutMethod};
use lib::last_seen::LastSeen;
use lib::theme::DefaultThemes;
use lib::util::get_scale;
use lib::wfinfo::Items;
use log::{debug, error};

async fn activate(items: Arc<Items>, close_handle: CloseHandle, args: &Args) -> anyhow::Result<()> {
    let geometry_method = args.geometry.method.clone();

    let image = match &args.image {
        None => take_screenshot(geometry_method).await?,
        Some(image) => image::open(image)?,
    };

    if close_handle.load(Ordering::SeqCst) {
        debug!("Cancelled while capturing");
        return Ok(());
    }

    let scale = get_scale(&image)? * args.game_ui_scale;
    let detection = &args.misc.detection_method;
    let saved = Inventory::load().and_then(|inventory| inventory.theme);
    let themes = bin::themes(args.overlay.theme, detection, &image, scale, saved);

    let settings = ShowOverlaySettings {
        items,
        anchor: args.overlay.anchor,
        margin: args.overlay.margin,
        scale: args.overlay.scale,
        scale_margin: args.overlay.scale_margin,
        ui_scale: args.game_ui_scale,
        font: args.game_font.clone(),
        close_handle,
        method: backend_method(args.overlay.method),
        save_path: args.output.clone(),
        detection_theme: themes.detection.cloned(),
        overlay_theme: themes.cards.cloned(),
        on_screen_theme: themes.on_screen.and_then(DefaultThemes::from_theme),
        // An image isn't necessarily of this game.
        last_seen: args.image.is_none().then(LastSeen::default_path).flatten(),
    };

    bin::activate_overlay(image, &settings).await
}

async fn run_program(args: Args) -> anyhow::Result<()> {
    if matches!(args.overlay.method, OverlayMethod::Game) {
        return game::run(args).await;
    }
    let _ocr_session = lib::ocr::OcrSession::default();
    anyhow::ensure!(
        args.command.is_empty(),
        "game commands require --overlay-method game"
    );
    // Register on the main runtime before either the shortcut or screenshot
    // threads can make the first request on ashpd's shared D-Bus connection.
    if !args.now && matches!(args.shortcut.method, ShortcutMethod::Portal) {
        portal::init().await?;
    }

    let items = get_items(args.misc.prices.clone(), args.misc.filtered_items.clone()).await?;
    let items = Arc::new(items);

    if args.now {
        activate(items, CloseHandle::default(), &args).await?;

        return Ok(());
    }

    let args = Arc::new(args);
    let shortcut_args = args.shortcut.clone();
    let file = ee_log_path(args.ee_log.as_deref());

    let overlays = Overlays::default();

    let capture = move |activation: Activation, delay: Duration| {
        let args = args.clone();
        let items = items.clone();

        // Neither the shortcut nor the log watcher may wait for a capture:
        // both have to stay responsive to cancel it.
        std::thread::spawn(move || {
            std::thread::sleep(delay);

            let result = activation.run(|close_handle| {
                debug!("Activating overlay");
                let rt = tokio::runtime::Runtime::new()?;
                rt.block_on(activate(items, close_handle, &args))
            });

            if let Err(err) = result {
                error!("{err:#}");
            }
        });
    };

    let shortcut_overlays = overlays.clone();
    let shortcut_capture = capture.clone();
    let shortcut_callback = move || match shortcut_overlays.toggle() {
        Some(activation) => shortcut_capture(activation, Duration::ZERO),
        None => debug!("Already active, closing overlay"),
    };

    let shortcut = std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();

        let settings = ShortcutSettings {
            id: &shortcut_args.id,
            preferred_trigger: &shortcut_args.trigger,
        };

        match shortcut_args.method {
            ShortcutMethod::Portal => {
                rt.block_on(bin::portal_shortcut(settings, shortcut_callback)) //
            }
            ShortcutMethod::X11 => {
                rt.block_on(bin::x11_shortcut(settings, shortcut_callback)) //
            }
        }
    });

    let watcher = std::thread::spawn(move || {
        let result = log_watcher(
            file,
            || match overlays.schedule() {
                Some(activation) => capture(activation, AUTO_CAPTURE_DELAY),
                None => debug!("Already active, ignoring automatic trigger"),
            },
            || overlays.close(),
        );

        // Report it now: the shortcut keeps the program running without this thread.
        if let Err(err) = result {
            error!("Automatic capture stopped, the shortcut still works: {err:#}");
        }
    });

    shortcut.join().unwrap()?;
    watcher.join().unwrap();

    Ok(())
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    if let Err(err) = logging::init(args.verbose, args.log.as_deref()) {
        Args::error(clap::error::ErrorKind::Io, format!("{err:#}"));
    }

    debug!("Configuration:\n{}", toml::to_string_pretty(&args).unwrap());

    let Err(err) = run_program(args).await else {
        return;
    };

    error!("{err:#}");
    Args::error(clap::error::ErrorKind::InvalidValue, format!("{err:#}"));
}
