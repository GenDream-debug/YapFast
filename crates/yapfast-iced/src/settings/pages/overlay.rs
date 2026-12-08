//! Overlay settings: master enable toggle, Toggle Overlay Lock keybind
//! recorder, Voice widget appearance, FPS counter widget settings, granular
//! per-widget opacity sliders (10%–100%), and Reset Widget Layout.

use iced::{
    Element,
    widget::{column, row},
};

use super::{OverlayPref, Pref, pref};
use crate::{
    app::Message,
    call::overlay::WidgetId,
    controls::{Kind, action, choices, slider},
    form::{self, switch},
    layout::{OverlayAvatarSize, OverlayDisplayNames, OverlayDisplayUsers, OverlayFpsSource},
    settings::{Page, keybinds},
};

impl<'a> Page<'a> {
    pub(in crate::settings) fn overlay_page(self) -> Element<'a, Message> {
        let settings = self.s;
        let theme = self.cx.look.theme;
        let overlay = &self.cx.layout.overlay;

        let recorded = settings.recorded(keybinds::Target::OverlayLock);
        let recording = recorded.is_some();
        let shown_key = overlay.lock_shortcut_label();
        let record_btn =
            keybinds::record_button(theme, keybinds::Target::OverlayLock, recording, false);

        let narrow = self.cx.look.window.width < 900.0;
        let page_width = (self.cx.look.window.width - 458.0).clamp(288.0, 696.0);
        let capture_width = if narrow { page_width } else { 200.0 };

        let mut shortcut_buttons: Vec<Element<'a, Message>> = vec![
            form::capture(theme, shown_key, recorded, capture_width),
            record_btn,
        ];
        if overlay.lock_shortcut.is_some() && !recording {
            shortcut_buttons.push(
                action(
                    theme,
                    "Reset to default",
                    Kind::Plain,
                    Some(pref(Pref::Overlay(OverlayPref::ResetShortcut))),
                )
                .into(),
            );
        }
        let shortcut_row: Element<'a, Message> = if narrow && shortcut_buttons.len() > 1 {
            let capture = shortcut_buttons.remove(0);
            column![
                capture,
                row(shortcut_buttons)
                    .spacing(8)
                    .align_y(iced::Alignment::Center),
            ]
            .spacing(6)
            .into()
        } else {
            form::buttons(shortcut_buttons)
        };

        let shortcut_note = if recording {
            "Press the key combination you want to toggle overlay lock. Escape cancels."
        } else {
            "Default is SHIFT + ` (also accepts Shift + \\ on ANSI & ISO/IT keyboards). Works in-game and on desktop."
        };

        let avatar_idx = OverlayAvatarSize::ALL
            .iter()
            .position(|&s| s == overlay.avatar_size)
            .unwrap_or(0);
        let names_idx = OverlayDisplayNames::ALL
            .iter()
            .position(|&d| d == overlay.display_names)
            .unwrap_or(0);
        let users_idx = OverlayDisplayUsers::ALL
            .iter()
            .position(|&u| u == overlay.display_users)
            .unwrap_or(0);
        let fps_source_idx = OverlayFpsSource::ALL
            .iter()
            .position(|&s| s == overlay.fps_source)
            .unwrap_or(0);

        let opacity_slider = |label: &'static str, widget: WidgetId, raw: f32| {
            let pct = (raw * 100.0).round().clamp(10.0, 100.0) as u8;
            slider(label, u32::from(pct - 10), 90, move |v| {
                pref(Pref::Overlay(OverlayPref::WidgetOpacity(
                    widget,
                    (10 + v as u8).clamp(10, 100),
                    false,
                )))
            })
            .step(1)
            .shown(format!("{pct}%"))
            .on_release(pref(Pref::Overlay(OverlayPref::WidgetOpacity(
                widget, pct, true,
            ))))
            .view(theme)
        };

        let fps_status_note = match (overlay.fps_source, yapfast_core::fps::read().status) {
            (OverlayFpsSource::GameEtw, yapfast_core::fps::Status::AccessDenied) => {
                "ETW access denied: run Yapfast as Administrator or add your Windows user to the \"Performance Log Users\" group (or switch Source to Watched Stream)."
            }
            (OverlayFpsSource::GameEtw, _) => {
                "Uses out-of-process Windows ETW present events (anti-cheat safe, zero DLL injection). Requires Admin or Performance Log Users membership."
            }
            (OverlayFpsSource::WatchedStream, _) => {
                "Displays the live decoded FPS of the active watched stream."
            }
        };

        form::page([
            switch(
                "Enable Overlay",
                overlay.enabled,
                Some(pref(Pref::Overlay(OverlayPref::Enabled(!overlay.enabled)))),
            )
            .description(
                "Out-of-process transparent always-on-top overlay (anti-cheat safe; works over borderless-fullscreen games and desktop apps).",
            )
            .view(self.cx.look),
            form::rule(theme),
            form::group([
                form::heading(theme, "TOGGLE OVERLAY LOCK"),
                shortcut_row,
                form::note(theme, shortcut_note),
            ]),
            form::rule(theme),
            form::group([
                form::heading(theme, "VOICE WIDGET"),
                form::heading(theme, "AVATAR SIZE"),
                choices(theme, &["Large", "Small"], avatar_idx, |index| {
                    pref(Pref::Overlay(OverlayPref::AvatarSize(index)))
                }),
                form::heading(theme, "DISPLAY NAMES"),
                choices(
                    theme,
                    &["Always", "Only While Speaking", "Never"],
                    names_idx,
                    |index| pref(Pref::Overlay(OverlayPref::DisplayNames(index))),
                ),
                form::heading(theme, "DISPLAY USERS"),
                choices(
                    theme,
                    &["Always", "Only While Speaking"],
                    users_idx,
                    |index| pref(Pref::Overlay(OverlayPref::DisplayUsers(index))),
                ),
            ]),
            form::rule(theme),
            form::group([
                form::heading(theme, "FPS COUNTER WIDGET"),
                switch(
                    "Show FPS Counter Widget",
                    overlay.fps.pinned,
                    Some(pref(Pref::Overlay(OverlayPref::FpsEnabled(
                        !overlay.fps.pinned,
                    )))),
                )
                .description(
                    "Pin the FPS counter widget so it stays visible while the overlay is locked in-game.",
                )
                .view(self.cx.look),
                switch(
                    "Show Frametime (ms)",
                    overlay.fps_show_frametime,
                    Some(pref(Pref::Overlay(OverlayPref::FpsFrametime(
                        !overlay.fps_show_frametime,
                    )))),
                )
                .view(self.cx.look),
                form::heading(theme, "FPS SOURCE"),
                choices(
                    theme,
                    &["Game (Windows ETW)", "Watched Stream"],
                    fps_source_idx,
                    |index| pref(Pref::Overlay(OverlayPref::FpsSource(index))),
                ),
                form::note(theme, fps_status_note),
            ]),
            form::rule(theme),
            form::group([
                form::heading(theme, "WIDGET OPACITY (LOCKED MODE)"),
                opacity_slider("Voice Widget", WidgetId::Voice, overlay.voice.opacity),
                opacity_slider("Streams Widget", WidgetId::Streams, overlay.streams.opacity),
                opacity_slider("Webcams Widget", WidgetId::Webcams, overlay.webcams.opacity),
                opacity_slider(
                    "Notifications Widget",
                    WidgetId::Notifications,
                    overlay.notifications.opacity,
                ),
                opacity_slider("FPS Widget", WidgetId::Fps, overlay.fps.opacity),
                form::note(
                    theme,
                    "Each widget can also be tuned live from its header slider when the overlay is unlocked.",
                ),
            ]),
            form::rule(theme),
            form::group([
                form::heading(theme, "WIDGET LAYOUT"),
                form::buttons([action(
                    theme,
                    "Reset Widget Layout",
                    Kind::Plain,
                    Some(pref(Pref::Overlay(OverlayPref::ResetLayout))),
                )
                .into()]),
                form::note(
                    theme,
                    "Restores Voice, Streams, Webcams, Notifications, and FPS widgets to their default positions, sizes, pin states, and opacity.",
                ),
            ]),
        ])
    }
}
