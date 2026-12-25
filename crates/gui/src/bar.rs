//! The bar that shows there is more to scroll to. GPUI scrolls, but draws nothing for it, and its own list of parts has
//! no scrollbar (looked at 0.3).
use gpui::{
    Bounds, DispatchPhase, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ListState, Pixels, Point, ScrollHandle, Stateful, Styled,
    Div, canvas, fill, point, prelude::*, px, rgba, size,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

thread_local! {
    static HANDLES: RefCell<HashMap<&'static str, ScrollHandle>> = RefCell::default();
    /// The bar that is dragged, and where on it the mouse took hold.
    static HELD: Cell<Option<(&'static str, Pixels)>> = const { Cell::new(None) };
}

/// How far something with this name is scrolled. It is remembered while the window is open.
pub fn handle(id: &'static str) -> ScrollHandle {
    HANDLES.with_borrow_mut(|all| all.entry(id).or_default().clone())
}

/// What scrolls: a part of a page, or a list that only builds the rows in sight.
trait Scrolled: Clone + 'static {
    fn seen(&self) -> Bounds<Pixels>;
    fn over(&self) -> Pixels;
    fn offset(&self) -> Pixels;
    fn go(&self, to: Point<Pixels>);
}

impl Scrolled for ScrollHandle {
    fn seen(&self) -> Bounds<Pixels> {
        self.bounds()
    }
    fn over(&self) -> Pixels {
        self.max_offset().y
    }
    fn offset(&self) -> Pixels {
        ScrollHandle::offset(self).y
    }
    fn go(&self, to: Point<Pixels>) {
        self.set_offset(to);
    }
}

impl Scrolled for ListState {
    fn seen(&self) -> Bounds<Pixels> {
        self.viewport_bounds()
    }
    fn over(&self) -> Pixels {
        self.max_offset_for_scrollbar().y
    }
    fn offset(&self) -> Pixels {
        self.scroll_px_offset_for_scrollbar().y
    }
    fn go(&self, to: Point<Pixels>) {
        self.set_offset_from_scrollbar(to);
    }
}

const WIDE: Pixels = px(5.);
const EDGE: Pixels = px(3.);

/// Where the bar stands in what is seen, `None` when all of it is seen.
fn place(seen: Bounds<Pixels>, over: Pixels, offset: Pixels) -> Option<Bounds<Pixels>> {
    if over <= px(2.) || seen.size.height < px(48.) {
        return None;
    }
    let track = seen.size.height - EDGE * 2.;
    let tall = (track * (seen.size.height / (seen.size.height + over))).max(px(28.));
    let part = (-offset / over).clamp(0., 1.);
    Some(Bounds::new(point(seen.right() - WIDE - EDGE, seen.top() + EDGE + (track - tall) * part), size(WIDE, tall)))
}

/// The last child of something that scrolls with `handle`, so that it is drawn over the others.
fn bar<T: Scrolled>(id: &'static str, handle: &T) -> impl IntoElement + use<T> {
    let handle = handle.clone();
    let of = handle.clone();
    canvas(
        move |_, window, _| {
            let seen = of.seen();
            let bar = place(seen, of.over(), of.offset())?;
            let strip = Bounds::new(point(seen.right() - px(11.), seen.top()), size(px(11.), seen.size.height));
            Some((bar, window.insert_hitbox(strip, HitboxBehavior::BlockMouseExceptScroll)))
        },
        move |_, found, window, _| {
            let Some((bar, strip)) = found else { return };
            let near = strip.is_hovered(window) || HELD.get().is_some_and(|(held, _)| held == id);
            // Seen on the dark panels and on the cream ones.
            window.paint_quad(fill(bar, rgba(if near { 0xb5a893ff } else { 0x9a8f7fc0 })).corner_radii(WIDE / 2.));
            let scroll = move |handle: &T, y: Pixels, grip: Pixels| {
                let (seen, over) = (handle.seen(), handle.over());
                let free = seen.size.height - EDGE * 2. - bar.size.height;
                if free > px(0.) {
                    let part = ((y - grip - seen.top() - EDGE) / free).clamp(0., 1.);
                    handle.go(point(px(0.), -over * part));
                }
            };
            let down = handle.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && strip.is_hovered(window) {
                    let y = event.position.y;
                    let on = y >= bar.top() && y <= bar.bottom();
                    let grip = if on { y - bar.top() } else { bar.size.height / 2. };
                    HELD.set(Some((id, grip)));
                    scroll(&down, y, grip);
                    cx.stop_propagation();
                    window.refresh();
                }
            });
            let moved = handle.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _| {
                let Some((_, grip)) = HELD.get().filter(|(held, _)| phase == DispatchPhase::Bubble && *held == id) else { return };
                if event.pressed_button == Some(MouseButton::Left) {
                    scroll(&moved, event.position.y, grip);
                } else {
                    HELD.set(None);
                }
                window.refresh();
            });
            window.on_mouse_event(move |_: &MouseUpEvent, _, window, _| {
                if HELD.get().is_some_and(|(held, _)| held == id) {
                    HELD.set(None);
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// The bar for a list that only builds the rows in sight, laid over it.
pub fn of_list(id: &'static str, list: &ListState) -> impl IntoElement + use<> {
    bar(id, list)
}

/// Lets this scroll, with a bar. To be called after its last child.
pub trait Scrolls: Sized {
    fn scrolls(self, id: &'static str) -> Self {
        self.scrolls_with(id, &handle(id))
    }
    fn scrolls_with(self, id: &'static str, handle: &ScrollHandle) -> Self;
}

impl Scrolls for Stateful<Div> {
    fn scrolls_with(self, id: &'static str, handle: &ScrollHandle) -> Self {
        self.overflow_y_scroll().track_scroll(handle).child(bar(id, handle))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_goes_from_end_to_end() {
        let seen = Bounds::new(point(px(10.), px(100.)), size(px(200.), px(400.)));
        assert!(place(seen, px(0.), px(0.)).is_none());
        let top = place(seen, px(400.), px(0.)).unwrap();
        assert_eq!((top.top(), top.size.height), (px(103.), px(197.)));
        assert!(top.right() <= seen.right());
        assert_eq!(place(seen, px(400.), px(-400.)).unwrap().bottom(), px(497.));
        // A very long list still has a bar to take hold of.
        assert_eq!(place(seen, px(90_000.), px(0.)).unwrap().size.height, px(28.));
    }
}
