//! A profile's effect and frame: the effect lies over the card, its still
//! at rest and its layers while the pointer is on the card and pictures
//! play ([`pictures::plays`]), each layer from its start for its duration
//! and again after its delay when it loops, until the last that doesn't
//! loop ends; the frame's still layers lie round the card and past its
//! sides ([`Framed`]). Neither costs anything where the profile has none,
//! and the effect asks for no frame while it doesn't play: a tick falls due
//! only when a layer shows or goes, and the layers' own frames are their
//! pictures' ([`crate::animated::Animated`]).

use std::time::{Duration, Instant};

use iced::{
    Element, Length, Rectangle, Size, Task,
    widget::{Space, container, stack},
};
use yapfast_core::{
    application::AppState,
    chat::{EffectLayer, ProfileEffect},
};

use super::{Event, Mode, Profiles, Shown};
use crate::{
    app::Message,
    widgets::{FrameAnchor, FrameKind, FrameLayer, Framed, Pic},
};

/// How far a frame reaches past the card's sides: the card's and the full
/// profile's.
const FRAME_SIDE: f32 = 12.0;
const FRAME_SIDE_LARGE: f32 = 16.0;
/// How much lower the full profile's top staple sits.
const FRAME_TOP_SHIFT: f32 = 8.0;
/// A window shorter than this leaves no room above the full profile for
/// its frame, which then doesn't show, as Discord's.
const FRAME_ROOM: f32 = 785.0;

const SLOT_CARD: usize = 0;
const SLOT_PANEL: usize = 1;
const SLOT_ACCOUNT: usize = 2;

/// When the effect began to play on a card, by which card; ticks carry the
/// generation they were asked in, so an old one does nothing.
#[derive(Default)]
pub struct EffectClock {
    since: [Option<Instant>; 3],
    /// When the pointer came onto each, which the wait for the layers
    /// counts from.
    pointed: [Option<Instant>; 3],
    /// When the pointer last came onto or left each, which its fade
    /// counts from.
    turned: [Option<Instant>; 3],
    generation: u64,
}

/// Whether a layer shows `time` milliseconds after the effect began.
fn layer_shown(layer: &EffectLayer, time: u64) -> bool {
    let Some(since) = time.checked_sub(u64::from(layer.start)) else {
        return false;
    };
    let duration = u64::from(layer.duration);
    let cycle = duration + u64::from(layer.loop_delay);
    (layer.looped || since <= duration)
        && (!layer.looped || layer.loop_delay == 0 || since % cycle.max(1) <= duration)
}

/// When the last layer that doesn't loop ends, and whether any loops.
fn end(effect: &ProfileEffect) -> (u64, bool) {
    let last = effect
        .layers
        .iter()
        .map(|layer| u64::from(layer.start) + u64::from(layer.duration))
        .max()
        .unwrap_or(0);
    (last, effect.layers.iter().any(|layer| layer.looped))
}

/// Whether the effect has played out `time` milliseconds in.
fn finished(effect: &ProfileEffect, time: u64) -> bool {
    let (last, loops) = end(effect);
    !loops && time > last
}

/// The next time after `time` that a layer shows or goes, or the effect
/// ends; none when nothing more changes.
fn next_change(effect: &ProfileEffect, time: u64) -> Option<u64> {
    let mut times = Vec::new();
    for layer in &effect.layers {
        let start = u64::from(layer.start);
        let duration = u64::from(layer.duration);
        times.push(start);
        if !layer.looped {
            times.push(start + duration + 1);
        } else if layer.loop_delay > 0 && time >= start {
            let cycle = duration + u64::from(layer.loop_delay);
            let into = start + (time - start) / cycle * cycle;
            times.extend([into + duration + 1, into + cycle]);
        }
    }
    let (last, loops) = end(effect);
    if !loops {
        times.push(last + 1);
    }
    times.into_iter().filter(|&at| at > time).min()
}

/// The effect a profile wears, when the profile switches show effects and
/// the core has fetched it.
pub(super) fn worn_effect<'a>(state: &'a AppState, shown: &Shown) -> Option<&'a ProfileEffect> {
    let sku = state
        .cosmetics
        .effect(shown.look.profile().effect.as_deref())?;
    state
        .profile_effects
        .iter()
        .find(|effect| effect.sku == sku)
        .map(|effect| &**effect)
}

/// The longest an effect's clock waits for its layers to come.
const LAYER_WAIT: Duration = Duration::from_secs(3);

/// How long an effect takes to fade as the pointer comes or goes, and how
/// faint it is under the pointer: Discord's `.profileEffects` has
/// `transition: opacity .6s ease-in-out` and `.hovered` `opacity: .35`.
const FADE: Duration = Duration::from_millis(600);
const HOVERED: f32 = 0.35;

/// The effect's opacity: easing to [`HOVERED`] since the pointer came
/// onto the card, and back to whole since it left.
pub(super) fn effect_opacity(pointed: bool, turned: Option<Instant>, now: Instant) -> f32 {
    let Some(turned) = turned else {
        return 1.0;
    };
    let t = (now.duration_since(turned).as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0);
    // CSS's ease-in-out, closely enough.
    let eased = if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
    };
    let (from, to) = if pointed {
        (1.0, HOVERED)
    } else {
        (HOVERED, 1.0)
    };
    from + (to - from) * eased
}

/// The effect's pictures to ask for: its still, and its layers while the
/// card is pointed at.
pub(super) fn effect_pictures(state: &AppState, shown: &Shown, pointed: bool) -> Vec<String> {
    let Some(effect) = worn_effect(state, shown) else {
        return Vec::new();
    };
    let mut urls: Vec<String> = effect.still.iter().cloned().collect();
    if pointed {
        urls.extend(effect.layers.iter().map(|layer| layer.src.clone()));
    }
    urls
}

/// The frame's pictures to ask for.
pub(super) fn frame_pictures(state: &AppState, shown: &Shown) -> Vec<String> {
    let profile = shown.look.profile();
    state
        .cosmetics
        .frame(Some(&profile.frame))
        .into_iter()
        .flat_map(|frame| frame.iter())
        .map(|layer| layer.src.clone())
        .collect()
}

impl Profiles {
    /// The pointer came onto a card or left it: its effect starts from the
    /// beginning, or stops. `panel` is the card beside a DM.
    pub(super) fn point_effect(
        &mut self,
        panel: bool,
        pointed: bool,
        state: &AppState,
    ) -> Task<Message> {
        self.point_slot(usize::from(panel), pointed, state)
    }

    /// The pointer came onto the self account popover or left it.
    pub(crate) fn point_account_effect(
        &mut self,
        pointed: bool,
        state: &AppState,
    ) -> Task<Message> {
        self.account_pointed = pointed;
        self.point_slot(SLOT_ACCOUNT, pointed, state)
    }

    fn point_slot(&mut self, slot: usize, pointed: bool, state: &AppState) -> Task<Message> {
        let clock = &mut self.effect;
        if pointed == clock.since[slot].is_some() {
            return Task::none();
        }
        clock.since[slot] = pointed.then(Instant::now);
        clock.pointed[slot] = clock.since[slot];
        clock.turned[slot] = Some(Instant::now());
        clock.generation += 1;
        let generation = clock.generation;
        self.effect_tick(generation, state)
    }

    /// A card opened or grew to the full profile: nothing points at it
    /// yet, so its effect rests until the pointer comes onto it.
    pub(super) fn unpoint_card(&mut self) {
        self.pointed = false;
        self.effect.since[SLOT_CARD] = None;
        self.effect.pointed[SLOT_CARD] = None;
        self.effect.generation += 1;
    }

    /// The self account popover closed: reset its hover effect state.
    pub(crate) fn unpoint_account(&mut self) {
        self.account_pointed = false;
        if self.effect.since[SLOT_ACCOUNT].is_some() || self.effect.turned[SLOT_ACCOUNT].is_some() {
            self.effect.since[SLOT_ACCOUNT] = None;
            self.effect.pointed[SLOT_ACCOUNT] = None;
            self.effect.turned[SLOT_ACCOUNT] = None;
            self.effect.generation += 1;
        }
    }

    /// A layer of a playing effect shows or goes now: the view takes it,
    /// and the next such time is asked for.
    pub(super) fn effect_tick(&mut self, generation: u64, state: &AppState) -> Task<Message> {
        if generation != self.effect.generation {
            return Task::none();
        }
        let now = Instant::now();
        // As Discord's client, the clock waits until every layer has come,
        // or three seconds, so a layer that arrives late doesn't lose its
        // start; until then it starts again from now.
        let mut held = false;
        let account = self.account.as_ref().map(|(_, shown)| shown);
        let cards = [self.shown.as_ref(), self.panel.as_ref(), account];
        for (slot, shown) in cards.into_iter().enumerate() {
            let (Some(shown), Some(start), Some(pointed)) = (
                shown,
                self.effect.since[slot].as_mut(),
                self.effect.pointed[slot],
            ) else {
                continue;
            };
            let Some(effect) = worn_effect(state, shown) else {
                continue;
            };
            let waiting = effect
                .layers
                .iter()
                .any(|layer| !state.pictures.contains_key(&layer.src));
            if waiting && now.duration_since(pointed) < LAYER_WAIT {
                *start = now;
                held = true;
            }
        }
        if held {
            return crate::after(
                Duration::from_millis(100),
                Message::Profile(Event::EffectTick(generation)),
            );
        }
        // A fade under way is drawn frame by frame, for its 0.6 s only, on
        // a card that wears an effect.
        let fading = cards
            .into_iter()
            .zip(self.effect.turned)
            .any(|(shown, turned)| {
                shown.and_then(|shown| worn_effect(state, shown)).is_some()
                    && turned.is_some_and(|turned| now.duration_since(turned) < FADE)
            });
        if fading {
            return crate::after(
                Duration::from_millis(16),
                Message::Profile(Event::EffectTick(generation)),
            );
        }
        let next = cards
            .into_iter()
            .zip(self.effect.since)
            .filter_map(|(shown, since)| {
                let effect = worn_effect(state, shown?)?;
                let time = now.duration_since(since?).as_millis() as u64;
                next_change(effect, time).map(|at| at - time)
            })
            .min();
        match next {
            Some(wait) => crate::after(
                Duration::from_millis(wait),
                Message::Profile(Event::EffectTick(generation)),
            ),
            None => Task::none(),
        }
    }
}

/// Applies the equipped Profile Effect and Profile Frame to a card widget,
/// returning whether an outer effect `stack!` was added (so callers using
/// path-based layout lookup such as `Place::beside` can adjust depth by 0).
pub(crate) fn account_dressed<'a>(
    ctx: crate::ctx::Ctx<'a>,
    shown: &'a Shown,
    width: f32,
    radius: f32,
    card: Element<'a, Message>,
) -> (Element<'a, Message>, bool) {
    let since = ctx.profiles.effect.since[SLOT_ACCOUNT];
    let turned = ctx.profiles.effect.turned[SLOT_ACCOUNT];
    let opacity = effect_opacity(since.is_some(), turned, Instant::now());
    let (card, has_effect) = match effect_view(ctx, shown, width, radius, since, opacity) {
        Some(effect) => (stack![card, effect].into(), true),
        None => (card, false),
    };
    (
        frame_wrap(ctx, shown, Mode::Card, width, FRAME_SIDE, card).0,
        has_effect,
    )
}

pub(crate) fn frame_wrap<'a>(
    ctx: crate::ctx::Ctx<'a>,
    shown: &Shown,
    mode: Mode,
    width: f32,
    side: f32,
    card: Element<'a, Message>,
) -> (Element<'a, Message>, bool) {
    let framed = match mode {
        Mode::Card => true,
        Mode::Side => ctx.look.window.height > FRAME_ROOM,
        Mode::Docked => false,
    };
    let layers = if framed {
        ctx.state
            .cosmetics
            .frame(Some(&shown.look.profile().frame))
            .map(|frame| build_frame_layers(ctx, frame, width, side, mode.large()))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    if !layers.is_empty() {
        let shift = if mode.large() { FRAME_TOP_SHIFT } else { 0.0 };
        (Framed::new(card, layers, side, shift).into(), true)
    } else {
        (card, false)
    }
}

/// The card `card`, `width` wide, with its effect over it and its frame
/// round it, as `mode` shows them.
pub(super) fn dressed<'a>(
    ctx: crate::ctx::Ctx<'a>,
    shown: &'a Shown,
    mode: Mode,
    width: f32,
    card: Element<'a, Message>,
) -> Element<'a, Message> {
    let slot = if mode == Mode::Docked {
        SLOT_PANEL
    } else {
        SLOT_CARD
    };
    let since = ctx.profiles.effect.since[slot];
    let card = if mode != Mode::Docked && !super::inks(ctx, &shown.look, mode).themed {
        crate::theme_art::surface_over(
            card,
            ctx,
            yapfast_core::themes::package::art::ArtSurface::CardOver,
        )
    } else {
        card
    };
    let card = if mode == Mode::Docked {
        crate::theme_effects::interactive(card, ctx)
    } else {
        crate::theme_effects::foil(
            card,
            ctx,
            yapfast_core::themes::package::art::FoilSurface::Card,
        )
    };
    let turned = ctx.profiles.effect.turned[slot];
    let opacity = effect_opacity(since.is_some(), turned, Instant::now());
    let card = match effect_view(ctx, shown, width, 8.0, since, opacity) {
        Some(effect) => stack![card, effect].into(),
        None => card,
    };
    let side = if mode.large() {
        FRAME_SIDE_LARGE
    } else {
        FRAME_SIDE
    };
    frame_wrap(ctx, shown, mode, width, side, card).0
}

/// The effect over a card `width` wide: its still at rest, its layers
/// showing `since` it began to play while pictures play and until it
/// has played out.
pub(crate) fn effect_view<'a>(
    ctx: crate::ctx::Ctx<'a>,
    shown: &Shown,
    width: f32,
    radius: f32,
    since: Option<Instant>,
    opacity: f32,
) -> Option<Element<'a, Message>> {
    if ctx
        .themes
        .content(
            &ctx.look.theme.id,
            ctx.layout.theme_content.contains(&ctx.look.theme.id),
        )
        .is_some_and(|c| c.profiles.effects == yapfast_core::themes::content::Shown::Hide)
    {
        return None;
    }
    let effect = worn_effect(ctx.state, shown).filter(|effect| !effect.layers.is_empty())?;
    let pictures = &ctx.state.pictures;
    let time = since.map(|since| since.elapsed().as_millis() as u64);
    let playing = ctx.plays && time.is_some_and(|time| !finished(effect, time));
    let tall = |url: &str| {
        let picture = pictures.get(url)?;
        (picture.width > 0).then(|| (width * picture.height as f32 / picture.width as f32).round())
    };
    let mut layers = stack![Space::new().width(Length::Fill).height(Length::Fill)];
    if playing {
        let time = time.unwrap_or_default();
        for layer in effect
            .layers
            .iter()
            .filter(|layer| layer_shown(layer, time))
        {
            let Some(height) = tall(&layer.src) else {
                continue;
            };
            let at = Rectangle::new(
                iced::Point::new(layer.x as f32, layer.y as f32),
                Size::new(width, height),
            );
            let size = Size::new(width, (at.y + height).max(1.0));
            let corners = if at.y <= 0.0 {
                [radius, radius, 0.0, 0.0]
            } else {
                [0.0; 4]
            };
            if let Some(moving) = ctx.moving(&layer.src, size, at, false) {
                layers = layers.push(moving.radius_each(corners).opacity(opacity));
            } else if let Some(still) = ctx.picture(&layer.src, width as u32, height as u32, false)
            {
                layers = layers.push(
                    Pic::new(still, size)
                        .at(at)
                        .radius_each(corners)
                        .opacity(opacity),
                );
            }
        }
    } else {
        let url = effect.still.as_deref()?;
        let height = tall(url)?;
        let still = ctx.picture(url, width as u32, height as u32, false)?;
        layers = layers.push(
            Pic::new(still, Size::new(width, height))
                .radius_each([radius, radius, 0.0, 0.0])
                .opacity(opacity),
        );
    }
    Some(
        container(layers)
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true)
            .into(),
    )
}

/// The editor's tile of the effect worn: its still over a little
/// card, as Discord's tile shows it (a light panel, the name's and
/// bio's bars at the lower left), `size` big.
pub(super) fn effect_tile<'a>(
    ctx: crate::ctx::Ctx<'a>,
    shown: &Shown,
    size: Size,
) -> Option<Element<'a, Message>> {
    let effect = worn_effect(ctx.state, shown)?;
    if effect.still.is_none() && effect.layers.is_empty() {
        return None;
    }
    let bar = |x: f32, y: f32, width: f32, height: f32, radius: f32, colour: u32| {
        crate::controls::placed(
            container(Space::new())
                .width(size.width * width)
                .height(size.height * height)
                .style(move |_| crate::style::rounded(crate::style::hex(colour), radius)),
            size.width * x,
            size.height * y,
        )
    };
    let mut tile = stack![
        Space::new().width(size.width).height(size.height),
        bar(0.2, 0.12, 0.6, 0.38, 2.0, 0x8f8f93),
        bar(0.19, 0.81, 0.28, 0.06, 1.0, 0x4d4e63),
        bar(0.19, 0.9, 0.26, 0.07, 1.0, 0x414255),
    ];
    let still = effect.still.as_deref().and_then(|url| {
        let picture = ctx.state.pictures.get(url)?;
        let height = (size.width * picture.height as f32 / picture.width.max(1) as f32).round();
        let handle = ctx.picture(url, size.width as u32, height as u32, false)?;
        Some(Pic::new(handle, Size::new(size.width, height)))
    });
    if let Some(still) = still {
        tile = tile.push(container(still).height(size.height).clip(true));
    }
    Some(tile.into())
}

/// Converts raw `ProfileFrameLayer` metadata into positioned/sized [`FrameLayer`]
/// entries for a card `width` wide with frame overhang `side` on each side.
pub(crate) fn build_frame_layers(
    ctx: crate::ctx::Ctx<'_>,
    frame: &[yapfast_core::chat::ProfileFrameLayer],
    width: f32,
    side: f32,
    large: bool,
) -> Vec<FrameLayer> {
    let across = (width + 2.0 * side).max(1.0);
    frame
        .iter()
        .filter_map(|layer| {
            let kind = match layer.kind.as_str() {
                "staple" => FrameKind::Staple,
                "rail" => FrameKind::Rail,
                "border" => FrameKind::Border,
                _ => return None,
            };
            let anchor = match layer.anchor.as_str() {
                "bottom" => FrameAnchor::Bottom,
                "center" => FrameAnchor::Center,
                _ => FrameAnchor::Top,
            };
            if large && kind == FrameKind::Staple && anchor == FrameAnchor::Bottom {
                return None;
            }
            let picture = ctx.state.pictures.get(&layer.src)?;
            if picture.width == 0 {
                return None;
            }
            let height = (across * picture.height as f32 / picture.width as f32).round();
            let handle = ctx.picture(&layer.src, across as u32, height as u32, false)?;
            Some(FrameLayer {
                picture: handle,
                height,
                kind,
                anchor,
                front: layer.front,
            })
        })
        .collect()
}

/// Miniature dark profile card wrapped in the provided `frame` layers for
/// catalog thumbnails and editor tiles.
pub(crate) fn frame_tile_layers<'a>(
    ctx: crate::ctx::Ctx<'a>,
    frame: &[yapfast_core::chat::ProfileFrameLayer],
    size: Size,
) -> Option<Element<'a, Message>> {
    if frame.is_empty() {
        return None;
    }
    let side = (size.width * 0.06).clamp(4.0, 8.0);
    let card_w = (size.width - side * 2.0 - 8.0).max(40.0);
    let card_h = (size.height - 20.0).max(44.0);
    let layers = build_frame_layers(ctx, frame, card_w, side, false);
    if layers.is_empty() {
        return None;
    }
    let mini_card = stack![
        container(Space::new().width(card_w).height(card_h))
            .width(card_w)
            .height(card_h)
            .style(|_| crate::style::rounded(crate::style::hex(0x232428), 6.0)),
        container(Space::new().width(card_w).height((card_h * 0.30).round()))
            .width(card_w)
            .height((card_h * 0.30).round())
            .style(|_| crate::style::rounded(
                crate::style::hex(0x3a3d46),
                crate::style::corners([6.0, 6.0, 0.0, 0.0]),
            )),
        crate::controls::placed(
            container(Space::new())
                .width(16.0)
                .height(16.0)
                .style(|_| crate::style::rounded(crate::style::hex(0x5865f2), 8.0)),
            8.0,
            (card_h * 0.22).round(),
        ),
        crate::controls::placed(
            container(Space::new())
                .width((card_w * 0.56).round())
                .height(5.0)
                .style(|_| crate::style::rounded(crate::style::hex(0x6d707d), 2.5)),
            8.0,
            (card_h * 0.56).round(),
        ),
        crate::controls::placed(
            container(Space::new())
                .width((card_w * 0.40).round())
                .height(4.0)
                .style(|_| crate::style::rounded(crate::style::hex(0x4a4d57), 2.0)),
            8.0,
            (card_h * 0.72).round(),
        ),
    ]
    .width(card_w)
    .height(card_h);
    let framed = Framed::new(mini_card, layers, side, 0.0);
    Some(
        container(framed)
            .width(size.width)
            .height(size.height)
            .align_x(iced::Alignment::Center)
            .align_y(iced::Alignment::Center)
            .into(),
    )
}

/// The editor's tile of the equipped Profile Frame on a miniature dark card.
pub(crate) fn frame_tile<'a>(
    ctx: crate::ctx::Ctx<'a>,
    shown: &Shown,
    size: Size,
) -> Option<Element<'a, Message>> {
    let profile = shown.look.profile();
    let frame = ctx.state.cosmetics.frame(Some(&profile.frame))?;
    frame_tile_layers(ctx, frame, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(start: u32, duration: u32, looped: bool, loop_delay: u32) -> EffectLayer {
        EffectLayer {
            src: String::new(),
            x: 0,
            y: 0,
            start,
            duration,
            looped,
            loop_delay,
        }
    }

    /// The effect eases to 35% under the pointer over 0.6 s, and back,
    /// as Discord's `.profileEffects` transition does.
    #[test]
    fn an_effect_fades_under_the_pointer_and_back() {
        let at = Instant::now();
        let after = |ms: u64| at + Duration::from_millis(ms);
        assert_eq!(effect_opacity(false, None, at), 1.0, "at rest");
        assert_eq!(effect_opacity(true, Some(at), at), 1.0);
        assert!((effect_opacity(true, Some(at), after(300)) - 0.675).abs() < 0.01);
        assert!((effect_opacity(true, Some(at), after(600)) - HOVERED).abs() < 1e-5);
        assert_eq!(effect_opacity(false, Some(at), after(1000)), 1.0);
        assert!(effect_opacity(false, Some(at), after(100)) < 0.5);
    }

    #[test]
    fn layers_show_from_their_start_for_their_duration_and_again_when_they_loop() {
        let once = layer(100, 500, false, 0);
        assert!(!layer_shown(&once, 50));
        assert!(layer_shown(&once, 100) && layer_shown(&once, 600));
        assert!(!layer_shown(&once, 601));
        let again = layer(0, 400, true, 600);
        assert!(layer_shown(&again, 300));
        assert!(!layer_shown(&again, 700), "in its delay");
        assert!(layer_shown(&again, 1100), "the next round");
        let always = layer(0, 400, true, 0);
        assert!(layer_shown(&always, 5000));
    }

    #[test]
    fn ticks_fall_only_when_a_layer_shows_or_goes() {
        let effect = ProfileEffect {
            sku: "1".into(),
            still: None,
            layers: vec![layer(100, 500, false, 0), layer(200, 300, false, 0)],
        };
        assert_eq!(next_change(&effect, 0), Some(100));
        assert_eq!(next_change(&effect, 100), Some(200));
        assert_eq!(next_change(&effect, 200), Some(501));
        assert_eq!(next_change(&effect, 501), Some(601));
        assert!(finished(&effect, 601));
        assert_eq!(next_change(&effect, 601), None, "played out: no more ticks");
        // A layer that loops forever with no delay asks for nothing more
        // once it shows.
        let looping = ProfileEffect {
            layers: vec![layer(0, 400, true, 0)],
            ..effect
        };
        assert_eq!(next_change(&looping, 10), None);
        assert!(!finished(&looping, 100_000));
    }
}
