//! A setting that is changed by pressing the new shortcut.

use gpui_kit::component::button::Button;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::setting::SettingField;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Keystroke, KeystrokeEvent, SharedString, Subscription, Window, div};
use lib::config::Config;

use crate::store::{config, edit, reject};

#[derive(Default)]
struct Recorder {
    /// Set while waiting for a shortcut.
    listening: Option<[Subscription; 2]>,
}

/// `other` must not have the same shortcut.
pub fn shortcut(
    title: &'static str,
    key: &'static str,
    get: fn(&Config) -> &str,
    set: fn(&mut Config, String),
    other: fn(&Config) -> &str,
) -> SettingField<SharedString> {
    let save = move |shortcut: anyhow::Result<String>, cx: &mut App| match shortcut {
        Ok(shortcut) if shortcut == spelled(other(config(cx))) => {
            reject(cx, key, format!("{shortcut} is already in use"));
        }
        Ok(shortcut) => edit(cx, |config| set(config, shortcut)),
        Err(err) => reject(cx, key, err.to_string()),
    };
    SettingField::render(move |options, window, cx| {
        let recorder = window.use_keyed_state(key, cx, |_, _| Recorder::default());
        let current = spelled(get(config(cx)));
        let listening = recorder.read(cx).listening.is_some();
        let stop = {
            let recorder = recorder.clone();
            move |cx: &mut App| recorder.update(cx, Recorder::stop)
        };
        let button = Button::new("record")
            .outline()
            .disabled(options.is_disabled())
            .with_size(options.size())
            .map(|this| {
                if listening {
                    this.accessibility_label(format!("{title}: waiting for the new shortcut"))
                        .label("Press keys, or Esc to cancel")
                        .on_mouse_down_out(move |_, _, cx| stop(cx))
                } else {
                    this.accessibility_label(format!("{title}: change {current}"))
                        .label("Change")
                }
            })
            .on_click(move |_, window, cx| {
                recorder.update(cx, |recorder, cx| {
                    if recorder.listening.is_some() {
                        recorder.stop(cx);
                    } else {
                        recorder.listen(save, window, cx);
                    }
                });
            });
        h_flex()
            .gap_3()
            .when(!listening, |this| this.child(keys(&current)))
            .child(button)
    })
    .on_reset(
        move |cx| get(config(cx)) != get(&Config::default()),
        move |_, cx| edit(cx, |config| set(config, get(&Config::default()).into())),
    )
}

/// In place of a shortcut that wouldn't have an effect.
pub fn global_name(title: &'static str, name: String) -> SettingField<SharedString> {
    SettingField::render(move |options, _, cx| {
        let theme = cx.theme();
        h_flex()
            .w_full()
            .justify_between()
            .gap_2()
            .pl_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(theme.mono_font_family.clone())
                    .text_xs()
                    .child(name.clone()),
            )
            .child(
                Clipboard::new("copy")
                    .label("Copy")
                    .accessibility_label(format!("{title}: copy name"))
                    .value(name.clone())
                    .with_size(options.size()),
            )
    })
}

impl Recorder {
    fn stop(&mut self, cx: &mut Context<Self>) {
        self.listening = None;
        cx.notify();
    }

    fn listen(
        &mut self,
        save: impl Fn(anyhow::Result<String>, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        // Before anything else gets to see the keys, such as Tab.
        let keys = cx.intercept_keystrokes(move |event: &KeystrokeEvent, window, cx| {
            cx.stop_propagation();
            let key = &event.keystroke;
            let is_plain = !key.modifiers.modified();
            match key.key.as_str() {
                // The ones that operate the button itself, and no use in a game.
                "enter" | "space" | "tab" if is_plain => return,
                "" | "control" | "shift" | "alt" | "platform" | "function" => return,
                "escape" if is_plain => {}
                _ => save(name(key, window), cx),
            }
            this.update(cx, Self::stop).ok();
        });
        let focus = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.stop(cx);
            }
        });
        self.listening = Some([keys, focus]);
        cx.notify();
    }
}

/// The shortcut as it's written in the config.
fn name(keystroke: &Keystroke, window: &Window) -> anyhow::Result<String> {
    let modifiers = keystroke.modifiers;
    // GPUI leaves out Shift if it's part of the character, but it is held down.
    let shift = modifiers.shift || window.modifiers().shift;
    let mut name = String::new();
    for (held, modifier) in [
        (modifiers.control, "Ctrl+"),
        (shift, "Shift+"),
        (modifiers.alt, "Alt+"),
        (modifiers.platform, "Super+"),
    ] {
        if held {
            name.push_str(modifier);
        }
    }
    // Where GPUI's names differ from X11's by more than their case.
    name.push_str(match keystroke.key.as_str() {
        "enter" => "Return",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        key => key,
    });
    bin::normalize_shortcut(&name)
}

/// Hand-written shortcuts may be spelled differently.
fn spelled(shortcut: &str) -> String {
    bin::normalize_shortcut(shortcut).unwrap_or_else(|_| shortcut.into())
}

fn keys(shortcut: &str) -> impl IntoElement + use<> {
    h_flex().gap_1().children(shortcut.split('+').map(|key| {
        let mut key = key.replace('_', " ");
        if key.chars().count() == 1 {
            key = key.to_uppercase();
        }
        Kbd::label(key)
    }))
}
