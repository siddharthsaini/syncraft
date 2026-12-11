//! Quitting: Cmd+Q on macOS, Ctrl+Q on Windows and Linux, and the tray's Quit item ask first
//! when a server is still hosting, stop it gracefully, and only then leave. Closing the window is
//! not quitting any more: it drops the GPUI window and leaves the menu bar service
//! ([`crate::menubar`]) hosting in the background. Force quitting the process ends both, because
//! they are one process.
//!
//! The confirmation is the only modal in the glass look: a scrim, the world the server serves,
//! and Back or Quit. The module owns the quit command, the close hook every platform calls, and
//! the shutdown that runs before `App::quit`.

use std::time::Duration;

use gpui::{App, Context, Div, FontWeight, KeyBinding, Window, div, prelude::*, px};

use crate::glass::{self as g, ink, radius};
use crate::state::{Msg, QuitIntent, SyncraftApp};

#[cfg(target_os = "macos")]
use gpui::{Menu, MenuItem};

/// The app's Quit command: the macOS menu's `Quit Syncraft` (⌘Q) and Ctrl+Q on the other
/// platforms.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = syncraft, no_json)]
pub struct Quit;

/// How long quitting waits for the servers to save and stop before leaving anyway.
const SHUTDOWN: Duration = Duration::from_secs(90);

/// Install the app-level quit paths. The listeners are global, not attached to a window, because
/// the window can be closed and reopened while the process keeps running.
pub fn install(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
    #[cfg(target_os = "macos")]
    {
        cx.set_menus([Menu::new("Syncraft").items([MenuItem::action("Quit Syncraft", Quit)])]);
    }
    cx.on_action(move |_: &Quit, cx: &mut App| request(cx));

    // A platform-level quit that bypasses our action (for example macOS's own terminate path)
    // still gets the graceful shutdown before the process ends. The explicit flows already stop
    // the servers first, so this is a no-op there.
    let subscription = cx.on_app_quit(|cx| {
        let (done_tx, done_rx) = tokio::sync::oneshot::channel();
        if let Some(controller) = crate::menubar::controller(cx) {
            let shared = controller.shared();
            let core = shared.core().clone();
            shared.runtime().spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(90), core.shutdown()).await;
                let _ = done_tx.send(());
            });
        } else {
            let _ = done_tx.send(());
        }
        async move {
            let _ = done_rx.await;
        }
    });
    subscription.detach();
}

/// The Quit action, the tray's Quit entry and any platform quit request all come here. With a
/// window open the normal confirmation runs; with only the menu bar left, stop the servers and
/// leave directly because there is no surface to ask on.
pub fn request(cx: &mut App) {
    if let Some(handle) = cx.windows().first().copied()
        && let Some(handle) = handle.downcast::<SyncraftApp>()
        && handle.update(cx, |app, _, _| app.request_quit()).is_ok()
    {
        return;
    }
    if let Some(controller) = crate::menubar::controller(cx) {
        controller.quit_now(cx);
    } else {
        cx.quit();
    }
}

impl SyncraftApp {
    /// Own the platform's window close. With a menu bar service available the window is removed
    /// and the process keeps hosting; without one (or while the tray is unavailable) the old quit
    /// flow runs so closing never strands an invisible process. Every platform calls this for the
    /// window manager's own close (⌘W, Alt+F4, the red traffic light); the app-drawn Linux title
    /// bar calls [`Self::close_or_quit`] from its close button.
    pub fn install_close_hook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(app) = app.upgrade() else {
                return true;
            };
            if app.update(cx, |app, cx| app.close_or_quit(window, cx)) {
                return true;
            }
            app.update(cx, |app, _| app.request_quit());
            false
        });
    }

    /// The close-button path shared by the native close hook and the Linux title bar. Returns
    /// `true` when the window should close into the menu bar.
    pub fn close_or_quit(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.quitting {
            window.remove_window();
            return true;
        }
        let Some(controller) = crate::menubar::controller(cx) else {
            return false;
        };
        if !controller.available() {
            return false;
        }
        controller.window_closed(cx);
        window.remove_window();
        true
    }

    /// Ask to quit: when a server is still hosting, this opens the confirmation instead of
    /// leaving; otherwise the shutdown starts at once. The core is asked, not the last polled
    /// world list, so a server started moments ago still counts.
    pub fn request_quit(&mut self) {
        if self.quitting || self.quit_open || self.quit_checking {
            return;
        }
        self.quit_intent = QuitIntent::Quit;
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
        self.quit_intent = QuitIntent::Quit;
        cx.notify();
    }

    /// The confirmation, over the whole window: the world whose server will end, then Back and
    /// Quit. While the shutdown runs, the buttons are gone and the notice says what it is doing.
    pub fn quit_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.quit_open {
            return None;
        }
        let names = english_list(&self.quit_worlds);
        let updating = self.quit_intent == QuitIntent::ApplyUpdate;
        let body = if self.quitting && self.quit_worlds.len() > 1 {
            if updating {
                "Saving the worlds and restarting Syncraft…".to_string()
            } else {
                "Saving the worlds and stopping the servers…".to_string()
            }
        } else if self.quitting {
            if updating {
                "Saving the world and restarting Syncraft…".to_string()
            } else {
                "Saving the world and stopping the server…".to_string()
            }
        } else if names.is_empty() {
            if updating {
                "Restarting Syncraft installs the new version. It starts again in a moment."
                    .to_string()
            } else {
                "Quitting ends the server Syncraft is hosting.".to_string()
            }
        } else if self.quit_worlds.len() > 1 {
            if updating {
                format!(
                    "Updating ends the servers hosting {names}. Syncraft saves each world and pushes it to GitHub first; players are disconnected, then Syncraft restarts in the new version."
                )
            } else {
                format!(
                    "Quitting ends the servers hosting {names}. Syncraft saves each world and pushes it to GitHub first; players are disconnected."
                )
            }
        } else if updating {
            format!(
                "Updating ends the server hosting {names}. Syncraft saves the world and pushes it to GitHub first; players are disconnected, then Syncraft restarts in the new version."
            )
        } else {
            format!(
                "Quitting ends the server hosting {names}. Syncraft saves the world and pushes it to GitHub first; players are disconnected."
            )
        };
        let title = if updating {
            "Restart to update?"
        } else {
            "Quit Syncraft?"
        };
        let confirm = if updating { "Update now" } else { "Quit" };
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
                                .child(title),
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
                                        g::button("quit-confirm", confirm, g::Kind::Primary)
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
