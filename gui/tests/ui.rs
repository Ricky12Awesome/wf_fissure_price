//! Operates the real window without a display and checks the file it writes.

use std::fs;
use std::path::PathBuf;

use gpui_kit::component::setting::{SelectIndex, SettingsState};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, Window, px, size,
};
use gui::{Environment, SettingsView};
use lib::config::{
    Config, DetectionMethod, GameColorSpace, GameShortcut, GeometryMethod, OverlayAnchor,
    OverlayConfig, ShortcutMethod,
};
use lib::last_seen::{GameDisplay, LastSeen};
use lib::theme::DefaultThemes;
use tempfile::TempDir;

const APPEARANCE: usize = 0;
const POSITION: usize = 1;
const SHORTCUTS: usize = 2;
const DETECTION: usize = 3;

struct Settings {
    window: AnyWindowHandle,
    view: Entity<SettingsView>,
    path: PathBuf,
    dir: TempDir,
}

impl Settings {
    fn open(text: Option<&str>, cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wffp/config.toml");
        if let Some(text) = text {
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
        }
        let environment = Environment {
            config: path.clone(),
            last_seen: Some(dir.path().join("last-seen.toml")),
            inventory: Some(dir.path().join("inventory.json")),
            hyprland: true,
        };
        cx.update(gpui_kit::init);
        let opening = cx.update(|cx| gui::open(environment, cx));
        cx.run_until_parked();
        let (window, view) = cx.foreground_executor().block_on(opening).unwrap();
        // Tall enough to show every page without scrolling.
        VisualTestContext::from_window(window, cx).simulate_resize(size(px(960.), px(1400.)));
        Self {
            window,
            view,
            path,
            dir,
        }
    }

    fn show(&self, page_ix: usize, cx: &mut TestAppContext) {
        let state = self.state(cx);
        state.update(cx, |state, cx| {
            let index = SelectIndex {
                page_ix,
                group_ix: None,
            };
            state.set_selected_index(index, cx);
        });
    }

    fn state(&self, cx: &TestAppContext) -> Entity<SettingsState> {
        self.view.read_with(cx, |view, _| view.settings().clone())
    }

    /// Runs in an update of its own, as the events of a real window do.
    fn update<R>(
        &self,
        cx: &mut TestAppContext,
        run: impl FnOnce(&mut Window, &mut App) -> R,
    ) -> R {
        let result = cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                run(window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        result
    }

    fn shows(&self, label: &str, cx: &mut TestAppContext) -> bool {
        self.update(cx, |window, _| window.try_find_by_label(label).is_some())
    }

    fn click(&self, label: &str, cx: &mut TestAppContext) {
        self.update(cx, |window, cx| {
            let center = window.find_by_label(label).bounds().center();
            window.pointer_down(center, MouseButton::Left, cx);
            window.pointer_up(center, MouseButton::Left, cx);
        });
    }

    // `TestWindowExt::input` draws before the change it caused is delivered.
    fn type_text(&self, text: &str, cx: &mut TestAppContext) {
        cx.simulate_input(self.window, text);
    }

    fn retype(&self, label: &str, text: &str, cx: &mut TestAppContext) {
        self.click(label, cx);
        cx.simulate_keystrokes(self.window, "secondary-a backspace");
        self.type_text(text, cx);
    }

    /// As WFFP does while playing, before the user comes back to the window.
    fn see(&self, change: impl FnOnce(&mut LastSeen), cx: &mut TestAppContext) {
        LastSeen::update(&self.dir.path().join("last-seen.toml"), change).unwrap();
        let mut cx = VisualTestContext::from_window(self.window, cx);
        cx.deactivate_window();
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
    }

    fn problem(&self, cx: &TestAppContext) -> Option<String> {
        self.view
            .read_with(cx, |view, cx| view.problem(cx).map(|text| text.to_string()))
    }

    fn saved(&self) -> Config {
        Config::read(&self.path).unwrap()
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.path).unwrap()
    }
}

#[gpui_kit::test]
fn edits_are_saved_right_away(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    assert!(!settings.path.exists(), "looking must not create a file");

    settings.show(POSITION, cx);
    settings.click("Bottom left", cx);
    assert_eq!(settings.saved().overlay.anchor, OverlayAnchor::BottomLeft);
    settings.retype("Distance from left", "-45", cx);
    assert_eq!(settings.saved().overlay.margin, [0, 0, 0, -45]);

    settings.retype("Warframe UI scale", "0.85", cx);
    assert_eq!(settings.saved().game_ui_scale, 0.85);
    assert!(settings.text().contains("game_ui_scale = 0.85\n"));

    // Rows that take each other's place keep to their own values.
    settings.click("Top right", cx);
    settings.retype("Distance from top", "30", cx);
    settings.retype("Distance from right", "40", cx);
    settings.click("Center", cx);
    settings.retype("Vertical offset", "-5", cx);
    settings.click("Bottom center", cx);
    settings.retype("Distance from bottom", "60", cx);
    settings.retype("Horizontal offset", "7", cx);
    assert_eq!(settings.saved().overlay.margin, [0, 0, 60, 7]);

    settings.click("Automatic size", cx);
    assert_eq!(settings.saved().overlay.scale, Some(0.85), "no jump");
    settings.retype("Card scale", "1.5", cx);
    assert_eq!(settings.saved().overlay.scale, Some(1.5));
    settings.retype("Warframe UI scale", "0.9", cx);
    assert_eq!(settings.saved().game_ui_scale, 0.9);
    assert_eq!(settings.saved().overlay.scale, Some(1.5));
    assert!(
        !settings.text().contains("shortcut"),
        "untouched settings keep following the defaults"
    );
}

#[gpui_kit::test]
fn card_colors_do_not_change_how_rewards_are_recognized(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    settings.click("Lotus", cx);
    let saved = settings.saved();
    assert_eq!(saved.overlay.theme, Some(DefaultThemes::Lotus));
    assert_eq!(saved.misc.detection_method, DetectionMethod::Auto);

    settings.show(DETECTION, cx);
    settings.click("Warframe theme: Automatic", cx);
    settings.click("Baruuk", cx);
    let saved = settings.saved();
    assert_eq!(saved.overlay.theme, Some(DefaultThemes::Lotus));
    let baruuk = DetectionMethod::Default(DefaultThemes::Baruuk);
    assert_eq!(saved.misc.detection_method, baruuk);

    settings.show(APPEARANCE, cx);
    settings.click("Automatic", cx);
    settings.show(DETECTION, cx);
    assert!(settings.shows("Warframe theme: Baruuk", cx));
}

#[gpui_kit::test]
fn themes_can_be_chosen_with_the_keyboard(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    settings.click("Conquera", cx);
    cx.simulate_keystrokes(settings.window, "right");
    let theme = settings.saved().overlay.theme;
    assert_eq!(theme, Some(DefaultThemes::Corpus));
}

#[gpui_kit::test]
fn previews_follow_the_settings(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    const CARDS: &str = "Preview of the reward cards on the screen";
    let cards = |cx: &mut TestAppContext| {
        settings.update(cx, |window, _| window.find_by_label(CARDS).bounds())
    };
    assert!(settings.shows("Preview of the reward cards", cx));

    settings.show(POSITION, cx);
    let before = cards(cx);
    settings.click("Bottom right", cx);
    let after = cards(cx);
    assert!(after.left() > before.left() && after.top() > before.top());
    assert_eq!(after.size, before.size);

    fs::write(&settings.path, "game_font = \"/nowhere.ttf\"").unwrap();
    settings.click("Top center", cx);
    assert!(!settings.shows(CARDS, cx), "no preview without a font");
    assert!(settings.saved().game_font.is_some());
}

#[gpui_kit::test]
fn shortcuts_are_changed_by_pressing_them(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    let press = |keys, cx: &mut TestAppContext| cx.simulate_keystrokes(settings.window, keys);
    settings.show(SHORTCUTS, cx);

    settings.click("Capture rewards: change Home", cx);
    press("ctrl-shift-pageup", cx);
    assert_eq!(settings.saved().shortcut.trigger, "Ctrl+Shift+Page_Up");
    press("end", cx);
    assert_eq!(settings.saved().shortcut.trigger, "Ctrl+Shift+Page_Up");

    settings.click("Capture rewards: change Ctrl+Shift+Page_Up", cx);
    press("escape", cx);
    assert!(settings.shows("Capture rewards: change Ctrl+Shift+Page_Up", cx));

    // Keys that mean something to the window are recorded instead.
    settings.click("Capture rewards: change Ctrl+Shift+Page_Up", cx);
    press("ctrl-tab", cx);
    assert_eq!(settings.saved().shortcut.trigger, "Ctrl+Tab");

    // GPUI only reports the "!", but Shift has to be held as well.
    settings.click("Capture rewards: change Ctrl+Tab", cx);
    let hold = |modifiers, cx: &mut TestAppContext| {
        cx.update_window(settings.window, |_, window, _| {
            window.set_modifiers(modifiers)
        })
        .unwrap();
    };
    hold(Modifiers::shift(), cx);
    press("!", cx);
    hold(Modifiers::none(), cx);
    assert_eq!(settings.saved().shortcut.trigger, "Shift+exclam");

    settings.click("Capture rewards: change Shift+exclam", cx);
    press("f8", cx);
    let problem = settings.problem(cx).unwrap();
    assert!(problem.ends_with("F8 is already in use"), "{problem}");
    assert_eq!(settings.saved().shortcut.trigger, "Shift+exclam");
}

#[gpui_kit::test]
fn the_mode_decides_which_shortcuts_are_offered(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    settings.show(SHORTCUTS, cx);
    let offered = |cx: &mut TestAppContext| {
        ["Capture rewards", "Test theme detection"].map(|title| {
            let key = if title == "Capture rewards" {
                "Home"
            } else {
                "F8"
            };
            let x11 = settings.shows(&format!("{title}: change {key}"), cx);
            let wayland = settings.shows(&format!("{title}: copy name"), cx);
            (x11, wayland)
        })
    };
    const BOTH: [(bool, bool); 2] = [(true, true); 2];
    assert_eq!(offered(cx), BOTH);
    settings.see(|seen| seen.display = Some(GameDisplay::X11), cx);
    assert_eq!(offered(cx), BOTH, "it can be different next time");
    settings.see(|seen| seen.display = Some(GameDisplay::Wayland), cx);
    assert_eq!(offered(cx), BOTH);

    settings.click("Capture rewards: change Home", cx);
    cx.simulate_keystrokes(settings.window, "end");
    assert_eq!(settings.saved().shortcut.trigger, "End");
    settings.click("Capture rewards: change End", cx);
    cx.simulate_keystrokes(settings.window, "home");

    settings.click("Test theme detection: copy name", cx);
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(
        copied.as_deref(),
        Some("io.github.Ricky12Awesome.WFFissurePrice:wf_fissure_price_activate_theme_test")
    );

    settings.click("Mode: Automatic", cx);
    settings.click("X11", cx);
    assert_eq!(offered(cx), [(true, false); 2]);
    settings.click("Mode: X11", cx);
    settings.click("Wayland (global shortcuts)", cx);
    assert_eq!(offered(cx), [(false, true); 2]);
    let saved = settings.saved();
    assert_eq!(saved.game_shortcut, GameShortcut::Portal);
    assert_eq!(saved.shortcut.method, ShortcutMethod::Portal);

    settings.click("Mode: Wayland (global shortcuts)", cx);
    settings.click("Automatic", cx);
    assert_eq!(offered(cx), BOTH);
}

#[gpui_kit::test]
fn waiting_for_a_shortcut_ends_elsewhere(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    settings.show(SHORTCUTS, cx);
    const WAITING: &str = "Capture rewards: waiting for the new shortcut";
    settings.click("Capture rewards: change Home", cx);
    assert!(settings.shows(WAITING, cx));
    settings.click("Test theme detection: change F8", cx);
    assert!(!settings.shows(WAITING, cx));
    cx.simulate_keystrokes(settings.window, "f9");
    let saved = settings.saved();
    assert_eq!(saved.shortcut.trigger, "Home");
    assert_eq!(saved.test_shortcut_trigger, "F9");

    settings.click("Capture rewards: change Home", cx);
    settings.show(DETECTION, cx);
    settings.shows("EE.log", cx);
    settings.retype("EE.log", "/a", cx);
    assert_eq!(settings.saved().ee_log, Some("/a".into()));
}

#[gpui_kit::test]
fn one_choice_sets_where_shortcuts_come_from(cx: &mut TestAppContext) {
    let settings = Settings::open(Some("game_shortcut = \"none\"\n"), cx);
    settings.show(SHORTCUTS, cx);
    settings.click("Mode: Set in the file", cx);
    settings.click("X11", cx);
    let saved = settings.saved();
    assert_eq!(saved.game_shortcut, GameShortcut::X11);
    assert_eq!(saved.shortcut.method, ShortcutMethod::X11);

    settings.click("Mode: X11", cx);
    assert!(!settings.shows("Set in the file", cx));
    settings.click("Automatic", cx);
    assert_eq!(settings.saved(), Config::default());
}

#[gpui_kit::test]
fn invalid_values_are_explained_and_not_saved(cx: &mut TestAppContext) {
    let settings = Settings::open(Some("ee_log = \"/old\"\n"), cx);
    settings.show(DETECTION, cx);
    assert_eq!(settings.problem(cx), None);
    settings.retype("EE.log", "~/EE.log", cx);
    assert_eq!(
        settings.problem(cx).unwrap(),
        "Couldn’t save: ee_log must be an absolute path"
    );
    let old = Some("/old".into());
    // Every step on the way from the old value to the invalid one is saved.
    assert!(settings.saved().ee_log.is_none_or(|path| Some(path) == old));

    // An unfinished value must not get in the way of other settings.
    settings.show(APPEARANCE, cx);
    settings.click("Lotus", cx);
    assert_eq!(settings.problem(cx), None);
    assert_eq!(settings.saved().overlay.theme, Some(DefaultThemes::Lotus));
}

#[gpui_kit::test]
fn a_broken_file_is_left_alone_until_it_is_fixed(cx: &mut TestAppContext) {
    let settings = Settings::open(Some("overlay = nonsense"), cx);
    assert!(settings.problem(cx).unwrap().contains("line 1"));
    settings.click("Try again", cx);
    assert!(settings.problem(cx).is_some());
    assert_eq!(settings.text(), "overlay = nonsense");

    fs::write(&settings.path, "overlay.anchor = \"center\"").unwrap();
    settings.click("Try again", cx);
    assert_eq!(settings.problem(cx), None);
    settings.show(POSITION, cx);
    assert!(settings.shows("Vertical offset", cx));
}

#[gpui_kit::test]
fn edits_made_elsewhere_are_kept(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    settings.show(DETECTION, cx);
    assert!(settings.shows("Color encoding: Automatic", cx));
    fs::create_dir(settings.path.parent().unwrap()).unwrap();
    let text = "# mine\ngame_color_space = \"hdr10\"\nmisc.prices = \"/data/prices.json\"\n";
    fs::write(&settings.path, text).unwrap();
    settings.retype("EE.log", "/a", cx);
    assert!(settings.shows("Color encoding: HDR10", cx));
    let saved = settings.saved();
    assert_eq!(saved.ee_log, Some("/a".into()));
    assert_eq!(saved.game_color_space, GameColorSpace::Hdr10);
    assert_eq!(saved.misc.prices, Some("/data/prices.json".into()));
    assert!(settings.text().starts_with("# mine\n"));

    // Changes also show up when the user comes back to the window.
    settings.update(cx, |window, _| window.activate_window());
    VisualTestContext::from_window(settings.window, cx).deactivate_window();
    fs::write(&settings.path, "game_color_space = \"scrgb\"\n").unwrap();
    assert!(settings.shows("Color encoding: HDR10", cx));
    settings.update(cx, |window, _| window.activate_window());
    assert!(settings.shows("Color encoding: scRGB", cx));
}

#[gpui_kit::test]
fn the_window_area_asks_for_what_it_needs(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    settings.show(DETECTION, cx);
    assert!(!settings.shows("Width", cx));
    settings.click("Window area: Automatic", cx);
    settings.click("Fixed area", cx);
    settings.retype("Width", "2560", cx);
    let expected = GeometryMethod::Static([0, 0, 2560, 1080].into());
    assert_eq!(settings.saved().geometry.method, expected);

    settings.click("Window area: Fixed area", cx);
    settings.click("Command", cx);
    assert_eq!(settings.saved().geometry.method, expected, "no command yet");
    assert!(!settings.shows("Width", cx));

    settings.retype("Command", "slurp -f '%x,%y,%w,%h'", cx);
    assert_eq!(settings.problem(cx), None);
    let expected = GeometryMethod::Command("slurp -f '%x,%y,%w,%h'".into());
    assert_eq!(settings.saved().geometry.method, expected);
}

#[gpui_kit::test]
fn resetting_a_page_restores_only_its_defaults(cx: &mut TestAppContext) {
    let settings = Settings::open(
        Some(
            "game_ui_scale = 0.8\nee_log = \"/a\"\ntest_shortcut_trigger = \"F9\"\n\
             [overlay]\nanchor = \"center\"\nmargin = [1, 2, 3, 4]\nscale = 2.0\n\
             theme = \"lotus\"\n\
             [shortcut]\nmethod = \"x11\"\n\
             [geometry]\nmethod = \"slurp\"\n\
             [misc]\ndetection_method = \"stalker\"\n",
        ),
        cx,
    );
    let reset = |page, cx: &mut TestAppContext| {
        settings.show(page, cx);
        settings.update(cx, |window, cx| window.click("reset", cx));
        assert_eq!(settings.problem(cx), None);
        settings.saved()
    };
    let default = Config::default();
    let stalker = Some(DefaultThemes::Stalker);
    let saved = reset(APPEARANCE, cx);
    assert_eq!(saved.overlay.theme, stalker, "Warframe’s theme is kept");
    let saved = reset(POSITION, cx);
    assert_eq!(saved.game_ui_scale, default.game_ui_scale);
    let expected = OverlayConfig {
        theme: stalker,
        ..default.overlay.clone()
    };
    assert_eq!(saved.overlay, expected);
    let saved = reset(SHORTCUTS, cx);
    assert_eq!(saved.shortcut, default.shortcut);
    assert!(saved.ee_log.is_some());
    assert_eq!(reset(DETECTION, cx), default);
}

#[gpui_kit::test]
fn files_can_be_picked_and_cleared(cx: &mut TestAppContext) {
    let settings = Settings::open(None, cx);
    settings.show(DETECTION, cx);
    settings.click("EE.log: Browse…", cx);
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files && !options.directories);
        Some(vec!["/data/two words.log".into()])
    });
    cx.run_until_parked();
    let picked = Some("/data/two words.log".into());
    assert_eq!(settings.saved().ee_log, picked);
    settings.update(cx, |window, _| {
        let input = window.find_by_label("EE.log");
        assert_eq!(input.value(), Some("/data/two words.log"));
    });

    settings.click("EE.log: Browse…", cx);
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert_eq!(settings.saved().ee_log, picked, "cancelled");

    settings.retype("EE.log", "", cx);
    assert_eq!(settings.saved().ee_log, None);
}
