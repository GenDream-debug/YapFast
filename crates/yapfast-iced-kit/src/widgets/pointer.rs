//! What the pointer does to a child: the timeline's presses ([`Watch`]),
//! a right press ([`RightPress`]), what shows under it ([`Hover`]), where a
//! button is as it's pressed ([`Spot`]), the wheel with Ctrl
//! ([`CtrlWheel`]), and a child that keeps the pointer's moves over it from
//! what it floats over ([`Holds`]).

use std::time::{Duration, Instant};

use iced::{
    Background, Color, Element, Length, Point, Rectangle, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
        widget::{Operation, Tree, tree},
    },
    window,
};

use super::{At, Hooks, Inner, Renderer, Stateless, Wrap, gradient_quad};

/// Its child, and what a left press nothing in it took and the left
/// button's release say: the timeline's selection is cleared by the first
/// and ends with the second, wherever the pointer is then.
pub struct Watch<M> {
    on_blank: Option<M>,
    on_release: Option<M>,
}

impl<M: Clone> Watch<M> {
    pub fn new<'a>(
        child: impl Into<Element<'a, M>>,
        on_blank: Option<M>,
        on_release: Option<M>,
    ) -> Wrap<'a, Self, M> {
        Wrap::new(
            child,
            Self {
                on_blank,
                on_release,
            },
        )
    }
}

impl<M: Clone> Hooks<M> for Watch<M> {
    type State = Stateless;

    fn update(
        &mut self,
        _: &mut Stateless,
        event: &iced::Event,
        at: At,
        shell: &mut Shell<'_, M>,
        child: &mut Inner<'_, '_, M>,
    ) {
        child.update(shell);
        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if !shell.is_event_captured() && at.cursor.is_over(at.bounds) =>
            {
                if let Some(message) = &self.on_blank {
                    shell.publish(message.clone());
                }
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if let Some(message) = &self.on_release {
                    shell.publish(message.clone());
                }
            }
            _ => {}
        }
    }
}

/// Its child, whose pointer is `look` over its grip: a picture in a corner
/// of the window, which a drag at the corner away from it resizes. The
/// shape changes as the pointer comes and goes, with no message; a left
/// press on the grip sends `on_press` and goes no further, so a button of
/// the child's under the grip doesn't take a press the pointer said would
/// resize.
pub struct Grip<M> {
    /// Where the grip is, from the child's own top left, and the pointer's
    /// shape there.
    at: Rectangle,
    look: mouse::Interaction,
    on_press: M,
}

impl<M: Clone> Grip<M> {
    pub fn new<'a>(
        child: impl Into<Element<'a, M>>,
        at: Rectangle,
        look: mouse::Interaction,
        on_press: M,
    ) -> Wrap<'a, Self, M> {
        Wrap::new(child, Self { at, look, on_press })
    }

    fn on_grip(&self, at: &At) -> bool {
        let grip = Rectangle {
            x: at.bounds.x + self.at.x,
            y: at.bounds.y + self.at.y,
            ..self.at
        };
        at.cursor
            .position()
            .is_some_and(|position| grip.contains(position))
    }
}

impl<M: Clone> Hooks<M> for Grip<M> {
    type State = Stateless;

    fn update(
        &mut self,
        _: &mut Stateless,
        event: &iced::Event,
        at: At,
        shell: &mut Shell<'_, M>,
        child: &mut Inner<'_, '_, M>,
    ) {
        if let iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
            && !shell.is_event_captured()
            && self.on_grip(&at)
        {
            shell.publish(self.on_press.clone());
            shell.capture_event();
            return;
        }
        child.update(shell);
    }

    fn interaction(&self, _: &Stateless, at: At, child: mouse::Interaction) -> mouse::Interaction {
        if self.on_grip(&at) { self.look } else { child }
    }
}

/// Its child, which keeps the pointer's moves over it to itself: what it
/// floats over, drawn before it (a message's row under the hover bar that
/// reaches over it), doesn't take the pointer while it's over the child,
/// nor does what it's in say the pointer left. Lists that overlap so
/// ([`Rows`](super::Rows), iced's stack) hand events to what's drawn last
/// first.
pub struct Holds;

impl Holds {
    pub fn new<'a, M: Clone>(child: impl Into<Element<'a, M>>) -> Wrap<'a, Self, M> {
        Wrap::new(child, Self)
    }
}

impl<M: Clone> Hooks<M> for Holds {
    type State = Stateless;

    fn update(
        &mut self,
        _: &mut Stateless,
        event: &iced::Event,
        at: At,
        shell: &mut Shell<'_, M>,
        child: &mut Inner<'_, '_, M>,
    ) {
        child.update(shell);
        if let iced::Event::Mouse(mouse::Event::CursorMoved { .. }) = event
            && at.cursor.is_over(at.bounds)
        {
            shell.capture_event();
        }
    }
}

/// Its child, and a message with the point a right press on it gives, from
/// the corner of the viewport it's drawn in, for a context menu at the
/// pointer.
pub struct RightPress<'a, M> {
    on: Option<Box<dyn Fn(Point) -> M + 'a>>,
    spot: Option<&'a std::cell::Cell<Point>>,
    /// Sent with each press noted, for an app that acts on where it was.
    told: Option<M>,
}

impl<'a, M: Clone> RightPress<'a, M> {
    pub fn new(
        child: impl Into<Element<'a, M>>,
        on: impl Fn(Point) -> M + 'a,
    ) -> Wrap<'a, Self, M> {
        Wrap::new(
            child,
            Self {
                on: Some(Box::new(on)),
                spot: None,
                told: None,
            },
        )
    }

    /// Around the whole window: notes where in it each press is, before
    /// what's pressed hears of it, so a button that opens a menu can open
    /// it there without a message for each move of the pointer.
    pub fn spot(
        child: impl Into<Element<'a, M>>,
        spot: &'a std::cell::Cell<Point>,
    ) -> Wrap<'a, Self, M> {
        Wrap::new(
            child,
            Self {
                on: None,
                spot: Some(spot),
                told: None,
            },
        )
    }
}

impl<M: Clone> Wrap<'_, RightPress<'_, M>, M> {
    /// Sends `message` with each press noted, ahead of what the press
    /// itself sends: a press costs no message without it.
    pub fn telling(mut self, message: Option<M>) -> Self {
        self.hooks.told = message;
        self
    }
}

impl<M: Clone> Hooks<M> for RightPress<'_, M> {
    type State = Stateless;

    fn update(
        &mut self,
        _: &mut Stateless,
        event: &iced::Event,
        at: At,
        shell: &mut Shell<'_, M>,
        child: &mut Inner<'_, '_, M>,
    ) {
        if let Some(spot) = self.spot
            && let iced::Event::Mouse(mouse::Event::ButtonPressed(_)) = event
            && let Some(position) = at.cursor.position()
        {
            spot.set(position);
            if let Some(told) = &self.told {
                shell.publish(told.clone());
            }
        }
        child.update(shell);
        if let Some(on) = &self.on
            && let iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event
            && !shell.is_event_captured()
            && let Some(position) = at.cursor.position_over(at.bounds)
            && at.viewport.contains(position)
        {
            // From the corner of what shows of the list it's in: a
            // scrollable's children see the pointer in the list's own
            // space, scrolled.
            shell.publish(on(position - Vector::new(at.viewport.x, at.viewport.y)));
            shell.capture_event();
        }
    }
}

// ---------------------------------------------------------------------------
// What shows under the pointer

/// Its child, with `over` laid on it, in a layer of its own, only while
/// the pointer is on it (or while `kept`): a tile's buttons, a picture in
/// picture's title, a video's controls. The pointer coming and going costs
/// a redraw, not a message.
pub struct Hover<'a, M> {
    base: Element<'a, M>,
    over: Element<'a, M>,
    shade: Option<Background>,
    kept: bool,
    grace: Option<Duration>,
    idle_hide: Option<Duration>,
    scrims: Option<(f32, f32, f32)>,
}

impl<'a, M: Clone> Hover<'a, M> {
    pub fn new(base: impl Into<Element<'a, M>>, over: impl Into<Element<'a, M>>) -> Self {
        Self {
            base: base.into(),
            over: over.into(),
            shade: None,
            kept: false,
            grace: None,
            idle_hide: None,
            scrims: None,
        }
    }

    /// Lays `shade` over the child while `over` shows, under it.
    pub fn shade(mut self, shade: impl Into<Background>) -> Self {
        self.shade = Some(shade.into());
        self
    }

    /// Shows `over` whether the pointer is on it or not.
    pub fn kept(mut self, kept: bool) -> Self {
        self.kept = kept;
        self
    }

    /// Keeps `over` visible briefly after the pointer exits to avoid flicker
    /// near edge controls.
    pub fn grace(mut self, duration: Duration) -> Self {
        self.grace = Some(duration);
        self
    }

    /// Hides `over` after `duration` of pointer inactivity when not hovering
    /// the top or bottom control bands.
    pub fn idle_hide(mut self, duration: Duration) -> Self {
        self.idle_hide = Some(duration);
        self
    }

    /// Draws smooth fading top and bottom black gradient scrims under `over`:
    /// `(top_height, bottom_height, max_alpha)`.
    pub fn scrims(mut self, top: f32, bottom: f32, alpha: f32) -> Self {
        self.scrims = Some((top, bottom, alpha));
        self
    }
}

/// Smooth reveal state for [`Hover`].
#[derive(Default)]
struct Hovered {
    over: bool,
    dragging: bool,
    in_band: bool,
    left_at: Option<Instant>,
    moved_at: Option<Instant>,
    last_cursor: Option<Point>,
    reveal: f32,
    last_tick: Option<Instant>,
}

impl<M: Clone> Hover<'_, M> {
    fn target_shown(&self, state: &Hovered, now: Instant) -> bool {
        if self.kept || state.dragging {
            return true;
        }
        if state.over {
            if let Some(idle) = self.idle_hide
                && !state.in_band
                && state
                    .moved_at
                    .is_some_and(|moved| now.saturating_duration_since(moved) >= idle)
            {
                return false;
            }
            return true;
        }
        self.grace.is_some_and(|grace| {
            state
                .left_at
                .is_some_and(|left| now.saturating_duration_since(left) < grace)
        })
    }

    fn shown(&self, tree: &Tree) -> bool {
        let state = tree.state.downcast_ref::<Hovered>();
        state.reveal > 0.01 || self.target_shown(state, Instant::now())
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for Hover<'_, M> {
    fn size(&self) -> Size<Length> {
        self.base.as_widget().size()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Hovered>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Hovered::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.base), Tree::new(&self.over)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.base, &self.over]);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let base = self
            .base
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        let size = base.size();
        let over = self.over.as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        layout::Node::with_children(size, vec![base, over])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let mut children = layout.children();
        let (base, over) = (
            children.next().expect("base"),
            children.next().expect("over"),
        );
        self.base
            .as_widget_mut()
            .operate(&mut tree.children[0], base, renderer, operation);
        self.over
            .as_widget_mut()
            .operate(&mut tree.children[1], over, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let now = Instant::now();
        let bounds = layout.bounds();
        {
            let hovered = tree.state.downcast_mut::<Hovered>();
            let on = match event {
                iced::Event::Mouse(mouse::Event::CursorLeft)
                | iced::Event::Window(window::Event::Unfocused) => Some(false),
                iced::Event::Mouse(_) => Some(cursor.is_over(bounds)),
                _ => None,
            };
            if let Some(on) = on {
                if on && !hovered.over {
                    hovered.over = true;
                    hovered.left_at = None;
                    hovered.moved_at = Some(now);
                    hovered.last_tick = Some(now);
                    if let Some(idle) = self.idle_hide {
                        shell.request_redraw_at(now + idle);
                    }
                    shell.request_redraw();
                } else if !on && hovered.over {
                    hovered.over = false;
                    hovered.in_band = false;
                    hovered.left_at = Some(now);
                    hovered.last_tick = Some(now);
                    if let Some(grace) = self.grace {
                        shell.request_redraw_at(now + grace);
                    }
                    shell.request_redraw();
                }
                if on {
                    let pos = cursor.position();
                    if let Some(pos) = pos {
                        let (top_band, bottom_band) =
                            self.scrims.map_or((76.0, 104.0), |(top, bottom, _)| {
                                (top.max(76.0), bottom.max(104.0))
                            });
                        let rel_y = pos.y - bounds.y;
                        hovered.in_band =
                            rel_y <= top_band || rel_y >= (bounds.height - bottom_band);
                    }
                    if pos.is_some() && hovered.last_cursor != pos {
                        hovered.last_cursor = pos;
                        hovered.moved_at = Some(now);
                        if let Some(idle) = self.idle_hide {
                            shell.request_redraw_at(now + idle);
                        }
                        if self.idle_hide.is_some() && hovered.reveal < 0.99 {
                            shell.request_redraw();
                        }
                    }
                }
            }
            if matches!(
                event,
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            ) && hovered.dragging
            {
                hovered.dragging = false;
                if let Some(grace) = self.grace
                    && !hovered.over
                {
                    hovered.left_at = Some(now);
                    shell.request_redraw_at(now + grace);
                }
                shell.request_redraw();
            }
            if let iced::Event::Window(window::Event::RedrawRequested(at)) = event {
                let want = self.target_shown(hovered, *at);
                let target = if want { 1.0 } else { 0.0 };
                if self.scrims.is_some() {
                    let dt = hovered
                        .last_tick
                        .map(|last| at.saturating_duration_since(last).as_secs_f32())
                        .unwrap_or(0.0)
                        .min(0.05);
                    let duration = if want { 0.14 } else { 0.18 };
                    let step = if dt > 0.0 { dt / duration } else { 0.0 };
                    if want {
                        hovered.reveal = (hovered.reveal + step).min(1.0);
                    } else {
                        hovered.reveal = (hovered.reveal - step).max(0.0);
                    }
                    if (hovered.reveal - target).abs() > 0.005 {
                        shell.request_redraw();
                    } else {
                        hovered.reveal = target;
                    }
                } else {
                    hovered.reveal = target;
                }
                hovered.last_tick = Some(*at);
                if want && !self.kept && !hovered.dragging {
                    if !hovered.over
                        && let Some(grace) = self.grace
                        && let Some(left) = hovered.left_at
                    {
                        let deadline = left + grace;
                        if deadline > *at {
                            shell.request_redraw_at(deadline);
                        }
                    } else if hovered.over
                        && !hovered.in_band
                        && let Some(idle) = self.idle_hide
                        && let Some(moved) = hovered.moved_at
                    {
                        let deadline = moved + idle;
                        if deadline > *at {
                            shell.request_redraw_at(deadline);
                        }
                    }
                }
            }
        }
        let shown = self.shown(tree);
        let mut children = layout.children();
        let (base, over) = (
            children.next().expect("base"),
            children.next().expect("over"),
        );
        if shown {
            self.over.as_widget_mut().update(
                &mut tree.children[1],
                event,
                over,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if shell.is_event_captured() {
                if matches!(
                    event,
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                ) {
                    tree.state.downcast_mut::<Hovered>().dragging = true;
                }
                return;
            }
        }
        self.base.as_widget_mut().update(
            &mut tree.children[0],
            event,
            base,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let mut children = layout.children();
        let (base, over) = (
            children.next().expect("base"),
            children.next().expect("over"),
        );
        if self.shown(tree) {
            let interaction = self.over.as_widget().mouse_interaction(
                &tree.children[1],
                over,
                cursor,
                viewport,
                renderer,
            );
            if interaction != mouse::Interaction::None {
                return interaction;
            }
        }
        self.base
            .as_widget()
            .mouse_interaction(&tree.children[0], base, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let mut children = layout.children();
        let (base, over) = (
            children.next().expect("base"),
            children.next().expect("over"),
        );
        self.base.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            base,
            cursor,
            viewport,
        );
        if self.shown(tree) {
            let hovered = tree.state.downcast_ref::<Hovered>();
            let reveal = if self.scrims.is_some() {
                let t = hovered.reveal.clamp(0.0, 1.0);
                1.0 - (1.0 - t) * (1.0 - t)
            } else {
                1.0
            };
            let bounds = layout.bounds();
            renderer.with_layer(bounds, |renderer| {
                if let Some(shade) = self.shade {
                    // A pixel past the child, cut back by the layer's own
                    // edge: a gradient's foot lands a fraction of a window
                    // pixel short of the child's, and the row it leaves
                    // shows what's under it a shade lighter than itself.
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: bounds.expand(1.0),
                            ..renderer::Quad::default()
                        },
                        shade,
                    );
                }
                if let Some((top_h, bottom_h, max_alpha)) = self.scrims {
                    let alpha = (max_alpha * reveal).clamp(0.0, 1.0);
                    if alpha > 0.005 {
                        let dark = Color::from_rgba(0.0, 0.0, 0.0, alpha);
                        let clear = Color::from_rgba(0.0, 0.0, 0.0, 0.0);
                        let top = top_h.min(bounds.height * 0.45);
                        if top > 1.0 {
                            gradient_quad(
                                renderer,
                                Rectangle::new(
                                    Point::new(bounds.x, bounds.y),
                                    Size::new(bounds.width, top),
                                ),
                                0.0,
                                180.0,
                                &[(0.0, dark), (1.0, clear)],
                            );
                        }
                        let bottom = bottom_h.min(bounds.height * 0.5);
                        if bottom > 1.0 {
                            gradient_quad(
                                renderer,
                                Rectangle::new(
                                    Point::new(bounds.x, bounds.y + bounds.height - bottom),
                                    Size::new(bounds.width, bottom),
                                ),
                                0.0,
                                0.0,
                                &[(0.0, dark), (1.0, clear)],
                            );
                        }
                    }
                }
                self.over.as_widget().draw(
                    &tree.children[1],
                    renderer,
                    theme,
                    style,
                    over,
                    cursor,
                    viewport,
                );
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, M, Theme, Renderer>> {
        let shown = self.shown(tree);
        let mut children = layout.children();
        let (base, over) = (
            children.next().expect("base"),
            children.next().expect("over"),
        );
        let (base_tree, over_tree) = tree.children.split_at_mut(1);
        let mut overlays = Vec::new();
        if let Some(overlay) = self.base.as_widget_mut().overlay(
            &mut base_tree[0],
            base,
            renderer,
            viewport,
            translation,
        ) {
            overlays.push(overlay);
        }
        if shown
            && let Some(overlay) = self.over.as_widget_mut().overlay(
                &mut over_tree[0],
                over,
                renderer,
                viewport,
                translation,
            )
        {
            overlays.push(overlay);
        }
        (!overlays.is_empty())
            .then(|| iced::advanced::overlay::Group::with_children(overlays).overlay())
    }
}

impl<'a, M: Clone + 'a> From<Hover<'a, M>> for Element<'a, M> {
    fn from(hover: Hover<'a, M>) -> Self {
        Element::new(hover)
    }
}

// ---------------------------------------------------------------------------
// Where a button is

/// Its child, noting its bounds in the window into `spot` as a press lands
/// on it, before the child hears of it: a button that opens a menu above
/// itself (a device toggle's caret, the call's share button) opens it
/// there.
pub struct Spot<'a> {
    spot: &'a std::cell::Cell<Rectangle>,
    from_press: bool,
}

impl<'a> Spot<'a> {
    pub fn new<M: Clone>(
        child: impl Into<Element<'a, M>>,
        spot: &'a std::cell::Cell<Rectangle>,
    ) -> Wrap<'a, Self, M> {
        Wrap::new(
            child,
            Self {
                spot,
                from_press: false,
            },
        )
    }
}

impl<M: Clone> Wrap<'_, Spot<'_>, M> {
    /// Notes its bounds from the press instead, for a child in a list that
    /// scrolls, whose bounds aren't the window's: `App::pressed_spot` puts
    /// them in the window.
    pub fn by_press(mut self) -> Self {
        self.hooks.from_press = true;
        self
    }
}

impl<M: Clone> Hooks<M> for Spot<'_> {
    type State = Stateless;

    fn update(
        &mut self,
        _: &mut Stateless,
        event: &iced::Event,
        at: At,
        shell: &mut Shell<'_, M>,
        child: &mut Inner<'_, '_, M>,
    ) {
        if let iced::Event::Mouse(mouse::Event::ButtonPressed(_)) = event
            && let Some(position) = at.cursor.position_over(at.bounds)
        {
            self.spot.set(if self.from_press {
                at.bounds - (position - Point::ORIGIN)
            } else {
                at.bounds
            });
        }
        child.update(shell);
    }
}

// ---------------------------------------------------------------------------
// Ctrl and the wheel

/// Around the whole window: the wheel with Ctrl held zooms, and nothing
/// under it scrolls. What a turn of the wheel or a touchpad's pixels come
/// to is `turn`'s, over a `W` kept from one to the next, which `reset`
/// clears as Ctrl goes up or the window loses the focus: a step, once
/// there's enough for one.
pub struct CtrlWheel<M, W> {
    turn: fn(&mut W, mouse::ScrollDelta) -> Option<M>,
    reset: fn(&mut W),
}

impl<M: Clone, W: Default + 'static> CtrlWheel<M, W> {
    pub fn new<'a>(
        child: impl Into<Element<'a, M>>,
        turn: fn(&mut W, mouse::ScrollDelta) -> Option<M>,
        reset: fn(&mut W),
    ) -> Wrap<'a, Self, M> {
        Wrap::new(child, Self { turn, reset })
    }
}

pub struct CtrlWheelState<W> {
    control: bool,
    wheel: W,
}

impl<W: Default> Default for CtrlWheelState<W> {
    fn default() -> Self {
        Self {
            control: false,
            wheel: W::default(),
        }
    }
}

impl<M: Clone, W: Default + 'static> Hooks<M> for CtrlWheel<M, W> {
    type State = CtrlWheelState<W>;

    fn update(
        &mut self,
        state: &mut CtrlWheelState<W>,
        event: &iced::Event,
        _: At,
        shell: &mut Shell<'_, M>,
        child: &mut Inner<'_, '_, M>,
    ) {
        match event {
            iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                state.control = modifiers.control();
                if !state.control {
                    (self.reset)(&mut state.wheel);
                }
            }
            iced::Event::Window(window::Event::Unfocused) => {
                // Ctrl may be let go elsewhere.
                state.control = false;
                (self.reset)(&mut state.wheel);
            }
            iced::Event::Mouse(mouse::Event::WheelScrolled { delta }) if state.control => {
                if let Some(message) = (self.turn)(&mut state.wheel, *delta) {
                    shell.publish(message);
                }
                shell.capture_event();
                return;
            }
            _ => {}
        }
        child.update(shell);
    }
}
