use std::path::PathBuf;

use clap::Parser;
use gui::Environment;

/// Edit the settings that wffp-cli and wffp-hud start with
#[derive(Parser)]
#[command(name = "wffp-gui", version)]
struct Args {
    /// Settings file to edit
    ///
    /// [default: $XDG_CONFIG_HOME/wffp/config.toml]
    #[arg(long, value_name = "FILE")]
    config: Option<PathBuf>,
}

fn main() -> anyhow::Result<()> {
    env_logger::init();
    let environment = Environment::new(Args::parse().config)?;

    // GPUI would keep running without a window.
    let is_set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    anyhow::ensure!(
        !cfg!(target_os = "linux") || is_set("WAYLAND_DISPLAY") || is_set("DISPLAY"),
        "there is no display to open the window on"
    );

    gpui_kit::application()
        .with_assets(gui::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let opening = gui::open(environment, cx);
            cx.spawn(async move |_| {
                // Without a window, there would be no way to close the app.
                if let Err(err) = opening.await {
                    eprintln!("Error: couldn't open the window: {err:#}");
                    std::process::exit(1);
                }
            })
            .detach();
            cx.activate(true);
        });
    Ok(())
}
