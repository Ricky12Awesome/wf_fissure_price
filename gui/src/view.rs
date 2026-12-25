use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::group_box::GroupBoxVariant;
use gpui_kit::component::live_region::LiveRegion;
use gpui_kit::component::setting::{Settings, SettingsState};
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, Theme, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Decorations, Entity, IntoElement, SharedString, Subscription, Window, div, px,
};

use crate::TITLE;
use crate::pages::pages;
use crate::store::{self, ConfigStore, Problem};

pub struct SettingsView {
    settings: Entity<SettingsState>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Theme::sync_system_appearance(Some(window), cx);
        Self {
            settings: cx.new(|cx| SettingsState::new(window, cx)),
            _subscriptions: vec![
                cx.observe_global::<ConfigStore>(|_, cx| cx.notify()),
                cx.observe_window_appearance(window, |_, window, cx| {
                    Theme::sync_system_appearance(Some(window), cx);
                }),
                cx.observe_window_activation(window, |_, window, cx| {
                    if window.is_window_active() {
                        store::refresh(cx);
                    }
                }),
            ],
        }
    }

    /// The page on display and the search, for scripts and tests.
    pub fn settings(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    /// What the window says went wrong with the file, if anything.
    pub fn problem(&self, cx: &App) -> Option<SharedString> {
        cx.global::<ConfigStore>()
            .problem()
            .map(|problem| problem.to_string().into())
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = cx.global::<ConfigStore>();
        let content = match store.problem() {
            Some(problem @ Problem::Unreadable(_)) => {
                unreadable(problem.to_string().into(), store.path(), cx).into_any_element()
            }
            _ => Settings::new("settings")
                .state(&self.settings)
                .with_group_variant(GroupBoxVariant::Outline)
                .sidebar_width(px(190.))
                .sidebar_size_range(px(160.)..px(220.))
                .searchable(false)
                .pages(pages(store))
                .into_any_element(),
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            // Most desktops draw one around the window, others leave it to the app.
            .when(
                matches!(window.window_decorations(), Decorations::Client { .. }),
                |this| this.child(TitleBar::new().child(TITLE)),
            )
            .child(div().flex_1().min_h_0().child(content))
            .child(status_bar(cx))
    }
}

/// Settings can't be shown or changed without overwriting what's in the file.
fn unreadable(reason: SharedString, path: &Path, cx: &App) -> impl IntoElement + use<> {
    let path = path.to_path_buf();
    Empty::new()
        .size_full()
        .header(
            EmptyHeader::new()
                .media(
                    EmptyMedia::new()
                        .with_variant(EmptyMediaVariant::Icon)
                        .child(Icon::new(IconName::FileX)),
                )
                .title(EmptyTitle::new().child("Couldn’t read your settings"))
                .description(
                    EmptyDescription::new()
                        .child("Fix the file or move it away, then try again. It wasn’t changed."),
                ),
        )
        .content(
            EmptyContent::new()
                .child(
                    LiveRegion::new("problem", reason)
                        // Points at the mistake with markers below the line.
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_left()
                        .text_sm(),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("open-file")
                                .outline()
                                .label("Open file")
                                .on_click(move |_, _, cx| cx.open_with_system(&path)),
                        )
                        .child(
                            Button::new("try-again")
                                .primary()
                                .label("Try again")
                                .on_click(|_, _, cx| store::reload(cx)),
                        ),
                ),
        )
}

fn status_bar(cx: &App) -> impl IntoElement {
    let store = cx.global::<ConfigStore>();
    let message = match store.problem() {
        // Fills the window instead.
        None | Some(Problem::Unreadable(_)) => div()
            .truncate()
            .child(SharedString::from(store.path().display().to_string())),
        Some(problem) => h_flex()
            .gap_1()
            .text_color(cx.theme().danger)
            .child(Icon::new(IconName::TriangleAlert).xsmall().flex_shrink_0())
            .child(
                LiveRegion::new("problem", problem.to_string())
                    .min_w_0()
                    .truncate(),
            ),
    };
    StatusBar::new().child(
        h_flex()
            .w_full()
            .justify_between()
            .gap_4()
            .child(message.min_w_0())
            .child(
                div()
                    .flex_shrink_0()
                    .child("Changes apply the next time WFFP starts"),
            ),
    )
}
