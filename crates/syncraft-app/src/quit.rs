//! Quitting: Cmd+Q on macOS and the window's close button everywhere ask first when a server is
//! still hosting, stop it gracefully, and only then leave. The confirmation is the only modal in
//! the glass look: a scrim, the world the server serves, and Back or Quit. The module owns the
//! quit command, the close hook every platform calls, and the shutdown that runs before
//! `App::quit`.

use std::time::Duration;

use gpui::{App, Context, Div, Entity, FontWeight, Window, div, prelude::*, px};

use crate::glass::{self as g, ink, radius};
use crate::state::{Msg, SyncraftApp};

#[cfg(target_os = "macos")]
use gpui::{KeyBinding, Menu, MenuItem};

/// The app's Quit command: the macOS menu's `Quit Syncraft` (⌘Q), and what the window's own close
/// button dispatches.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = syncraft, no_json)]
pub struct Quit;

/// How long quitting waits for the servers to save and stop before leaving anyway.
const SHUTDOWN: Duration = Duration::from_secs(90);

/// Install the app-level half of quitting: the macOS menu and ⌘Q, and the listener that runs the
/// flow. The window's own close hook is [`SyncraftApp::install_close_hook`].
pub fn install(cx: &mut App, app: &Entity<SyncraftApp>) {
    #[cfg(target_os = "macos")]
    {
        cx.bind_keys([KeyBinding::new("cmd-q", Quit, None)]);
        cx.set_menus([Menu::new("Syncraft").items([MenuItem::action("Quit Syncraft", Quit)])]);
    }
    let app = app.downgrade();
    cx.on_action(move |_: &Quit, cx: &mut App| {
        if let Some(app) = app.upgrade() {
            app.update(cx, |app, _| app.request_quit());
        }
    });
}

impl SyncraftApp {
    /// Own the platform's window close: refuse it, and let the quit flow decide between the
    /// confirmation and leaving. Every platform calls this for the window manager's own close
    /// (⌘W, Alt+F4, the red traffic light). The app-drawn Linux title bar calls `request_quit`
    /// directly from its close button instead.
    pub fn install_close_hook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.entity().downgrade();
        window.on_window_should_close(cx, move |_window, cx| {
            let Some(app) = app.upgrade() else {
                return true;
            };
            // Keep the window: the app leaves through the quit flow, not through this close, and
            // once the shutdown has started the window stays up until it finishes.
            app.update(cx, |app, _| app.request_quit());
            false
        });
    }

    /// Ask to quit: when a server is still hosting, this opens the confirmation instead of
    /// leaving; otherwise the shutdown starts at once. The core is asked, not the last polled
    /// world list, so a server started moments ago still counts.
    pub fn request_quit(&mut self) {
        if self.quitting || self.quit_open || self.quit_checking {
            return;
        }
        self.quit_checking = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let hosted = core.hosted_worlds().await;
            let _ = tx.send(Msg::QuitHosted(hosted));
        });
    }

    /// Stop the servers and the bridges, then quit. The confirmation stays up while this runs, so
    /// a slow save is visible instead of looking like a hang.
    pub fn begin_quit(&mut self, cx: &mut Context<Self>) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        let core = self.core.clone();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            // A server that will not stop must not strand the app: leave after the timeout.
            let _ = tokio::time::timeout(SHUTDOWN, core.shutdown()).await;
            let _ = tx.send(Msg::QuitReady);
        });
        cx.notify();
    }

    /// The confirmation's Back: leave the app running and the server hosting.
    pub fn cancel_quit(&mut self, cx: &mut Context<Self>) {
        self.quit_open = false;
        self.quit_worlds.clear();
        cx.notify();
    }

    /// The confirmation, over the whole window: the world whose server will end, then Back and
    /// Quit. While the shutdown runs, the buttons are gone and the notice says what it is doing.
    pub fn quit_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.quit_open {
            return None;
        }
        let names = english_list(&self.quit_worlds);
        let body = if self.quitting && self.quit_worlds.len() > 1 {
            "Saving the worlds and stopping the servers…".to_string()
        } else if self.quitting {
            "Saving the world and stopping the server…".to_string()
        } else if names.is_empty() {
            "Quitting ends the server Syncraft is hosting.".to_string()
        } else if self.quit_worlds.len() > 1 {
            format!(
                "Quitting ends the servers hosting {names}. Syncraft saves each world and pushes it to GitHub first; players are disconnected."
            )
        } else {
            format!(
                "Quitting ends the server hosting {names}. Syncraft saves the world and pushes it to GitHub first; players are disconnected."
            )
        };
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.45))
                .child(
                    g::dialog_plate(radius::MODAL)
                        .w(px(460.))
                        .max_w_full()
                        .p(px(28.))
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .font_family(g::DISPLAY_FONT)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(26.))
                                .line_height(px(33.))
                                .text_color(g::white(ink::FULL))
                                .child("Quit Syncraft?"),
                        )
                        .child(
                            g::text(14., FontWeight::NORMAL, ink::BODY)
                                .line_height(px(21.))
                                .child(body),
                        )
                        .when(!self.quitting, |card| {
                            card.child(
                                div()
                                    .mt(px(8.))
                                    .flex()
                                    .justify_end()
                                    .gap(px(8.))
                                    .child(g::button("quit-back", "Back", g::Kind::Ghost).on_click(
                                        cx.listener(|this, _, _, cx| this.cancel_quit(cx)),
                                    ))
                                    .child(
                                        g::button("quit-confirm", "Quit", g::Kind::Primary)
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.begin_quit(cx)),
                                            ),
                                    ),
                            )
                        }),
                ),
        )
    }
}

/// `A`, `A and B`, `A, B and C`: the worlds in the confirmation's sentence.
fn english_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        _ => {
            let (last, rest) = items.split_last().expect("a list with three or more items");
            format!("{} and {last}", rest.join(", "))
        }
    }
}
