//! The window chrome the app draws when the platform hands the window's frame to it: Wayland
//! compositors that leave the frame to the client instead of drawing server-side decorations. It
//! is Horizon Offline Launcher's `titlebar.rs` (MIT), whose frame inspired Syncraft's `frame.rs`: a
//! 32 px bar with the mark and the name, the window menu on a right click, minimize, maximize and
//! close, and the edge handles without which a client-decorated window cannot be resized.
//!
//! macOS and Windows keep their native chrome, so nothing is drawn there. `SYNCRAFT_CLIENT_CHROME`
//! draws the bar anyway, which is how the Linux chrome is rendered and reviewed on a Mac.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{
    CursorStyle, Decorations, Div, FontWeight, MouseButton, ObjectFit, ResizeEdge, Window, div,
    img, prelude::*, px,
};

use crate::assets::LOGO_MAIN;
use crate::glass::{self as g, fill, ink};

/// The bar's height, the design's 32 px.
pub const HEIGHT: f32 = 32.;
/// One window control's width, the design's 46 px.
const CONTROL: f32 = 46.;
/// The edge handles' thickness and the corners' size.
const EDGE: f32 = 5.;
const CORNER: f32 = 9.;

/// Set from the environment before the app starts: draw the bar on a platform with native chrome.
static PREVIEW: AtomicBool = AtomicBool::new(false);

/// Draw the bar on every platform, for rendering and reviewing the Linux chrome on a Mac.
pub fn set_preview(on: bool) {
    PREVIEW.store(on, Ordering::Relaxed);
}

/// Whether this window has no native frame and the app must draw one. A fullscreen window has no
/// frame at all.
pub fn drawn(window: &Window) -> bool {
    !window.is_fullscreen()
        && (PREVIEW.load(Ordering::Relaxed)
            || (cfg!(target_os = "linux")
                && matches!(window.window_decorations(), Decorations::Client { .. })))
}

/// How much of the window's top the bar takes: its height, or nothing when the platform draws
/// the frame itself.
pub fn height(window: &Window) -> f32 {
    if drawn(window) { HEIGHT } else { 0. }
}

/// The title bar: the mark and the name in a drag region, then the window's controls. The whole
/// bar is the drag region of a native title bar, so it starts a window move on a left press (a
/// double click zooms) and shows the window menu on a right press. `on_close` is the app's quit
/// flow: it runs directly instead of through an action dispatch, so the button works whichever
/// window the platform considers active.
pub fn render(
    window: &Window,
    on_close: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Option<Div> {
    if !drawn(window) {
        return None;
    }
    let controls = window.window_controls();
    let mut drag = div()
        .id("window-drag")
        .flex()
        .flex_1()
        .h_full()
        .items_center()
        .gap(px(8.))
        .pl(px(14.))
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count >= 2 {
                window.zoom_window();
            } else {
                window.start_window_move();
            }
        });
    if controls.window_menu {
        drag = drag.on_mouse_down(MouseButton::Right, |event, window, _| {
            window.show_window_menu(event.position);
        });
    }
    drag = drag
        .child(
            img(LOGO_MAIN)
                .flex_none()
                .size(px(16.))
                .rounded(px(4.))
                .object_fit(ObjectFit::Contain),
        )
        .child(g::text(13., FontWeight::MEDIUM, ink::QUIET).child("Syncraft"));

    // The glyphs are the design's 1 px strokes, not icons: minimize is a line, and maximize a
    // square that turns into two when the window is zoomed.
    let glyph = g::white(ink::SOFT);
    let mut bar = div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(HEIGHT))
        .bg(g::white(0.045))
        .border_b_1()
        .border_color(g::white(0.06))
        .text_color(glyph)
        .child(drag);

    if controls.minimize {
        bar = bar.child(
            div()
                .id("window-minimize")
                .aria_label("Minimize")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(CONTROL))
                .h_full()
                .cursor_pointer()
                .hover(|s| s.bg(g::white(fill::BUTTON)))
                .child(div().w(px(10.)).h(px(1.)).bg(glyph))
                .on_click(|_, window, _| window.minimize_window()),
        );
    }

    if controls.maximize {
        let square = || {
            div()
                .absolute()
                .size(px(10.))
                .border_1()
                .border_color(glyph)
        };
        let icon = div().relative().size(px(14.));
        let icon = if window.is_maximized() {
            icon.child(
                div()
                    .absolute()
                    .left(px(4.))
                    .top_0()
                    .size(px(10.))
                    .border_t_1()
                    .border_r_1()
                    .border_color(glyph),
            )
            .child(square().left(px(1.)).top(px(3.)))
        } else {
            icon.child(square().left(px(2.)).top(px(2.)))
        };
        bar = bar.child(
            div()
                .id("window-maximize")
                .aria_label(if window.is_maximized() {
                    "Restore"
                } else {
                    "Maximize"
                })
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(CONTROL))
                .h_full()
                .cursor_pointer()
                .hover(|s| s.bg(g::white(fill::BUTTON)))
                .child(icon)
                .on_click(|_, window, _| window.zoom_window()),
        );
    }

    // Close is the app's own on Wayland: the compositor leaves it to the buffer, so the button
    // runs the app's quit flow (the confirmation when a server still hosts) rather than dropping
    // the window.
    Some(
        bar.child(
            div()
                .id("window-close")
                .aria_label("Close")
                .group("window-close")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(CONTROL))
                .h_full()
                .cursor_pointer()
                .hover(|s| s.bg(g::danger()))
                .child(
                    g::icon("cancel-01", 14., glyph)
                        .group_hover("window-close", |s| s.text_color(g::page())),
                )
                .on_click(on_close),
        ),
    )
}

/// The edges that resize the window, when the frame does not draw them. Tiled edges (a maximized
/// or snapped window) have no handle, so dragging there does not fight the compositor.
pub fn resize_handles(window: &Window) -> Option<Div> {
    if !cfg!(target_os = "linux") || !drawn(window) || window.is_maximized() {
        return None;
    }
    let Decorations::Client { tiling } = window.window_decorations() else {
        return None;
    };
    let handle = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div().id(id).absolute().cursor(cursor).on_mouse_down(
            MouseButton::Left,
            move |_, window, _| {
                window.start_window_resize(edge);
            },
        )
    };
    let mut layer = div().absolute().size_full();
    if !tiling.left {
        layer = layer.child(
            handle("resize-left", ResizeEdge::Left, CursorStyle::ResizeLeft)
                .left_0()
                .top(px(CORNER))
                .bottom(px(CORNER))
                .w(px(EDGE)),
        );
    }
    if !tiling.right {
        layer = layer.child(
            handle("resize-right", ResizeEdge::Right, CursorStyle::ResizeRight)
                .right_0()
                .top(px(CORNER))
                .bottom(px(CORNER))
                .w(px(EDGE)),
        );
    }
    if !tiling.bottom {
        layer = layer.child(
            handle("resize-bottom", ResizeEdge::Bottom, CursorStyle::ResizeDown)
                .bottom_0()
                .left(px(CORNER))
                .right(px(CORNER))
                .h(px(EDGE)),
        );
    }
    if !tiling.top {
        layer = layer.child(
            handle("resize-top", ResizeEdge::Top, CursorStyle::ResizeUp)
                .top_0()
                .left(px(CORNER))
                .right(px(CORNER))
                .h(px(EDGE)),
        );
    }
    if !tiling.top && !tiling.left {
        layer = layer.child(
            handle(
                "resize-top-left",
                ResizeEdge::TopLeft,
                CursorStyle::ResizeUpLeftDownRight,
            )
            .left_0()
            .top_0()
            .size(px(CORNER)),
        );
    }
    if !tiling.top && !tiling.right {
        layer = layer.child(
            handle(
                "resize-top-right",
                ResizeEdge::TopRight,
                CursorStyle::ResizeUpRightDownLeft,
            )
            .right_0()
            .top_0()
            .size(px(CORNER)),
        );
    }
    if !tiling.bottom && !tiling.left {
        layer = layer.child(
            handle(
                "resize-bottom-left",
                ResizeEdge::BottomLeft,
                CursorStyle::ResizeUpRightDownLeft,
            )
            .left_0()
            .bottom_0()
            .size(px(CORNER)),
        );
    }
    if !tiling.bottom && !tiling.right {
        layer = layer.child(
            handle(
                "resize-bottom-right",
                ResizeEdge::BottomRight,
                CursorStyle::ResizeUpLeftDownRight,
            )
            .right_0()
            .bottom_0()
            .size(px(CORNER)),
        );
    }
    Some(layer)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{Context, Modifiers, Render, TestAppContext, div, point, px};

    use super::*;

    struct Harness {
        closed: Rc<Cell<u32>>,
    }

    impl Render for Harness {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                render(
                    window,
                    cx.listener(|this, _, _, _| {
                        this.closed.set(this.closed.get() + 1);
                    }),
                )
                .expect("preview chrome is drawn"),
            )
        }
    }

    /// Regression: on Linux the app-drawn close button dispatched the `Quit` action through
    /// `App::dispatch_action`, which needs an active window. A click that arrives before the
    /// compositor reports keyboard focus therefore did nothing. The button now invokes the quit
    /// flow directly; this test window is deliberately left inactive, like that click.
    #[gpui::test]
    async fn the_close_button_runs_the_quit_flow_without_an_active_window(cx: &mut TestAppContext) {
        set_preview(true);
        let closed = Rc::new(Cell::new(0));
        let (_, cx) = cx.add_window_view({
            let closed = closed.clone();
            move |_, _| Harness { closed }
        });
        let size = cx.update(|window, _| window.viewport_size());
        let no_active_window = cx.update(|_, app| app.active_window().is_none());
        assert!(
            no_active_window,
            "the test window must stay inactive to reproduce the Linux click"
        );

        cx.simulate_click(
            point(px(f32::from(size.width) - 23.), px(16.)),
            Modifiers::none(),
        );
        assert_eq!(
            closed.get(),
            1,
            "the drawn close button must run the quit flow"
        );
    }
}
