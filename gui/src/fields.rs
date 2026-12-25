//! Setting fields bound to a value of the config.

use std::ops::RangeInclusive;
use std::path::PathBuf;

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState, NumberInput};
use gpui_kit::component::setting::{RenderOptions, SettingField};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Axis, Entity, PathPromptOptions, SharedString, Subscription, Window, div};
use lib::config::Config;

use crate::store::{config, edit, file_chooser_failed};

pub fn toggle(get: fn(&Config) -> bool, set: fn(&mut Config, bool)) -> SettingField<bool> {
    SettingField::switch(
        move |cx| get(config(cx)),
        move |value, cx| edit(cx, |config| set(config, value)),
    )
    .default_value(get(&Config::default()))
}

pub fn text(
    title: &'static str,
    get: fn(&Config) -> &str,
    set: fn(&mut Config, String),
) -> SettingField<SharedString> {
    let set = move |cx: &mut App, value: SharedString| {
        edit(cx, |config| set(config, value.into()));
    };
    SettingField::render(move |options, window, cx| {
        let value = SharedString::new(get(config(cx)));
        text_input(title, "", value, set, options, window, cx).map(|input| match options.layout() {
            Axis::Horizontal => input.w_64(),
            Axis::Vertical => input.w_full(),
        })
    })
    .on_reset(
        move |cx| get(config(cx)) != get(&Config::default()),
        move |_, cx| set(cx, SharedString::new(get(&Config::default()))),
    )
}

struct TextState {
    input: Entity<InputState>,
    /// The value in the config when it was last compared with the input.
    stored: SharedString,
    _subscription: Subscription,
}

fn text_input(
    title: &'static str,
    placeholder: &'static str,
    value: SharedString,
    set: impl Fn(&mut App, SharedString) + 'static,
    options: &RenderOptions,
    window: &mut Window,
    cx: &mut App,
) -> Input {
    let state = window.use_keyed_state(title, cx, |window, cx| {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value.clone())
        });
        let _subscription = cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value();
                set(cx, value);
            }
        });
        TextState {
            input,
            stored: value.clone(),
            _subscription,
        }
    });
    let input = state.read(cx).input.clone();
    // Follow changes from elsewhere, such as the file chooser or a reset. Typed
    // text may be drawn before it's stored, and must not be replaced then.
    if state.read(cx).stored != value {
        state.update(cx, |state, _| state.stored = value.clone());
        if input.read(cx).value() != value {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }
    Input::new(&input)
        .aria_label(title)
        .disabled(options.is_disabled())
        .with_size(options.size())
}

struct NumberState {
    input: Entity<InputState>,
    /// The value in the config when it was last compared with the input.
    stored: f64,
    _subscription: Subscription,
}

/// `SettingField::number_input` would mix up fields when rows are added, removed
/// or replaced: it tells them apart by their position.
pub fn number(
    title: &'static str,
    range: RangeInclusive<f64>,
    step: f64,
    get: fn(&Config) -> f64,
    set: fn(&mut Config, f64),
) -> SettingField<SharedString> {
    let (min, max) = range.into_inner();
    SettingField::render(move |options, window, cx| {
        let value = get(config(cx));
        let state = window.use_keyed_state(title, cx, |window, cx| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value.to_string())
                    .step(step)
                    .min(min)
                    .max(max)
            });
            let _subscription =
                cx.subscribe(&input, move |state: &mut NumberState, input, event, cx| {
                    if !matches!(event, InputEvent::Change) {
                        return;
                    }
                    // Anything else is unfinished, such as "-".
                    if let Ok(value) = input.read(cx).value().parse::<f64>() {
                        edit(cx, |config| set(config, value.clamp(min, max)));
                        // Keeps what is being typed, such as "1." for 1.
                        state.stored = get(config(cx));
                    }
                });
            NumberState {
                input,
                stored: value,
                _subscription,
            }
        });
        let input = state.read(cx).input.clone();
        if state.read(cx).stored != value {
            state.update(cx, |state, _| state.stored = value);
            input.update(cx, |input, cx| {
                input.set_value(value.to_string(), window, cx);
            });
        }
        NumberInput::new(&input)
            .accessibility_label(title)
            .disabled(options.is_disabled())
            .with_size(options.size())
            .w_32()
    })
    .on_reset(
        move |cx| get(config(cx)) != get(&Config::default()),
        move |_, cx| edit(cx, |config| set(config, get(&Config::default()))),
    )
}

/// `0.8_f32 as f64` would be shown as 0.800000011920929.
pub fn shortest(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(value.into())
}

pub fn choice<T: Clone + 'static>(
    options: Vec<T>,
    label: fn(&T) -> SharedString,
    get: fn(&Config) -> T,
    set: fn(&mut Config, T),
) -> SettingField<SharedString> {
    let labels = options.iter().map(|option| (label(option), label(option)));
    let labels: Vec<_> = labels.collect();
    let default = label(&get(&Config::default()));

    let current = move |cx: &App| label(&get(config(cx)));
    let select = move |chosen: SharedString, cx: &mut App| {
        let option = options.iter().find(|option| label(option) == chosen);
        // Choosing the current option again keeps what was set for it.
        if let Some(option) = option.filter(|_| current(cx) != chosen) {
            edit(cx, |config| set(config, option.clone()));
        }
    };
    SettingField::dropdown(labels, current, select).default_value(default)
}

/// A file that WFFP finds by itself when left empty.
pub fn path(
    title: &'static str,
    get: fn(&Config) -> &Option<PathBuf>,
    set: fn(&mut Config, Option<PathBuf>),
) -> SettingField<SharedString> {
    let set = move |cx: &mut App, path| edit(cx, |config| set(config, path));
    SettingField::render(move |options, window, cx| {
        let value = match get(config(cx)) {
            Some(path) => path.to_string_lossy().into_owned().into(),
            None => SharedString::default(),
        };
        let type_path = move |cx: &mut App, value: SharedString| {
            set(cx, (!value.is_empty()).then(|| value.as_ref().into()));
        };
        let input = text_input(title, "Automatic", value, type_path, options, window, cx);
        h_flex()
            .w_full()
            .gap_2()
            .child(div().flex_1().child(input))
            .child(
                Button::new("browse")
                    .outline()
                    .label("Browse…")
                    .accessibility_label(format!("{title}: Browse…"))
                    .disabled(options.is_disabled())
                    .with_size(options.size())
                    .on_click(move |_, _, cx| browse(set, cx)),
            )
    })
    .on_reset(
        move |cx| get(config(cx)).is_some(),
        move |_, cx| set(cx, None),
    )
}

fn browse(set: impl Fn(&mut App, Option<PathBuf>) + 'static, cx: &mut App) {
    let paths = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |cx| {
        let paths = match paths.await {
            Ok(Ok(paths)) => paths,
            Ok(Err(err)) => {
                cx.update(|cx| file_chooser_failed(cx, format!("{err:#}")));
                return;
            }
            // Dropped together with the window.
            Err(_) => return,
        };
        if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
            cx.update(|cx| set(cx, Some(path)));
        }
    })
    .detach();
}
