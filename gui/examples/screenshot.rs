//! Render every settings page to PNG files, without a display server.
//!
//! ```sh
//! cargo run -p gui --example screenshot -- OUTPUT_DIR [CONFIG]
//! ```

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;
use gpui_kit::component::setting::SelectIndex;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{HeadlessAppContext, platform};
use gui::Environment;

const PAGES: [&str; 4] = ["appearance", "position", "shortcuts", "detection"];

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let output = args
        .next()
        .context("usage: screenshot OUTPUT_DIR [CONFIG]")?;
    let environment = Environment::new(args.next())?;
    std::fs::create_dir_all(&output)?;

    let mut cx = HeadlessAppContext::with_platform(
        platform::current_platform(true).text_system(),
        Arc::new(gui::Assets),
        platform::current_headless_renderer,
    );
    cx.update(gpui_kit::init);
    let opening = cx.update(|cx| gui::open(environment, cx));
    cx.run_until_parked();
    let (window, view) = cx.foreground_executor().block_on(opening)?;

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|cx| Theme::change(mode, None, cx));
        for (page_ix, page) in PAGES.into_iter().enumerate() {
            cx.update_window(window, |_, window, cx| {
                let settings = view.read(cx).settings().clone();
                settings.update(cx, |settings, cx| {
                    let index = SelectIndex {
                        page_ix,
                        group_ix: None,
                    };
                    settings.set_selected_index(index, cx);
                });
                window.render_frame(cx);
                window.render_frame(cx);
            })?;
            let path = output.join(format!("{page}-{}.png", mode.name()));
            cx.capture_screenshot(window)?.save(&path)?;
            println!("{}", path.display());
        }
    }
    Ok(())
}
