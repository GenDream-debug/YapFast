//! A call's stage: this account's shared screen first, then the streams of
//! those who film as well in tiles of their own, then everyone. A click on
//! a tile shows it large, with the others in rows beneath, until a click
//! beside it; the large one goes full screen. Under the stage, the call's
//! controls; over it, a line on how the call is. A voice channel this
//! account isn't in shows its Join instead.

use std::time::Duration;

use crate::widgets::scroll_view;
use iced::{
    Alignment, Border, Color, Element, Length, Padding, Rectangle, Size,
    widget::{Space, button, column, container, mouse_area, pin, row, stack, text},
};
use yapfast_core::voice::{self, SharePhase};

use super::{Event, Popup, voice_ready};
use crate::{
    app::{App, Message},
    controls::{self, ROUND, ROUND_GLYPH, bar},
    header,
    media_zoom::StreamZoom,
    pictures::Icon,
    style::{faded, fill, hex, rounded},
    theme::rgb,
    tile::{self, GLASS, NOTE, Tile},
    video::{self, Video},
    widgets::Spot,
};

mod layout;
pub use layout::{
    CORNER, Focus, Pip, Slot, Stage, share_status, shown_at, speaking, status, tiles_by_activity,
};

/// The room a voice channel's stage leaves for the line over it and the
/// controls under it.
pub const CONTROLS: f32 = 111.0;
/// What a tile's name chip takes at its foot, with its margin.
const CHIP_ROOM: f32 = 40.0;
/// How wide the Watch stream pill draws, its 13 px bold words and padding.
const WATCH_PILL: f32 = 112.0;
/// What Start watching multiple streams takes beside it: its 32 px button
/// and the gap.
const ALONGSIDE: f32 = 40.0;

/// About how wide a tile's name chip draws: 14 px bold, a mark's 20 px each,
/// LIVE's 44, and its padding. Enough to tell whether Watch stream fits
/// beside it.
fn chip_width(name: &str, marks: usize, live: bool) -> f32 {
    16.0 + name.chars().count() as f32 * 8.5 + marks as f32 * 20.0 + if live { 44.0 } else { 0.0 }
}

/// The controls' row under the stage: 8 px over the buttons, 16 under.
const CONTROLS_HEIGHT: f32 = 8.0 + ROUND + 16.0;
/// The Hide/Show Members capsule (`60 × 32`), 8 px into the strip's top
/// when shown, and 6 px above the bottom of the stage (14 px over the
/// controls' buttons) when hidden.
pub const MEMBERS_TOGGLE: &str = "stage-members-toggle";
const MEMBERS_WIDTH: f32 = 60.0;
const MEMBERS_HEIGHT: f32 = 32.0;
const MEMBERS_GLYPH: u32 = 24;
const MEMBERS_STRIP_OFFSET: f32 = 8.0;
const MEMBERS_BOTTOM_GAP: f32 = 6.0;

/// The open room is a voice channel: the window shows its call.
pub fn voice_selected(app: &App) -> bool {
    let state = app.client.state();
    state.selected.as_ref().is_some_and(|selected| {
        state
            .rooms
            .iter()
            .any(|room| &room.id == selected && room.voice && !room.direct)
    })
}

/// A voice channel is open on its call, not on its chat.
pub fn voice_panel(app: &App) -> bool {
    voice_selected(app) && !app.client.state().voice_chat
}

/// The open room's call is the one this account is in.
pub fn voice_here(app: &App) -> bool {
    let state = app.client.state();
    state.voice.active() && state.voice.room.is_some() && state.voice.room == state.selected
}

/// The stage shows: its call is open, here or above a DM's messages,
/// or full screen, in a window (closed to the tray, nothing shows).
pub fn stage_shown(app: &App) -> bool {
    app.shell.window.is_some()
        && (voice_here(app) && (voice_panel(app) || crate::call::dm::dm_call(app).is_some())
            || full_shown(app))
}

/// The large tile is over the whole window.
pub fn full_shown(app: &App) -> bool {
    app.call.full && app.client.state().voice.active() && app.call.focus.is_some()
}

/// The stage's size where it shows: full screen, in a voice channel
/// under its header, or above a DM's messages.
pub fn stage_size(app: &App) -> Size {
    if full_shown(app) {
        return app.window;
    }
    // Banners over the call (the preview's line, a notice) take from its
    // height, so the size it was last laid out at wins over the sum below.
    if let Some(seen) = app.call.stage_seen.get() {
        return seen;
    }
    // A theme's floating panes stand `gap` in from the window's top and
    // foot.
    let below_header =
        app.window.height - header::HEIGHT - 1.0 - 2.0 * app.themes.glass_gap(&app.theme.id);
    let (right, height) = if voice_panel(app) {
        (app.window.width, below_header)
    } else {
        // Above a DM's messages, beside its profile panel.
        (
            crate::conversation::chat_right(app),
            crate::call::dm::dm_panel_height(app, below_header),
        )
    };
    let width = right - crate::conversation::chat_left(app);
    Size::new(width, (height - CONTROLS).max(0.0))
}

/// The stage's tiles, the one shown large, where each goes, and how tall
/// they are together.
pub fn stage(app: &App) -> (Vec<Slot>, Option<usize>, Vec<Rectangle>, f32) {
    stage_in(app, stage_size(app))
}

/// Which slots carry live video or screensharing so they get the large
/// primary stage area while audio-only participants shrink into a compact
/// bottom strip.
fn active_slots(voice: &voice::State, stage: &Stage<'_>, slots: &[Slot]) -> Vec<bool> {
    let any_live_media = (voice.sharing.is_some() && !stage.hide_own)
        || !voice.watching.is_empty()
        || voice
            .participants
            .iter()
            .any(|person| person.video.is_some());
    let is_watched = |id: &str| voice.watching.iter().any(|watching| watching.user == id);
    slots
        .iter()
        .map(|slot| match *slot {
            Slot::OwnScreen => !stage.hide_own,
            Slot::Stream(index) => is_watched(&voice.participants[index].id) || !any_live_media,
            Slot::Person(index) => {
                let person = &voice.participants[index];
                person.video.is_some()
                    || (stage.stream_in_tile(person) && (is_watched(&person.id) || !any_live_media))
            }
        })
        .collect()
}

/// The call's stage with popped-out tiles removed and the local shared-screen
/// preview hidden unless toggled on.
fn stage_of<'a>(app: &'a App, out: &'a [Focus]) -> Stage<'a> {
    Stage::of(&app.client.state().voice)
        .without(out)
        .hide_own(!app.call.show_own_stream)
}

/// The same on a stage of `size`.
fn stage_in(app: &App, size: Size) -> (Vec<Slot>, Option<usize>, Vec<Rectangle>, f32) {
    let voice = &app.client.state().voice;
    let out = popped(app);
    let stage = stage_of(app, &out);
    let slots = stage.slots();
    let active = active_slots(voice, &stage, &slots);
    let focused = app.call.focus.as_ref().and_then(|focus| stage.slot(focus));
    let full = full_shown(app);
    let (tiles, content) = tiles_by_activity(
        &active,
        focused,
        size,
        full,
        !full && crate::call::members_hidden(app),
    );
    (slots, focused, tiles, content)
}

/// What the corner picture shows while the call is off screen.
pub fn corner(app: &App) -> Pip {
    let voice = &app.client.state().voice;
    if app.shell.window.is_none()
        || !crate::signin::workspace(app)
        || !voice.active()
        || stage_shown(app)
    {
        return Pip::None;
    }
    let watching: Vec<&str> = voice
        .watching
        .iter()
        .map(|watching| watching.user.as_str())
        .collect();
    stage_of(app, &popped(app)).pip(app.call.focus.as_ref(), &watching)
}

/// The corner's tile, by its place on the stage.
pub fn corner_place(app: &App) -> Option<usize> {
    stage_of(app, &popped(app)).pip_slot(corner(app))
}

/// The tiles popped out into windows of their own.
pub fn popped(app: &App) -> Vec<Focus> {
    app.call
        .popouts
        .iter()
        .map(|popout| popout.tile.clone())
        .collect()
}

/// A tile shown large that's gone (its stream ended, they left) shows
/// none.
pub fn keep_focus(app: &mut App) {
    let out = popped(app);
    let stage = stage_of(app, &out);
    if app
        .call
        .focus
        .as_ref()
        .is_some_and(|focus| stage.slot(focus).is_none())
    {
        app.call.focus = None;
        app.call.full = false;
        app.call.stream_zoom = StreamZoom::default();
    }
}

/// Tells each camera where its tile shows, or that it doesn't, so frames
/// are made only for tiles in sight, at their size, and whether it's
/// large; and has [`video::frames`] look for frames from those that
/// show: cameras, each stream watched whose tile is in sight, the screen
/// shared, a message's video. With the call off screen, the corner's
/// shows there; a tile popped out shows in its window, at its size. A
/// stream watched that shows nowhere has its frames left untaken, so its
/// worker makes it no pictures.
pub fn place_videos(app: &mut App) {
    let shown = stage_shown(app);
    let (slots, focused, tiles, content) = stage(app);
    let height = stage_size(app).height;
    let scrolled = if content <= height + 0.5 {
        0.0
    } else {
        app.call.scrolled
    };
    let corner = corner(app);
    let voice = &app.client.state().voice;
    let mut sources = video::Sources::default();
    // The camera Voice's settings try.
    if let Some(feed) = app.camera_test() {
        sources
            .feeds
            .push((crate::settings::voice::CAMERA_TEST.to_owned(), feed.clone()));
    }
    // In the window's pixels.
    let scale = app.device_scale();
    let corner_pixels = {
        let size = crate::call::corner::corner_size(app);
        (
            (size.width * scale).round() as u32,
            (size.height * scale).round() as u32,
        )
    };
    for (place, slot) in slots.iter().enumerate() {
        let Slot::Person(index) = *slot else {
            continue;
        };
        let person = &voice.participants[index];
        let Some(feed) = &person.video else {
            continue;
        };
        let in_corner = corner == Pip::Camera(index);
        let at = if in_corner {
            Some(corner_pixels)
        } else {
            shown
                .then(|| shown_at(tiles[place], scrolled, height, scale))
                .flatten()
        };
        feed.show_at(at);
        feed.show_large(shown && !in_corner && focused == Some(place));
        if at.is_some() {
            sources.feeds.push((person.id.clone(), feed.clone()));
        }
    }
    // A tile popped out shows large in its own window, at that window's
    // size.
    let out = popped(app);
    for popout in &app.call.popouts {
        let pixels = popout.pixels(scale);
        match &popout.tile {
            Focus::Person(id) => {
                if let Some(person) = voice.participants.iter().find(|person| &person.id == id)
                    && let Some(feed) = &person.video
                {
                    feed.show_at(Some(pixels));
                    feed.show_large(true);
                    sources.feeds.push((person.id.clone(), feed.clone()));
                }
            }
            Focus::Stream(id) => {
                if let Some(frames) = voice
                    .watching
                    .iter()
                    .find(|watching| &watching.user == id)
                    .and_then(|watching| watching.frames.as_ref())
                {
                    sources.mapped.push((stream_key(id), frames.clone()));
                }
            }
            Focus::OwnScreen => {}
        }
    }
    // Streams and webcams pinned into the modular overlay keep receiving frames
    // even when Yapfast's main window is minimized or in the tray.
    if app.call.overlay.window.is_some() {
        let overlay_scale = app
            .call
            .overlay
            .window
            .as_ref()
            .and_then(|w| w.monitor)
            .map_or(scale, |m| m.scale.max(0.5));
        let pixels = app
            .call
            .overlay
            .webcam_pixels(&app.layout.overlay, overlay_scale);
        for id in &app.call.overlay.pinned_webcams {
            if let Some(person) = voice.participants.iter().find(|person| &person.id == id)
                && let Some(feed) = &person.video
            {
                feed.show_at(Some(pixels));
                sources.feeds.push((person.id.clone(), feed.clone()));
            }
        }
        for id in &app.call.overlay.pinned_streams {
            if let Some(frames) = voice
                .watching
                .iter()
                .find(|watching| &watching.user == id)
                .and_then(|watching| watching.frames.as_ref())
            {
                sources.mapped.push((stream_key(id), frames.clone()));
            }
        }
    }
    let stage = stage_of(app, &out);
    for watching in &voice.watching {
        let Some(frames) = &watching.frames else {
            continue;
        };
        let streamer = voice
            .participants
            .iter()
            .position(|person| person.id == watching.user);
        let in_corner = streamer.is_some_and(|person| corner == Pip::Watched(person));
        let in_sight = shown
            && stage
                .slot(&Focus::Stream(watching.user.clone()))
                .and_then(|place| tiles.get(place))
                .and_then(|&bounds| shown_at(bounds, scrolled, height, scale))
                .is_some();
        if in_corner || in_sight {
            sources
                .mapped
                .push((stream_key(&watching.user), frames.clone()));
        }
    }
    if let Some(sharing) = &voice.sharing {
        let in_sight = shown
            && stage
                .slot(&Focus::OwnScreen)
                .and_then(|place| tiles.get(place))
                .and_then(|&bounds| shown_at(bounds, scrolled, height, scale))
                .is_some();
        // In a window of its own it shows whichever window has the focus.
        let window = out.contains(&Focus::OwnScreen);
        let visible = in_sight || corner == Pip::Shared || window;
        sharing
            .frames
            .set_preview_paused(!visible || !(app.shell.focused || window));
        // Keep the last frame in the visible tile while the window is unfocused.
        if visible {
            sources
                .mapped
                .push((OWN_SCREEN.to_owned(), sharing.frames.clone()));
        }
    }
    // A message's video, wherever it plays.
    let mut clip = false;
    if let Some(playing) = &app.client.state().video
        && let Some(frames) = &playing.frames
    {
        clip = true;
        sources.mapped.push((
            format!("clip:{}/{}", playing.item, playing.index),
            frames.clone(),
        ));
    }
    if !clip {
        app.playback.clip_time = None;
    }
    app.video.set(sources);
}

/// New frames that change the view: a source's first, or a message's
/// video's, how far it's got.
pub fn frames_found(app: &mut App, clip_time: Option<u64>) {
    if clip_time.is_some() {
        app.playback.clip_time = clip_time;
    }
}

/// A tile was clicked, by its place, and is shown large; or beside the
/// tiles, and none is.
pub fn focus_tile(app: &mut App, place: Option<usize>) {
    let out = popped(app);
    let focus = place.and_then(|place| stage_of(app, &out).focus_at(place));
    if focus != app.call.focus {
        app.call.stream_zoom = StreamZoom::default();
    }
    app.call.focus = focus;
    if app.call.focus.is_none() {
        app.call.full = false;
    }
    place_videos(app);
}

/// A frame by its key, fitted into its tile with `corners` cut round
/// on `behind` (none full screen).
pub fn frame<'a>(
    app: &'a App,
    key: &str,
    corners: Option<(u32, u32)>,
) -> Option<Element<'a, Message>> {
    frame_with_opacity(app, key, corners, 1.0)
}

/// Like [`frame`], rendered at `opacity` (`0.0..=1.0`), used by overlay widgets.
pub fn frame_with_opacity<'a>(
    app: &'a App,
    key: &str,
    corners: Option<(u32, u32)>,
    opacity: f32,
) -> Option<Element<'a, Message>> {
    app.video.has(key).then(|| {
        let video = Video::new(&app.video, key, Color::BLACK)
            .scale(app.device_scale())
            .opacity(opacity);
        let video = match corners {
            Some((radius, behind)) => video.corners(radius, behind),
            None => video,
        };
        Element::from(video)
    })
}

pub(crate) fn zoomed_frame<'a>(
    app: &'a App,
    key: &str,
    corners: Option<(u32, u32)>,
    zoom: StreamZoom,
) -> Option<Element<'a, Message>> {
    app.video.has(key).then(|| {
        let video = Video::new(&app.video, key, Color::BLACK)
            .scale(app.device_scale())
            .zoom(zoom);
        let video = match corners {
            Some((radius, behind)) => video.corners(radius, behind),
            None => video,
        };
        Element::from(video)
    })
}

/// A stream's frame; shown large, it comes closer with the wheel and moves
/// with a drag while it is, as Discord's client zooms a focused stream.
fn stream_frame<'a>(
    app: &'a App,
    key: &str,
    corners: Option<(u32, u32)>,
    large: bool,
) -> Option<Element<'a, Message>> {
    if !large {
        return frame(app, key, corners);
    }
    let zoom = app.call.stream_zoom;
    let frame = zoomed_frame(app, key, corners, zoom)?;
    Some(zoom.view(
        frame,
        |notches, at| Message::Call(Event::ZoomStream(notches, at)),
        |by| Message::Call(Event::PanStream(by)),
    ))
}

/// Holds the last frame under a note while the outgoing preview is paused,
/// in the words of Discord's client.
pub(super) fn paused_share_preview(content: Element<'_, Message>) -> Element<'_, Message> {
    let note = column![
        text("Your stream is still running!")
            .size(14)
            .color(Color::WHITE)
            .align_x(Alignment::Center),
        text("We’ve paused this preview to save your resources.")
            .size(13)
            .color(NOTE)
            .align_x(Alignment::Center),
    ]
    .spacing(4)
    .align_x(Alignment::Center);
    stack![
        content,
        container(note)
            .padding([0, 12])
            .center(Length::Fill)
            .style(|_| container::Style {
                background: Some(Color::from_rgba(0.07, 0.08, 0.11, 0.85).into()),
                ..Default::default()
            }),
    ]
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

/// A voice channel's view: its header, then its call's stage with the
/// controls, or its Join while this account is elsewhere.
pub fn call_view(app: &App) -> Element<'_, Message> {
    let line = bar(app.theme.outline_chat, Length::Fill, 1);
    let body = if voice_here(app) {
        call_panel(app)
    } else {
        join_view(app)
    };
    // As Slint: the header and the banners stay the conversation's; the
    // stage under them takes the theme's `call` ground, art and glass
    // (the stock stage paints its own only where it differs from the
    // chat's, as a ground under the video is drawn again every frame).
    let theme = &app.theme;
    let body = if app.theme.packaged() {
        crate::theme_art::surface(
            body,
            app.ctx(),
            yapfast_core::themes::package::art::ArtSurface::Call,
        )
    } else {
        let stage = (theme.stage != theme.chat).then_some(theme.stage);
        container(body)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| stage.map(fill).unwrap_or_default())
            .into()
    };
    // A theme's box frame round the conversation frames the call too, as
    // Slint's chat column holds the stage.
    let header = app.ctx().header;
    let box_name = if header.direct {
        header.name.clone()
    } else {
        format!("#{}", header.name)
    };
    let below = crate::theme_chrome::boxed(
        column![]
            .extend(crate::banners::view(app.ctx()))
            .push(body)
            .width(Length::Fill)
            .height(Length::Fill),
        app.ctx(),
        yapfast_core::themes::chrome::Pane::Chat,
        &box_name,
        None,
    );
    column![crate::header::view(app.ctx()), line]
        .push(below)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// The call this account is in: the line over the stage, the stage
/// (unless it's full screen), and the controls.
pub fn call_panel(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    let description = voice_description(app);
    let hint = [CALL_HINT, VOICE_HINT].contains(&description.as_str());
    let words: Element<'_, Message> = if hint && app.layout.hide_voice_hint {
        Space::new().width(Length::Fill).into()
    } else {
        let words = text(description).size(14).color(theme.muted);
        if hint {
            row![words, hint_close(app)]
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
        } else {
            words.align_x(Alignment::Center).width(Length::Fill).into()
        }
    };
    let line = container(words)
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .padding(Padding {
            top: 16.0,
            left: 16.0,
            right: 16.0,
            bottom: 0.0,
        })
        .height(CONTROLS - CONTROLS_HEIGHT);
    // The stage takes the height left between the line and the controls,
    // so the controls always sit under the tiles, whatever shows above.
    let stage: Element<'_, Message> = if full_shown(app) {
        Space::new().width(Length::Fill).height(Length::Fill).into()
    } else {
        stage_view(app)
    };
    // The stage takes what's left, so the controls always show (the
    // banners over the call take room the stage's size doesn't know).
    let stage = container(stage).height(Length::Fill).clip(true);
    // With the strip hidden, Show Members sits 6 px over the stage's foot,
    // whatever room the banners leave the stage.
    let stage: Element<'_, Message> = if has_strip(app) && crate::call::members_hidden(app) {
        stack![
            stage,
            container(members_toggle(app))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::End)
                .padding(Padding {
                    bottom: MEMBERS_BOTTOM_GAP,
                    ..Padding::ZERO
                })
        ]
        .into()
    } else {
        stage.into()
    };
    column![line, stage, call_controls(app)]
        .height(Length::Fill)
        .into()
}

/// The line over a DM's call, and a voice channel's, once others are in
/// it; its close button hides it for good.
const CALL_HINT: &str = "The call stays connected while you browse other conversations.";
const VOICE_HINT: &str = "Voice stays connected while you browse other conversations.";

/// The hint's close button, which hides it for good.
fn hint_close(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    let hover = theme.hover;
    let face = crate::widgets::Hover::new(
        app.look().glyph(Icon::X, 14, theme.muted).boxed(20),
        app.look().glyph(Icon::X, 14, theme.text).boxed(20),
    );
    let close = button(face)
        .padding(0)
        .on_press(Message::Call(Event::HideHint))
        .style(move |_, status| iced::widget::button::Style {
            background: controls::lights(status).then(|| hover.into()),
            border: crate::style::round(4),
            ..Default::default()
        });
    iced::widget::tooltip(
        close,
        controls::tip(theme, "Don't show again"),
        iced::widget::tooltip::Position::Top,
    )
    .gap(6)
    .into()
}

/// What the line over the stage, or a channel's Join, says of the call.
pub fn voice_description(app: &App) -> String {
    let state = app.client.state();
    let voice = &state.voice;
    let room = state.selected_room();
    let present = room.map_or(&[][..], |room| room.people.as_slice());
    if room.is_some_and(|room| room.locked) {
        return "Your roles on this Discord server don't let you join this channel.".into();
    }
    if let Some(room) = crate::call::dm::dm_call(app).filter(|_| voice_here(app)) {
        let ringing: Vec<&str> = room
            .ringing
            .iter()
            .map(|person| person.name.as_str())
            .collect();
        return if !ringing.is_empty() {
            format!("Calling {}...", ringing.join(", "))
        } else if voice.participants.len() == 1 {
            "Nobody else is in the call yet.".into()
        } else {
            CALL_HINT.into()
        };
    }
    if voice_here(app) {
        return if voice.participants.len() == 1 {
            "You're here alone. Stay as long as you like; others can join later.".into()
        } else {
            VOICE_HINT.into()
        };
    }
    let join = if joins_muted(app) {
        "Join muted and hang out."
    } else {
        "Join and hang out."
    };
    if present.is_empty() {
        format!("{join} The channel stays here when empty.")
    } else {
        format!("{} here. {join}", super::who_is_here(present))
    }
}

/// The next call starts muted.
pub fn joins_muted(app: &App) -> bool {
    !app.layout.unmute_on_join.unwrap_or(true) || app.layout.deafen_on_join
}

/// A voice channel this account isn't in: what it is, and a way to join.
fn join_view(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    let state = app.client.state();
    let id = state.selected.clone().unwrap_or_default();
    let raised = theme.raised;
    let badge = container(app.look().glyph(Icon::Volume, 38, theme.secondary))
        .center(80)
        .style(move |_| rounded(raised, 40));
    let mut panel = column![
        badge,
        text(app.header.name.as_str())
            .size(26)
            .font(crate::fonts::BOLD)
            .color(theme.text)
            .wrapping(text::Wrapping::None),
        text(voice_description(app))
            .color(theme.secondary)
            .align_x(Alignment::Center),
    ]
    .spacing(14)
    .padding(32)
    .align_x(Alignment::Center);
    let encrypted = state.preview
        || state
            .selected_room()
            .is_some_and(|room| room.call_encrypted());
    if !encrypted {
        panel = panel.push(
            text("This channel is unencrypted. Yapfast only joins encrypted voice channels.")
                .size(15)
                .color(theme.accent)
                .align_x(Alignment::Center),
        );
    }
    let label = if state.voice.active() {
        "Switch voice channel"
    } else {
        "Join voice"
    };
    let can_join = app.client.state().can_join_voice(&id);
    let join: Element<'_, Message> = controls::action(
        theme,
        label,
        controls::Kind::Primary,
        can_join.then(|| Message::Call(Event::Join(id))),
    )
    .into();
    panel = panel.push(container(join).padding(Padding {
        top: 6.0,
        ..Padding::ZERO
    }));
    container(panel).center(Length::Fill).into()
}

/// The stage: the tiles where they go, scrolled when they're taller
/// than it, with the Hide/Show Members toggle when a tile is focused
/// beside others.
pub fn stage_view(app: &App) -> Element<'_, Message> {
    if full_shown(app) {
        return stage_at(app, app.window);
    }
    iced::widget::responsive(move |size| {
        app.call.stage_seen.set(Some(size));
        stage_at(app, size)
    })
    .into()
}

/// The stage laid out at `size`, the room the window gives it.
fn stage_at(app: &App, size: Size) -> Element<'_, Message> {
    let full = full_shown(app);
    let (slots, focused, tiles, content) = stage_in(app, size);
    // Every tile in a window of its own leaves the stage saying so, as
    // Discord's client does.
    if slots.is_empty() && !app.call.popouts.is_empty() {
        return container(
            text("All Participants Are Popped Out")
                .size(20)
                .color(app.theme.text),
        )
        .center(Length::Fill)
        .into();
    }
    let has_strip = has_strip(app);
    // A click beside the large tile shows the grid again.
    let beside = if focused.is_some() && !full {
        Message::Call(Event::Focus(None))
    } else {
        Message::Nothing
    };
    let mut layers =
        stack![mouse_area(Space::new().width(Length::Fill).height(Length::Fill)).on_press(beside)];
    for (place, (slot, bounds)) in slots.iter().zip(&tiles).enumerate() {
        if bounds.width <= 0.0 || (full && focused != Some(place)) {
            continue;
        }
        let tile = stage_tile(app, place, *slot, *bounds, focused == Some(place), full);
        layers = layers.push(pin(tile).x(bounds.x).y(bounds.y));
    }
    let voice = &app.client.state().voice;
    let out = popped(app);
    let stage = stage_of(app, &out);
    let active = active_slots(voice, &stage, &slots);
    let toggle_x = ((size.width - MEMBERS_WIDTH) / 2.0).max(0.0);
    if has_strip
        && !crate::call::members_hidden(app)
        && let Some(strip_top) = tiles
            .iter()
            .enumerate()
            .find(|&(place, bounds)| {
                bounds.width > 0.0
                    && if focused.is_some() {
                        focused != Some(place)
                    } else {
                        !active.get(place).copied().unwrap_or(false)
                    }
            })
            .map(|(_, bounds)| bounds.y)
    {
        let y = (strip_top + MEMBERS_STRIP_OFFSET).clamp(0.0, (content - MEMBERS_HEIGHT).max(0.0));
        layers = layers.push(pin(members_toggle(app)).x(toggle_x).y(y));
    }
    let grid = layers.width(size.width).height(content);
    let panel: Element<'_, Message> = if content <= size.height + 0.5 {
        container(grid)
            .width(size.width)
            .height(size.height)
            .clip(true)
            .into()
    } else {
        scroll_view(grid)
            .width(size.width)
            .height(size.height)
            .on_scroll(|viewport| Message::Call(Event::Scrolled(viewport.absolute_offset().y)))
            .into()
    };
    panel
}

/// Whether the Hide/Show Members pill shows: either a tile is focused beside
/// others, or active video/stream tiles sit above a compact inactive strip.
fn has_strip(app: &App) -> bool {
    if full_shown(app) {
        return false;
    }
    let voice = &app.client.state().voice;
    let out = popped(app);
    let stage = stage_of(app, &out);
    let slots = stage.slots();
    if slots.len() <= 1 {
        return false;
    }
    let focused = app.call.focus.as_ref().and_then(|focus| stage.slot(focus));
    if focused.is_some_and(|place| place < slots.len()) {
        return true;
    }
    let active = active_slots(voice, &stage, &slots);
    active.iter().any(|&on| on) && active.iter().any(|&on| !on)
}

/// The pill toggling the bottom participant strip under a large tile: a
/// chevron and the users icon on a 60×32 capsule, with its tooltip above.
fn members_toggle(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    let (icon, label) = if crate::call::members_hidden(app) {
        (Icon::ChevronUp, "Show Members")
    } else {
        (Icon::ChevronDown, "Hide Members")
    };
    let (rest, lit) = if theme.bonfire {
        (hex(0x2c2d32), hex(0x38393b))
    } else {
        (theme.button_default, theme.button_default_hover)
    };
    let face = container(
        row![
            app.look().glyph(icon, MEMBERS_GLYPH, theme.text),
            app.look().glyph(Icon::Users, MEMBERS_GLYPH, theme.text),
        ]
        .spacing(0)
        .align_y(Alignment::Center),
    )
    .id(iced::widget::Id::new(MEMBERS_TOGGLE))
    .width(MEMBERS_WIDTH)
    .height(MEMBERS_HEIGHT)
    .padding(Padding {
        left: 4.0,
        right: 8.0,
        ..Padding::ZERO
    })
    .align_y(Alignment::Center);
    let toggle = button(face)
        .padding(0)
        .width(MEMBERS_WIDTH)
        .height(MEMBERS_HEIGHT)
        .on_press(Message::Call(Event::ToggleMembers))
        .style(controls::lit_style(Some(rest), lit, MEMBERS_HEIGHT / 2.0));
    iced::widget::tooltip(
        toggle,
        controls::tip(theme, label),
        iced::widget::tooltip::Position::Top,
    )
    .gap(6)
    .into()
}

/// One tile on the stage.
fn stage_tile(
    app: &App,
    place: usize,
    slot: Slot,
    bounds: Rectangle,
    large: bool,
    full: bool,
) -> Element<'_, Message> {
    let theme = &app.theme;
    let voice = &app.client.state().voice;
    let out = popped(app);
    let stage = stage_of(app, &out);
    let size = bounds.size();
    let corners = (!full).then(|| (tile::RADIUS as u32, rgb(theme.stage)));
    let watched = |id: &str| voice.watching.iter().find(|watching| watching.user == id);
    let watch_viewers = |watching: &'_ voice::Watching| {
        stream_viewers(app, &watching.viewers, Some(&watching.user))
    };
    let mut stop = None;
    let mut viewers = None;
    let mut can_popout = false;
    let mut on_press = Message::Call(Event::Focus(Some(place)));
    let mut stream_person_key: Option<String> = None;
    let mut overlay_title: Option<(String, bool)> = None;
    let right;
    // A stream's picture shows, which the zoom controls bring closer.
    let mut zooms = false;
    let mut tile = match slot {
        Slot::OwnScreen => {
            can_popout = true;
            let sharing = voice.sharing.as_ref();
            let live = sharing.is_some_and(|sharing| sharing.phase == SharePhase::Live);
            let status = share_status(voice);
            right = voice
                .participants
                .iter()
                .find(|person| person.local)
                .map(|person| person.id.clone());
            let framed = stream_frame(app, OWN_SCREEN, corners, large);
            zooms = framed.is_some();
            let note = (!live && framed.is_some()).then_some(status);
            viewers = sharing.and_then(|sharing| stream_viewers(app, &sharing.viewers, None));
            let content =
                framed.unwrap_or_else(|| tile::note(app.look(), Some(Icon::ScreenShare), status));
            let content = if live && !app.shell.focused {
                paused_share_preview(content)
            } else {
                content
            };
            let mut tile = Tile::new(size, content, Some(Color::BLACK));
            if !(large || full) {
                tile = tile.chip(tile::chip(
                    app.look(),
                    Vec::new(),
                    "Your screen",
                    live,
                    note,
                ));
            } else {
                overlay_title = Some(("Your screen".to_owned(), live));
            }
            tile
        }
        Slot::Stream(index) => {
            let person = &voice.participants[index];
            right = Some(person.id.clone());
            let content = if let Some(watching) = watched(&person.id) {
                can_popout = true;
                viewers = watch_viewers(watching);
                stop = Some(person.id.clone());
                stream_person_key = Some(person.person.clone());
                if large || full {
                    overlay_title = Some((person.user.clone(), true));
                }
                let framed = stream_frame(app, &stream_key(&person.id), corners, large);
                zooms = framed.is_some();
                framed.unwrap_or_else(|| tile::note(app.look(), None, watch_status(watching)))
            } else {
                on_press = Message::Call(Event::Watch(person.id.clone()));
                let column = column![
                    app.look().glyph(Icon::ScreenShare, 30, NOTE),
                    watch_offer(app, &person.id, watch_pill(app)),
                ]
                .spacing(10)
                .align_x(Alignment::Center);
                container(column).center(Length::Fill).into()
            };
            let mut tile = Tile::new(size, content, Some(Color::BLACK));
            if !(large || full) || stream_person_key.is_none() {
                tile = tile.chip(tile::chip(
                    app.look(),
                    vec![(Icon::ScreenShare, Color::WHITE)],
                    &person.user,
                    true,
                    None,
                ));
            }
            tile
        }
        Slot::Person(index) => {
            let person = &voice.participants[index];
            right = Some(person.id.clone());
            // Someone who shares without a camera shows the stream in
            // their tile, once it's watched; until then a click watches
            // it.
            let streams_here = stage.stream_in_tile(person);
            let watching = watched(&person.id).filter(|_| streams_here);
            let watched = watching.is_some();
            let filmed = person
                .video
                .as_ref()
                .and_then(|_| frame(app, &person.id, corners));
            can_popout = filmed.is_some() || watched;
            let (content, ground) = if let Some(filmed) = filmed {
                (filmed, Color::BLACK)
            } else if let Some(watching) = watching {
                viewers = watch_viewers(watching);
                stop = Some(person.id.clone());
                stream_person_key = Some(person.person.clone());
                if large || full {
                    overlay_title = Some((person.user.clone(), true));
                }
                let framed = stream_frame(app, &stream_key(&person.id), corners, large);
                zooms = framed.is_some();
                let content =
                    framed.unwrap_or_else(|| tile::note(app.look(), None, watch_status(watching)));
                (content, Color::BLACK)
            } else {
                // Their picture until their camera's first frame, as
                // without one; a camera whose frames stop keeps its
                // last.
                // On a small or compact tile the picture sits above the
                // name's chip rather than behind it.
                let compact = size.height < 90.0;
                let small = size.height < 200.0;
                let below = if compact {
                    24.0
                } else if small {
                    CHIP_ROOM
                } else {
                    16.0
                };
                let mut side = if compact {
                    (size.height - 28.0).clamp(18.0, 32.0)
                } else {
                    (size.height * 0.45).min(80.0)
                };
                if !compact && small {
                    side = side.min(size.height - below - 8.0).max(16.0);
                }
                let side = side.round();
                let opacity = if person.connected { 1.0 } else { 0.5 };
                let uid = person.id.parse::<u64>().ok();
                let synced_dec = uid.and_then(
                    yapfast_core::yapfast_discord::collectibles::local_avatar_decoration_for,
                );
                let synced_avatar = uid
                    .and_then(yapfast_core::yapfast_discord::collectibles::local_custom_avatar_for);
                let local_dec = synced_dec.as_deref().or_else(|| {
                    person
                        .local
                        .then(|| app.client.state().account_decoration.as_deref())
                        .flatten()
                });
                let local_dec = app.client.state().cosmetics.decoration(local_dec);
                let effective_avatar = synced_avatar.as_deref().or(person.avatar.as_deref());
                let play_dec = app.client.state().cosmetics.moving && speaking(person);
                let avatar = app.ctx().face(
                    crate::pictures::Face::new(effective_avatar, &person.user, side)
                        .opacity(opacity)
                        .decoration(local_dec, play_dec)
                        .animate(play_dec),
                );
                let content = container(avatar).center(Length::Fill).padding(Padding {
                    bottom: below,
                    ..Padding::ZERO
                });
                (content.into(), theme.raised)
            };
            if streams_here && !watched {
                on_press = Message::Call(Event::Watch(person.id.clone()));
            }
            let mut marks = Vec::new();
            if person.speaking_blocked || (person.muted && !person.deafened) {
                marks.push((Icon::MicOff, theme.danger));
            }
            if person.deafened {
                marks.push((Icon::HeadphoneOff, theme.danger));
            }
            let marks_count = marks.len();
            let said = status(person);
            let note =
                (!matches!(said, "Muted" | "Deafened" | "Speaking" | "Listening")).then_some(said);
            // A stream with a tile of its own is LIVE there.
            let live = person.streaming && (person.local || person.video.is_none());
            let mut tile =
                Tile::new(size, content, Some(ground)).ring(speaking(person).then_some(theme.live));
            if !(large || full) || stream_person_key.is_none() {
                tile = tile.chip(tile::chip_in(
                    app.look(),
                    marks,
                    &person.user,
                    call_name_font(app, &person.person),
                    live,
                    note,
                ));
            }
            if person.local && voice.camera_phase == voice::CameraPhase::Starting {
                tile = tile.top_left(tile::pill("Starting camera...", GLASS, Color::WHITE));
            }
            if streams_here && !watched && size.height < 90.0 {
                tile = tile.top_right(
                    row![
                        tile::glass_button(
                            app.look(),
                            Icon::Eye,
                            "Watch stream",
                            Message::Call(Event::Watch(person.id.clone())),
                        ),
                        tile::glass_button(
                            app.look(),
                            Icon::Link,
                            "Pop Out Stream",
                            Message::Call(Event::PopOut(Focus::Stream(person.id.clone()))),
                        ),
                    ]
                    .spacing(4)
                    .into(),
                );
            } else if streams_here && !watched && size.height < 200.0 {
                // A small tile keeps its picture where its neighbours' are:
                // Watch stream goes on the chip's line, opposite it, or as
                // its icon alone where both don't fit.
                let chip = chip_width(&person.user, marks_count, live);
                let room = size.width - 2.0 * 10.0 - 8.0;
                let corner: Element<'_, Message> = if room >= chip + WATCH_PILL + ALONGSIDE {
                    watch_offer(app, &person.id, watch_pill(app))
                } else if room >= chip + WATCH_PILL {
                    // As tall as the chip, so the two share its line.
                    watch_pill(app)
                } else {
                    tile::glass_button(
                        app.look(),
                        Icon::Eye,
                        "Watch stream",
                        Message::Call(Event::Watch(person.id.clone())),
                    )
                };
                tile = tile.bottom_right(corner);
            } else if streams_here && !watched {
                tile = tile.top_right(watch_offer(app, &person.id, watch_pill(app)));
            }
            tile
        }
    };
    tile = tile.surface(theme, "call");
    if full {
        tile = tile.square();
    }
    let has_overlay_chrome =
        can_popout || stop.is_some() || stream_person_key.is_some() || large || full;
    if has_overlay_chrome && size.width >= 140.0 && size.height >= 90.0 {
        let mut top_left = row![].spacing(8).align_y(Alignment::Center);
        if large || full {
            top_left = top_left.push(back_to_grid_pill(app));
            if let Some((name, live)) = overlay_title {
                top_left = top_left.push(stream_title_pill(app, name, live));
            }
        }
        let mut top_right = row![].spacing(8).align_y(Alignment::Center);
        if let Some(viewers) = viewers {
            top_right = top_right.push(viewers);
        }
        if large && zooms {
            top_right = top_right.push(zoom_controls(app, app.call.stream_zoom, None));
        }
        if can_popout {
            let target = stage.tile_of(slot);
            top_right = top_right.push(tile::glass_button(
                app.look(),
                Icon::Link,
                crate::call::popout::pop_out_label(app, &target),
                Message::Call(Event::PopOut(target)),
            ));
        }
        if let Some(user) = stop {
            top_right = top_right.push(glass_danger_button(
                app,
                Icon::X,
                "Stop watching",
                Message::Call(Event::StopWatching(user)),
            ));
        }
        let top_bar = row![top_left, Space::new().width(Length::Fill), top_right]
            .width(Length::Fill)
            .align_y(Alignment::Center);

        let mut bottom_left = row![].spacing(8).align_y(Alignment::Center);
        let mut bottom_right = row![].spacing(8).align_y(Alignment::Center);
        if large || full {
            if let Some(key) = stream_person_key {
                bottom_left = bottom_left.push(stream_volume_control(app, key, 88.0));
            }
            let (icon, label) = if full {
                (Icon::Minimize, "Exit full screen")
            } else {
                (Icon::Maximize, "Full screen")
            };
            bottom_right = bottom_right.push(tile::glass_button(
                app.look(),
                icon,
                label,
                Message::Call(Event::Full(!full)),
            ));
        } else {
            if let Some(key) = stream_person_key
                && size.width >= 300.0
            {
                let slider_w = if size.width >= 420.0 { 80.0 } else { 56.0 };
                bottom_right = bottom_right.push(stream_volume_control(app, key, slider_w));
            }
            if can_popout {
                bottom_right = bottom_right.push(tile::glass_button(
                    app.look(),
                    Icon::Maximize,
                    "Full screen",
                    Message::Call(Event::FocusFull(place)),
                ));
            }
        }
        let bottom_sides = row![bottom_left, Space::new().width(Length::Fill), bottom_right]
            .width(Length::Fill)
            .align_y(Alignment::Center);
        let bottom_bar: Element<'_, Message> = if full {
            stack![
                container(bottom_sides)
                    .width(Length::Fill)
                    .align_y(Alignment::Center),
                container(fullscreen_controls(app))
                    .width(Length::Fill)
                    .center_x(Length::Fill)
                    .align_y(Alignment::Center),
            ]
            .into()
        } else {
            bottom_sides.into()
        };
        let pad = if full { 16 } else { 10 };
        let overlay = column![
            container(top_bar).width(Length::Fill).padding(pad),
            Space::new().height(Length::Fill),
            container(bottom_bar).width(Length::Fill).padding(pad),
        ]
        .width(size.width)
        .height(size.height);
        tile = tile
            .hovered(overlay.into(), false)
            .hover_grace(Duration::from_millis(220))
            .hover_scrims(
                if full { 88.0 } else { 64.0 },
                if full { 108.0 } else { 76.0 },
                0.74,
            );
        if full {
            tile = tile.hover_idle(Duration::from_secs(3));
        }
    } else if let Some(viewers) = viewers {
        tile = tile.top_right(viewers);
    }
    if large {
        on_press = Message::Nothing;
        tile = tile.on_double(Message::Call(Event::Full(!full)));
    }
    // Its menu, the person's voice menu with the tile's Pop Out.
    if let (Some(user), Some(room)) = (right, voice.room.clone()) {
        let popped = stage.tile_of(slot);
        tile = tile.on_right(move |at| {
            Message::Call(Event::TileMenu(
                room.clone(),
                user.clone(),
                popped.clone(),
                at,
            ))
        });
    }
    tile.on_press(on_press).into()
}

/// A large stream's zoom controls, as Discord's client has them over a
/// focused stream: Zoom in, and while it's closer Zoom out and the zoom
/// level's slider between them, from fitted to 5 times. `window` is the
/// pop-out's whose stream they zoom, or none for the stage's.
pub(crate) fn zoom_controls(
    app: &App,
    zoom: StreamZoom,
    window: Option<iced::window::Id>,
) -> Element<'_, Message> {
    use crate::media_zoom::{STREAM_MOST, STREAM_STEP};
    let scale = zoom.scale();
    let step = |by: f32| Message::Call(Event::ZoomTo(window, scale + by));
    let zoom_in = tile::glass_button(app.look(), Icon::ZoomIn, "Zoom in", step(STREAM_STEP));
    if zoom.zoomed() {
        let theme = &app.theme;
        let (rail, filled, knob) = (theme.field, theme.accent, Color::WHITE);
        let slider = iced::widget::slider(1.0..=STREAM_MOST, scale, move |scale| {
            Message::Call(Event::ZoomTo(window, scale))
        })
        .step(0.01_f32)
        .width(100)
        .style(move |_, _| iced::widget::slider::Style {
            rail: iced::widget::slider::Rail {
                backgrounds: (filled.into(), rail.into()),
                width: 4.0,
                border: iced::Border::default().rounded(2),
            },
            handle: iced::widget::slider::Handle {
                shape: iced::widget::slider::HandleShape::Circle { radius: 6.0 },
                background: knob.into(),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        });
        row![
            tile::glass_button(app.look(), Icon::ZoomOut, "Zoom out", step(-STREAM_STEP)),
            slider,
            zoom_in,
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        zoom_in
    }
}

/// The pill on a stream not watched, which a click on its tile watches.
fn watch_pill(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    tile::pill("Watch stream", theme.danger, theme.on_danger)
}

/// Watch stream beside a 1-click Pop Out button to open the stream in its
/// own floating window right away.
fn watch_offer<'a>(app: &'a App, user: &str, pill: Element<'a, Message>) -> Element<'a, Message> {
    let popout = tile::glass_button(
        app.look(),
        Icon::Link,
        "Pop Out Stream",
        Message::Call(Event::PopOut(Focus::Stream(user.to_owned()))),
    );
    row![pill, popout]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
}

/// The key a watched stream's frames go by, by its streamer's id.
pub fn stream_key(user: &str) -> String {
    format!("stream:{user}")
}

/// What a watched stream's tile says until its first picture.
pub fn watch_status(watching: &voice::Watching) -> String {
    if watching.frames.is_none() {
        format!("Connecting to {}'s stream...", watching.name)
    } else {
        format!("Waiting for {}'s picture...", watching.name)
    }
}

/// Who watches a stream, in the call's order, but its streamer: their
/// faces over its tile.
pub fn stream_viewers<'a>(
    app: &'a App,
    ids: &[String],
    streamer: Option<&str>,
) -> Option<Element<'a, Message>> {
    let voice = &app.client.state().voice;
    let people: Vec<(&str, Option<&str>)> = voice
        .participants
        .iter()
        .filter(|person| Some(person.id.as_str()) != streamer && ids.contains(&person.id))
        .map(|person| (person.user.as_str(), person.avatar.as_deref()))
        .collect();
    let names: Vec<&str> = people.iter().map(|(name, _)| *name).collect();
    let names = format!("Watching: {}", names.join(", "));
    viewers(app.ctx(), &people, names)
}

/// The call's controls under the stage: mute, deafen, the soundboard, the
/// camera, share the screen, and leave.
fn call_controls(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    let voice = &app.client.state().voice;
    let ready = voice_ready(voice);
    let speaking_blocked = voice.speaking_blocked();
    let mic_off = voice.muted || speaking_blocked;
    let mic_label = if speaking_blocked {
        "Speaking is restricted in this channel"
    } else if voice.muted {
        "Unmute"
    } else {
        "Mute"
    };
    let mic_action = (ready && !speaking_blocked).then_some(Message::Call(Event::Mute));
    let when = |message: Message| ready.then_some(message);
    let total_live_streams = voice
        .participants
        .iter()
        .filter(|person| person.streaming && !person.local)
        .count();
    let unwatched_streams = voice
        .participants
        .iter()
        .filter(|person| {
            person.streaming
                && !person.local
                && !voice
                    .watching
                    .iter()
                    .any(|watching| watching.user == person.id)
        })
        .count();
    let show_watch_all =
        unwatched_streams > 0 && (total_live_streams >= 2 || !voice.watching.is_empty());
    // A gel theme's call buttons are glossy gel buttons (as asked):
    // plain at rest, lit while on, the danger gel while muted and to leave.
    if crate::theme_art::has_gel(app.ctx()) {
        use crate::theme_art::{GelTone, gel_call_button};
        let ctx = app.ctx();
        let round = (ROUND, ROUND);
        let gel = |icon, label: &'static str, tone, message| {
            gel_call_button(ctx, icon, ROUND_GLYPH, label, tone, round, message)
        };
        let mut row_of = row![].spacing(12).align_y(Alignment::Center);
        row_of = row_of.extend(gel(
            if mic_off { Icon::MicOff } else { Icon::Mic },
            mic_label,
            if mic_off {
                GelTone::Danger
            } else {
                GelTone::Plain
            },
            mic_action,
        ));
        if let Some(button) = gel(
            if voice.deafened {
                Icon::HeadphoneOff
            } else {
                Icon::Headphones
            },
            if voice.deafened { "Undeafen" } else { "Deafen" },
            if voice.deafened {
                GelTone::Danger
            } else {
                GelTone::Plain
            },
            when(Message::Call(Event::Deafen)),
        ) {
            row_of = row_of.push(ctx.popup_on_right_click(button, Popup::Output));
        }
        if voice.soundboard.is_some()
            && let Some(button) = gel(
                Icon::Soundboard,
                "Open Soundboard",
                GelTone::Plain,
                when(Message::Call(Event::Open(Popup::Soundboard))),
            )
        {
            row_of = row_of.push(ctx.popup_on_right_click(button, Popup::SoundboardVolume));
        }
        if voice.can_film {
            let on = voice.camera_phase != voice::CameraPhase::Off;
            let starting = voice.camera_phase == voice::CameraPhase::Starting;
            row_of = row_of.extend(gel(
                if on { Icon::Video } else { Icon::VideoOff },
                if starting {
                    "Starting camera..."
                } else if on {
                    "Turn off camera"
                } else {
                    "Turn on camera"
                },
                if on { GelTone::Lit } else { GelTone::Plain },
                when(Message::Call(Event::Camera)),
            ));
        }
        let sharing = voice.sharing.is_some();
        if (can_share(ctx) || sharing)
            && let Some(button) = gel(
                if sharing {
                    Icon::ScreenShareOff
                } else {
                    Icon::ScreenShare
                },
                if sharing {
                    "Stop sharing"
                } else {
                    "Share your screen"
                },
                if sharing {
                    GelTone::Lit
                } else {
                    GelTone::Plain
                },
                when(Message::Call(if sharing {
                    Event::StopSharing
                } else {
                    Event::Open(Popup::Share)
                })),
            )
        {
            row_of = row_of.push(ctx.spot(button));
        }
        if show_watch_all
            && let Some(button) = gel(
                Icon::EyePlus,
                "Watch all streams",
                GelTone::Plain,
                when(Message::Call(Event::WatchAll)),
            )
        {
            row_of = row_of.push(button);
        }
        if sharing
            && let Some(button) = gel(
                if app.call.show_own_stream {
                    Icon::Eye
                } else {
                    Icon::EyeOff
                },
                if app.call.show_own_stream {
                    "Hide my stream preview"
                } else {
                    "Show my stream preview"
                },
                if app.call.show_own_stream {
                    GelTone::Lit
                } else {
                    GelTone::Plain
                },
                when(Message::Call(Event::ToggleOwnStream)),
            )
        {
            row_of = row_of.push(button);
        }
        if let Some(button) = gel(
            if app.layout.overlay.enabled {
                Icon::PinOff
            } else {
                Icon::Pin
            },
            if app.layout.overlay.enabled {
                "Disable in-game overlay"
            } else {
                "Enable in-game overlay (Shift+` to unlock)"
            },
            if app.layout.overlay.enabled {
                GelTone::Lit
            } else {
                GelTone::Plain
            },
            when(Message::Call(Event::ToggleOverlay)),
        ) {
            row_of = row_of.push(button);
        }
        let leaving = voice.phase == voice::Phase::Leaving;
        row_of = row_of.extend(gel_call_button(
            ctx,
            Icon::PhoneOff,
            ROUND_GLYPH,
            "Leave voice",
            GelTone::Danger,
            (76.0, ROUND),
            (!leaving).then_some(Message::Call(Event::Leave)),
        ));
        return container(row_of)
            .padding(Padding {
                top: 8.0,
                bottom: 16.0,
                left: 16.0,
                right: 16.0,
            })
            .center_x(Length::Fill)
            .height(CONTROLS_HEIGHT)
            .into();
    }
    let alert = faded(theme.danger, 0.18);
    let face = |icon| app.look().glyph(icon, ROUND_GLYPH, theme.text);
    let mut controls = row![
        controls::round_button(
            app.look().device_glyph(
                if mic_off { Icon::MicOff } else { Icon::Mic },
                ROUND_GLYPH,
                theme.text,
                false
            ),
            mic_label,
            if mic_off { alert } else { theme.raised },
            theme,
            mic_action,
        ),
        app.ctx().popup_on_right_click(
            controls::round_button(
                app.look().device_glyph(
                    if voice.deafened {
                        Icon::HeadphoneOff
                    } else {
                        Icon::Headphones
                    },
                    ROUND_GLYPH,
                    theme.text,
                    false,
                ),
                if voice.deafened { "Undeafen" } else { "Deafen" },
                if voice.deafened { alert } else { theme.raised },
                theme,
                when(Message::Call(Event::Deafen)),
            ),
            Popup::Output,
        ),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if voice.soundboard.is_some() {
        controls = controls.push(app.ctx().popup_on_right_click(
            controls::round_button(
                face(Icon::Soundboard),
                "Open Soundboard",
                theme.raised,
                theme,
                when(Message::Call(Event::Open(Popup::Soundboard))),
            ),
            Popup::SoundboardVolume,
        ));
    }
    if voice.can_film {
        let on = voice.camera_phase != voice::CameraPhase::Off;
        let starting = voice.camera_phase == voice::CameraPhase::Starting;
        controls = controls.push(controls::round_button(
            face(if on { Icon::Video } else { Icon::VideoOff }),
            if starting {
                "Starting camera..."
            } else if on {
                "Turn off camera"
            } else {
                "Turn on camera"
            },
            if on {
                faded(theme.live, 0.22)
            } else {
                theme.raised
            },
            theme,
            when(Message::Call(Event::Camera)),
        ));
    }
    let sharing = voice.sharing.is_some();
    if can_share(app.ctx()) || sharing {
        let share = controls::round_button(
            face(if sharing {
                Icon::ScreenShareOff
            } else {
                Icon::ScreenShare
            }),
            if sharing {
                "Stop sharing"
            } else {
                "Share your screen"
            },
            if sharing {
                faded(theme.live, 0.22)
            } else {
                theme.raised
            },
            theme,
            when(Message::Call(if sharing {
                Event::StopSharing
            } else {
                Event::Open(Popup::Share)
            })),
        );
        controls = controls.push(app.ctx().spot(share));
    }
    if show_watch_all {
        controls = controls.push(controls::round_button(
            face(Icon::EyePlus),
            "Watch all streams",
            theme.raised,
            theme,
            when(Message::Call(Event::WatchAll)),
        ));
    }
    if sharing {
        controls = controls.push(controls::round_button(
            face(if app.call.show_own_stream {
                Icon::Eye
            } else {
                Icon::EyeOff
            }),
            if app.call.show_own_stream {
                "Hide my stream preview"
            } else {
                "Show my stream preview"
            },
            if app.call.show_own_stream {
                faded(theme.live, 0.22)
            } else {
                theme.raised
            },
            theme,
            when(Message::Call(Event::ToggleOwnStream)),
        ));
    }
    controls = controls.push(controls::round_button(
        face(if app.layout.overlay.enabled {
            Icon::PinOff
        } else {
            Icon::Pin
        }),
        if app.layout.overlay.enabled {
            "Disable in-game overlay"
        } else {
            "Enable in-game overlay (Shift+` to unlock)"
        },
        if app.layout.overlay.enabled {
            faded(theme.live, 0.22)
        } else {
            theme.raised
        },
        theme,
        when(Message::Call(Event::ToggleOverlay)),
    ));
    let leaving = voice.phase == voice::Phase::Leaving;
    let (danger, danger_hover) = (theme.danger, theme.danger_hover);
    let opacity = if leaving { 0.5 } else { 1.0 };
    let leave = button(
        app.look()
            .glyph(Icon::PhoneOff, ROUND_GLYPH, theme.on_danger)
            .boxed(Length::Fill),
    )
    .width(76)
    .height(ROUND)
    .padding(0)
    .on_press_maybe((!leaving).then_some(Message::Call(Event::Leave)))
    // In the theme's corners, as Slint's `Look.radius(26px)`: a pill
    // stock, a square box in Zine's.
    .style(controls::lit_style(
        Some(faded(danger, opacity)),
        faded(danger_hover, opacity),
        theme.radius(ROUND / 2.0),
    ));
    let leave = iced::widget::tooltip(
        leave,
        controls::tip(theme, "Leave voice"),
        iced::widget::tooltip::Position::Top,
    )
    .gap(6);
    container(controls.push(leave))
        .padding(Padding {
            top: 8.0,
            bottom: 16.0,
            left: 16.0,
            right: 16.0,
        })
        .center_x(Length::Fill)
        .height(CONTROLS_HEIGHT)
        .into()
}

/// The frames of the screen this account shares, by their key.
pub const OWN_SCREEN: &str = "share:own";

/// Who watches a stream, over its top right: an eye and how many, the first
/// three's avatars overlapping and how many more; their names in a tooltip.
pub fn viewers<'a>(
    ctx: crate::ctx::Ctx<'a>,
    people: &[(&'a str, Option<&'a str>)],
    names: String,
) -> Option<Element<'a, Message>> {
    if people.is_empty() {
        return None;
    }
    let mut faces = stack![];
    let shown = people.len().min(3);
    for (index, (name, avatar)) in people.iter().take(shown).enumerate() {
        let ring = container(ctx.avatar(*avatar, name, 22.0, 11.0, 1.0))
            .padding(2)
            .style(|_| rounded(Color::BLACK, 13));
        faces = faces.push(pin(ring).x(index as f32 * 15.0));
    }
    let faces = faces.width(26.0 + (shown as f32 - 1.0) * 15.0).height(26);
    let mut face = row![
        ctx.look.glyph(Icon::Eye, 16, Color::WHITE),
        text(people.len().to_string())
            .size(13)
            .font(crate::fonts::BOLD)
            .color(Color::WHITE),
        Space::new().width(2),
        faces,
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    if people.len() > 3 {
        face = face.push(
            text(format!("+{}", people.len() - 3))
                .size(13)
                .font(crate::fonts::BOLD)
                .color(Color::WHITE),
        );
    }
    let stack = container(face)
        .padding(iced::Padding {
            left: 8.0,
            right: 4.0,
            ..iced::Padding::ZERO
        })
        .height(30)
        .align_y(Alignment::Center)
        .style(|_| rounded(GLASS, 15));
    Some(
        iced::widget::tooltip(
            stack,
            controls::tip(ctx.look.theme, names),
            iced::widget::tooltip::Position::Bottom,
        )
        .gap(6)
        .into(),
    )
}

impl<'a> crate::ctx::Ctx<'a> {
    /// A control that opens a popup above itself: where it is is kept as
    /// it's pressed.
    pub fn spot(self, child: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
        Spot::new(child, &self.call.spot).into()
    }

    pub fn popup_on_right_click(
        self,
        child: Element<'a, Message>,
        popup: Popup,
    ) -> Element<'a, Message> {
        self.spot(mouse_area(child).on_right_press(Message::Call(Event::Open(popup))))
    }
}

/// Sharing a screen can start: Discord's call, connected.
pub fn can_share(ctx: crate::ctx::Ctx<'_>) -> bool {
    let state = ctx.state;
    let voice = &state.voice;
    !state.preview
        && voice.phase == voice::Phase::Connected
        && voice.room.as_deref().is_some_and(|room| {
            yapfast_core::network::Network::of(room) == yapfast_core::network::Network::Discord
        })
}

/// Pill in the top-left of a focused or fullscreen tile that returns to the
/// all-streams grid without closing any watched stream.
pub(crate) fn back_to_grid_pill(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    let lit = crate::theme::mix(GLASS, theme.overlay, 0.9);
    let inner = row![
        app.look().glyph(Icon::ChevronLeft, 16, Color::WHITE),
        text("All Streams")
            .size(13)
            .font(crate::fonts::BOLD)
            .color(Color::WHITE),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let btn = button(inner)
        .padding([0, 12])
        .height(32)
        .on_press(Message::Call(Event::Focus(None)))
        .style(controls::lit_style(Some(GLASS), lit, 16.0));
    iced::widget::tooltip(
        btn,
        controls::tip(theme, "Return to all streams (Esc)"),
        iced::widget::tooltip::Position::Bottom,
    )
    .gap(6)
    .into()
}

/// Top-left name + LIVE pill used in the overlay header when focused,
/// fullscreen, or popped out.
pub(crate) fn stream_title_pill(app: &App, name: String, live: bool) -> Element<'_, Message> {
    let theme = &app.theme;
    let mut inner = row![
        text(name)
            .size(13)
            .font(crate::fonts::BOLD)
            .color(Color::WHITE)
            .wrapping(text::Wrapping::None),
    ]
    .spacing(6)
    .align_y(Alignment::Center);
    if live {
        inner = inner.push(controls::live_pill(theme, None));
    }
    container(inner)
        .padding([0, 10])
        .height(32)
        .align_y(Alignment::Center)
        .style(|_| rounded(GLASS, 16))
        .into()
}

/// Dark glass action button with danger tint on hover (used for Stop Watching).
pub(crate) fn glass_danger_button<'a>(
    app: &'a App,
    icon: Icon,
    label: &'static str,
    message: Message,
) -> Element<'a, Message> {
    let theme = &app.theme;
    let danger = theme.danger;
    let btn = button(app.look().glyph(icon, 18, Color::WHITE).boxed(32))
        .padding(0)
        .width(32)
        .height(32)
        .on_press(message)
        .style(controls::lit_style(Some(GLASS), danger, 16.0));
    iced::widget::tooltip(
        btn,
        controls::tip(theme, label),
        iced::widget::tooltip::Position::Top,
    )
    .gap(6)
    .into()
}

/// Live stream audio mute button and 0-200% volume slider in a Discord-style
/// dark glass capsule.
pub(crate) fn stream_volume_control<'a>(
    app: &'a App,
    person_key: String,
    slider_width: f32,
) -> Element<'a, Message> {
    use yapfast_core::volume::{self, Kind, MAX_PERCENT};
    let pct = volume::to_slider(volume::get(Kind::Stream, &person_key))
        .round()
        .clamp(0.0, f32::from(MAX_PERCENT)) as u32;
    let (icon, label) = if pct == 0 {
        (Icon::VolumeOff, "Unmute stream")
    } else {
        (Icon::Volume, "Mute stream")
    };
    let mute_btn = tile::glass_button(
        app.look(),
        icon,
        label,
        Message::Call(Event::ToggleStreamMute(person_key.clone())),
    );
    let theme = &app.theme;
    let rail = Color::from_rgba(1.0, 1.0, 1.0, 0.28);
    let filled = theme.accent;
    let k_slide = person_key.clone();
    let k_done = person_key;
    let slider = iced::widget::slider(0..=u32::from(MAX_PERCENT), pct, move |value| {
        Message::Call(Event::StreamVolume(k_slide.clone(), value, false))
    })
    .on_release(Message::Call(Event::StreamVolume(k_done, pct, true)))
    .step(1_u32)
    .width(slider_width)
    .style(move |_, _| iced::widget::slider::Style {
        rail: iced::widget::slider::Rail {
            backgrounds: (filled.into(), rail.into()),
            width: 4.0,
            border: Border::default().rounded(2),
        },
        handle: iced::widget::slider::Handle {
            shape: iced::widget::slider::HandleShape::Circle { radius: 6.0 },
            background: Color::WHITE.into(),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    });
    let mut content = row![mute_btn, slider].spacing(8).align_y(Alignment::Center);
    if slider_width >= 76.0 {
        content = content.push(
            container(
                text(format!("{pct}%"))
                    .size(12)
                    .font(crate::fonts::BOLD)
                    .color(Color::WHITE),
            )
            .width(34)
            .align_x(Alignment::End),
        );
    }
    container(content)
        .padding(Padding {
            left: 2.0,
            right: 10.0,
            top: 2.0,
            bottom: 2.0,
        })
        .height(34)
        .align_y(Alignment::Center)
        .style(|_| rounded(GLASS, 17))
        .into()
}

/// Floating Discord-style call controls dock inside the fullscreen overlay.
fn fullscreen_controls(app: &App) -> Element<'_, Message> {
    let theme = &app.theme;
    let voice = &app.client.state().voice;
    let ready = voice_ready(voice);
    let speaking_blocked = voice.speaking_blocked();
    let mic_off = voice.muted || speaking_blocked;
    let rest = Color::from_rgba(1.0, 1.0, 1.0, 0.10);
    let lit = Color::from_rgba(1.0, 1.0, 1.0, 0.22);
    let danger_bg = faded(theme.danger, 0.34);
    let danger_lit = faded(theme.danger, 0.52);
    let live_bg = faded(theme.live, 0.30);
    let pill_btn =
        |icon: Icon, label: &'static str, bg: Color, hover_bg: Color, action: Option<Message>| {
            let btn = button(app.look().glyph(icon, 18, Color::WHITE).boxed(36))
                .padding(0)
                .width(36)
                .height(36)
                .on_press_maybe(action)
                .style(controls::lit_style(Some(bg), hover_bg, 18.0));
            iced::widget::tooltip(
                btn,
                controls::tip(theme, label),
                iced::widget::tooltip::Position::Top,
            )
            .gap(8)
        };

    let mut bar_row = row![
        pill_btn(
            if mic_off { Icon::MicOff } else { Icon::Mic },
            if mic_off { "Unmute" } else { "Mute" },
            if mic_off { danger_bg } else { rest },
            if mic_off { danger_lit } else { lit },
            (ready && !speaking_blocked).then_some(Message::Call(Event::Mute)),
        ),
        pill_btn(
            if voice.deafened {
                Icon::HeadphoneOff
            } else {
                Icon::Headphones
            },
            if voice.deafened { "Undeafen" } else { "Deafen" },
            if voice.deafened { danger_bg } else { rest },
            if voice.deafened { danger_lit } else { lit },
            ready.then_some(Message::Call(Event::Deafen)),
        ),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if voice.can_film {
        let on = voice.camera_phase != voice::CameraPhase::Off;
        bar_row = bar_row.push(pill_btn(
            if on { Icon::Video } else { Icon::VideoOff },
            if on {
                "Turn off camera"
            } else {
                "Turn on camera"
            },
            if on { live_bg } else { rest },
            lit,
            ready.then_some(Message::Call(Event::Camera)),
        ));
    }

    let sharing = voice.sharing.is_some();
    if can_share(app.ctx()) || sharing {
        bar_row = bar_row.push(pill_btn(
            if sharing {
                Icon::ScreenShareOff
            } else {
                Icon::ScreenShare
            },
            if sharing {
                "Stop sharing"
            } else {
                "Share your screen"
            },
            if sharing { live_bg } else { rest },
            lit,
            ready.then_some(Message::Call(if sharing {
                Event::StopSharing
            } else {
                Event::Open(Popup::Share)
            })),
        ));
    }

    let has_unwatched = voice.participants.iter().any(|person| {
        person.streaming
            && !person.local
            && !voice
                .watching
                .iter()
                .any(|watching| watching.user == person.id)
    });
    if has_unwatched {
        bar_row = bar_row.push(pill_btn(
            Icon::EyePlus,
            "Watch all streams",
            rest,
            lit,
            ready.then_some(Message::Call(Event::WatchAll)),
        ));
    }

    let overlay_on = app.layout.overlay.enabled;
    bar_row = bar_row.push(pill_btn(
        if overlay_on { Icon::PinOff } else { Icon::Pin },
        if overlay_on {
            "Disable in-game overlay"
        } else {
            "Enable in-game overlay (Shift+` to unlock)"
        },
        if overlay_on { live_bg } else { rest },
        lit,
        ready.then_some(Message::Call(Event::ToggleOverlay)),
    ));

    let leave_btn = button(
        app.look()
            .glyph(Icon::PhoneOff, 18, theme.on_danger)
            .boxed(36),
    )
    .padding(0)
    .width(52)
    .height(36)
    .on_press_maybe((voice.phase != voice::Phase::Leaving).then_some(Message::Call(Event::Leave)))
    .style(controls::lit_style(
        Some(theme.danger),
        theme.danger_hover,
        18.0,
    ));
    bar_row = bar_row.push(
        iced::widget::tooltip(
            leave_btn,
            controls::tip(theme, "Leave voice"),
            iced::widget::tooltip::Position::Top,
        )
        .gap(8),
    );

    container(bar_row)
        .padding([6, 10])
        .style(|_| container::Style {
            background: Some(Color::from_rgba(0.067, 0.071, 0.078, 0.90).into()),
            border: Border {
                color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                width: 1.0,
                radius: 24.0.into(),
            },
            ..Default::default()
        })
        .into()
}

/// The font of someone's name on their call tile: their display name
/// style's, as the call's voice channel lists them by their user id, else
/// the usual bold.
pub(crate) fn call_name_font(app: &App, person: &str) -> iced::Font {
    let state = app.client.state();
    let own = state
        .voice
        .room
        .as_deref()
        .and_then(|room| state.rooms.iter().find(|listed| listed.id == room))
        .and_then(|room| room.people.iter().find(|listed| listed.id == person))
        .and_then(|listed| {
            let style = state.cosmetics.style(listed.style.as_deref())?;
            crate::looks::name_look(Some(style), &listed.name, true, true)
        })
        .and_then(|look| look.font());
    crate::fonts::style_font(own, 700)
}
