//! Syncraft's pages in the glass look, inspired by Horizon Offline Launcher (MIT): the same
//! plates, type, radii, spacing and motion, over Syncraft's own worlds, servers and GitHub
//! account. The sunset scene is deliberately not drawn; the page is the flat colour under it.

use gpui::{
    AnimationExt, AnyElement, ClipboardItem, Context, Div, ElementId, FontWeight, Hsla,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, Render, SharedString,
    Stateful, Window, canvas, div, img, prelude::*, px,
};
use std::hash::{Hash, Hasher};

use syncraft_core::config::{Accent, DEFAULT_SERVER_PORT, ThemeMode};
use syncraft_core::models::{LockFile, ServerPhase, WorldState};
use syncraft_core::update::UpdateState;

use crate::assets::LOGO_MAIN;
use crate::frame::{CONTENT_INSET, world_tile};
use crate::glass::{self as g, Tone, fill, ink, radius};
use crate::state::{GlassSlider, HostAction, NewWorldMode, Screen, SyncraftApp, UiError, WorldTab};
use crate::theme::Theme;
use crate::window_blur;

fn member_count(world: &WorldState) -> usize {
    world.config.members.len()
}

/// Live countdown for a device code; repainted once a second by the login clocks.
fn code_countdown(expires_at: Option<std::time::Instant>) -> Option<String> {
    let at = expires_at?;
    let left = at.saturating_duration_since(std::time::Instant::now());
    if left.is_zero() {
        Some("Code expired — generating a new one…".to_string())
    } else {
        let secs = left.as_secs();
        Some(format!("Code expires in {:02}:{:02}", secs / 60, secs % 60))
    }
}

fn logo(size: f32) -> impl IntoElement {
    img(LOGO_MAIN)
        .w(px(size))
        .h(px(size))
        .flex_none()
        .object_fit(ObjectFit::Contain)
}

/// The design's card (`hzl-glass rounded-[20px] p-2`): a plate with 8 px around its rows.
fn panel_card() -> Div {
    g::plate(radius::PANEL).flex().flex_col().p(px(8.))
}

/// An inner tile (the design's `AboutTile`: `rounded-[14px] bg-white/[0.045] p-5`).
fn tile() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .rounded(px(radius::LARGE))
        .bg(g::white(0.045))
        .p(px(20.))
}

/// A small glass badge: the design's state dot and a 13 px line.
fn status_badge(tone: Tone, label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(g::dot(tone))
        .child(g::text(13., FontWeight::NORMAL, ink::BODY).child(label.into()))
}

/// The design's big action (`Play`, 56 px, round at 14): the accent face, or a quiet fill.
fn big_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: &'static str,
    primary: bool,
) -> Stateful<Div> {
    let look = g::look();
    let (bg, fg) = if primary {
        (g::color(look.accent), g::color(look.on_accent))
    } else {
        (g::white(0.14), g::white(ink::FULL))
    };
    let id: SharedString = id.into();
    let d = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .h(px(56.))
        .px(px(24.))
        .rounded(px(radius::LARGE))
        .bg(bg)
        .cursor_pointer()
        .font_family(g::FONT)
        .text_size(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(g::icon(icon, 20., fg))
        .child(label.into());
    g::keyboard(if primary {
        d.hover(|s| s.opacity(0.92))
    } else {
        d.hover(|s| s.bg(g::white(0.18)))
    })
}

/// A big action that is working: the same 56 px shape, a spinner where its icon was, and no
/// click handler, so the job has to finish before it can be pressed again.
fn loading_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    primary: bool,
) -> Div {
    let id: SharedString = id.into();
    let look = g::look();
    let (bg, fg) = if primary {
        (g::color(look.accent), g::color(look.on_accent))
    } else {
        (g::white(0.14), g::white(ink::FULL))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .h(px(56.))
        .px(px(24.))
        .rounded(px(radius::LARGE))
        .bg(bg)
        .opacity(0.9)
        .cursor_default()
        .font_family(g::FONT)
        .text_size(px(18.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(g::spinner(format!("{id}-spinner"), 18., fg))
        .child(label.into())
}

/// A compact primary action that is working: the Create button grows a spinner and stops taking
/// clicks until the operation reports back.
fn loading_button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Div {
    let id: SharedString = id.into();
    let look = g::look();
    let fg = g::color(look.on_accent);
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(40.))
        .px(px(16.))
        .rounded(px(radius::CONTROL))
        .bg(g::color(look.accent))
        .opacity(0.9)
        .cursor_default()
        .font_family(g::FONT)
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(g::spinner(format!("{id}-spinner"), 16., fg))
        .child(label.into())
}

/// The design's destructive row: red text on a red 12 % hover.
fn danger_button(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let id: SharedString = id.into();
    g::keyboard(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(36.))
            .px(px(14.))
            .rounded(px(radius::CONTROL))
            .cursor_pointer()
            .font_family(g::FONT)
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(g::danger())
            .hover(|s| s.bg(g::alpha(g::DANGER_HOVER, 0.12)))
            .child(label.into()),
    )
}

/// A notice (the design's: a plate, a 6 px dot leading the title, 16–24 px around).
fn notice(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    tone: Tone,
    actions: Option<AnyElement>,
) -> Div {
    g::plate(radius::ROW)
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(16.))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(div().mt(px(7.)).flex_none().child(g::dot(tone)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(4.))
                        .child(
                            g::text(14., FontWeight::SEMIBOLD, ink::FULL)
                                .line_height(px(21.))
                                .child(title.into()),
                        )
                        .child(
                            g::text(13., FontWeight::NORMAL, ink::NOTE)
                                .line_height(px(19.5))
                                .child(detail.into()),
                        ),
                ),
        )
        .children(actions.map(|a| div().flex().items_center().gap(px(8.)).pl(px(17.)).child(a)))
}

/// A field wrapped to the design's 560 px measure.
fn field_width(input: impl IntoElement, width: f32) -> Div {
    div().w_full().max_w(px(width)).child(input)
}

fn last_checked_label(raw: Option<&str>) -> String {
    let Some(raw) = raw else {
        return "never checked".to_string();
    };
    match chrono::DateTime::parse_from_rfc3339(raw) {
        Ok(at) => format!(
            "last checked {}",
            at.with_timezone(&chrono::Local).format("%-d %b %Y, %H:%M")
        ),
        Err(_) => "last checked unknown".to_string(),
    }
}

pub(crate) fn update_status_text(update: &syncraft_core::update::UpdateView) -> String {
    if let Some(version) = &update.available
        && update.has_update()
    {
        format!("v{version} is available.")
    } else if update.state == UpdateState::Checking {
        "Checking for updates…".to_string()
    } else if update.state == UpdateState::Failed {
        "The last check failed; Syncraft will try again later.".to_string()
    } else if let Some(version) = &update.skipped {
        format!("v{version} was skipped.")
    } else if update.last_checked.is_some() {
        "Already on the latest release.".to_string()
    } else {
        "Not checked yet.".to_string()
    }
}

fn plural_suffix(n: u32) -> &'static str {
    if n == 1 { "" } else { "s" }
}
/// One-line info bubble: the destructive warning in the design's amber, or a quiet note.
struct Tip {
    text: String,
    warn: bool,
    width: f32,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        g::float(radius::CONTROL)
            .w(px(self.width))
            .p(px(12.))
            .child(
                g::text(12.5, FontWeight::NORMAL, 0.95)
                    .line_height(px(19.))
                    .text_color(if self.warn { g::warn() } else { g::white(0.75) })
                    .child(self.text.clone()),
            )
    }
}

/// A primary New World choice: the large card at the top of the page.
fn choice_card(
    id: &'static str,
    icon: &'static str,
    title: &'static str,
    note: &'static str,
    active: bool,
    disabled: bool,
) -> Stateful<Div> {
    let accent = g::color(g::look().accent_soft);
    let card = div()
        .id(id)
        .flex()
        .flex_1()
        .min_w(px(280.))
        .flex_col()
        .gap(px(12.))
        .p(px(20.))
        .rounded(px(radius::LARGE))
        .bg(g::white(if active { 0.10 } else { 0.045 }))
        .border_1()
        .border_color(if active {
            accent.opacity(0.55)
        } else {
            g::white(0.06)
        })
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(g::white(if active { 0.12 } else { 0.07 })))
        })
        .when(disabled, |d| d.opacity(0.55))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(g::icon(
                    icon,
                    20.,
                    if active { accent } else { g::white(ink::BODY) },
                ))
                .child(
                    g::text(
                        18.,
                        FontWeight::SEMIBOLD,
                        if active { ink::FULL } else { ink::STRONG },
                    )
                    .child(title),
                ),
        )
        .child(
            g::text(13.5, FontWeight::NORMAL, ink::QUIET)
                .line_height(px(20.))
                .child(note),
        )
        .when(active, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(g::icon("tick-02", 14., accent))
                    .child(g::text(12., FontWeight::MEDIUM, ink::BODY).child("Selected")),
            )
        });
    if disabled { card } else { g::keyboard(card) }
}

/// The two smaller choices under "Add existing".
fn sub_choice_card(
    id: &'static str,
    icon: &'static str,
    title: &'static str,
    note: &'static str,
    active: bool,
    disabled: bool,
) -> Stateful<Div> {
    let accent = g::color(g::look().accent_soft);
    let card = div()
        .id(id)
        .flex()
        .flex_1()
        .min_w(px(260.))
        .items_center()
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(radius::LARGE))
        .bg(g::white(if active { 0.09 } else { 0.035 }))
        .border_1()
        .border_color(if active {
            accent.opacity(0.45)
        } else {
            g::white(0.06)
        })
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(g::white(if active { 0.11 } else { 0.06 })))
        })
        .when(disabled, |d| d.opacity(0.55))
        .child(g::icon(
            icon,
            18.,
            if active { accent } else { g::white(ink::BODY) },
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(g::text(14., FontWeight::MEDIUM, ink::FULL).child(title))
                .child(g::text(12.5, FontWeight::NORMAL, ink::QUIET).child(note)),
        );
    if disabled { card } else { g::keyboard(card) }
}

impl SyncraftApp {
    fn refresh_theme(&mut self, window: &Window, cx: &mut Context<Self>) {
        let theme = Theme::for_prefs(
            self.theme_mode,
            window.appearance(),
            self.config.accent,
            self.config.theme_preset,
            self.config.font,
        );
        self.theme = theme;
        cx.set_global(theme);
    }

    fn page(&mut self, cx: &mut Context<Self>) -> Stateful<Div> {
        let content = match self.screen {
            Screen::Login => self.login_page(cx),
            Screen::Home => self.home_page(cx),
            Screen::NewWorld => self.new_world_page(cx),
            Screen::World => self.world_page(cx),
            Screen::Requests => self.requests_page(cx),
            Screen::Settings => self.settings_page(cx),
        };
        let page_key = format!("page-{:?}-{:?}", self.screen, self.selected);
        let progress = self.progress_card();
        // Creation and rename show their progress inline next to the action, where the user is
        // already looking.
        let inline_progress = (self.screen == Screen::NewWorld && self.creating)
            || (self.screen == Screen::World
                && self.tab == WorldTab::Settings
                && (self.renaming || self.changing_version));
        // A forced update shows its progress inside the blocking modal; the page's card would
        // duplicate the same row underneath the scrim.
        let has_progress = !self.progress.is_empty() && !inline_progress && !self.update.forced;
        // The console is a terminal: it fills the page and only its log scrolls, instead of
        // pushing the command line below the window and scrolling the whole page.
        let console = self.screen == Screen::World && self.tab == WorldTab::Console;
        div()
            .id("main-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .mt(px(CONTENT_INSET))
            // The console fills the page instead of scrolling it: without a scroll container the
            // height is definite, so the log can take the room the header leaves.
            .when(!console, |d| d.overflow_y_scroll())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .px(px(32.))
                    .pb(px(if console { 24. } else { 48. }))
                    .gap(px(18.))
                    .when(console, |d| d.flex_1().min_h_0())
                    .when(self.update_banner_visible(), |d| {
                        d.child(self.update_banner(cx))
                    })
                    .when(has_progress, |d| d.child(progress))
                    .child(content.with_animation(
                        ElementId::Name(page_key.into()),
                        g::eased(g::POP),
                        |d, p| d.relative().opacity(p).top(px(g::POP_RISE * (1. - p))),
                    )),
            )
    }

    /// The dismissible status updates (`set_error`/`set_notice`) and the busy line: floating
    /// cards at the page's bottom-right, above the content, instead of pushing the page down.
    fn status_overlay(&self, cx: &mut Context<Self>, wide: bool) -> Option<Div> {
        let mut cards = Vec::new();
        if let Some(error) = self.error.clone() {
            cards.push(self.status_card(error, false, cx));
        }
        if let Some(notice) = self.notice.clone() {
            cards.push(self.status_card(
                UiError {
                    message: notice,
                    action: None,
                },
                true,
                cx,
            ));
        }
        if !wide
            && !self.busy_hidden
            && let Some(busy) = self.busy.clone()
        {
            let close = g::icon_button(
                "dismiss-busy",
                "cancel-01",
                28.,
                14.,
                radius::CONTROL,
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.busy_hidden = true;
                cx.notify();
            }));
            cards.push(busy_card(busy, close));
        }
        if cards.is_empty() {
            return None;
        }
        Some(
            div()
                .absolute()
                .bottom(px(16.))
                .right(px(16.))
                .w(px(440.))
                .max_w_full()
                .flex()
                .flex_col()
                .gap(px(10.))
                .children(cards),
        )
    }

    fn status_card(&self, alert: UiError, success: bool, cx: &mut Context<Self>) -> AnyElement {
        let dot = if success { g::live() } else { g::danger() };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        alert.message.hash(&mut hasher);
        success.hash(&mut hasher);
        let key = hasher.finish() as usize;
        g::float(radius::ROW)
            .w_full()
            .p(px(16.))
            .flex()
            .items_start()
            .gap(px(10.))
            .child(
                div()
                    .mt(px(7.))
                    .flex_none()
                    .child(div().size(px(6.)).rounded_full().bg(dot)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        g::text(14., FontWeight::SEMIBOLD, ink::FULL)
                            .line_height(px(21.))
                            .child(alert.message),
                    )
                    .children(alert.action.map(g::card_note)),
            )
            .child(
                g::icon_button(
                    "dismiss-status",
                    "cancel-01",
                    30.,
                    15.,
                    radius::CONTROL,
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.clear_error();
                    cx.notify();
                })),
            )
            .with_animation(
                ElementId::named_usize("status", key),
                g::eased(g::POP),
                |d, p| d.relative().opacity(p).top(px(g::POP_RISE * (1. - p))),
            )
            .into_any_element()
    }

    pub(crate) fn progress_rows(&self) -> Div {
        let mut col = div().flex().flex_col().gap(px(14.));
        for item in &self.progress {
            let pct = item.pct.unwrap_or(0.0).clamp(0.0, 1.0);
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                g::text(13., FontWeight::NORMAL, ink::BODY)
                                    .child(item.task.clone()),
                            )
                            .child(
                                g::text(12., FontWeight::NORMAL, ink::FAINT)
                                    .font_family(g::MONO)
                                    .child(format!("{}%", (pct * 100.0) as u32)),
                            ),
                    )
                    .child(g::bar(pct, g::look().accent_soft))
                    .children(item.detail.clone().map(|detail| {
                        g::text(12.5, FontWeight::NORMAL, ink::NOTE)
                            .line_height(px(18.))
                            .child(detail)
                    })),
            );
        }
        col
    }

    fn progress_card(&self) -> Div {
        panel_card().p(px(16.)).child(self.progress_rows())
    }

    /// The OPTIONAL update: a dismissible banner above the page content. "Later" only hides it
    /// for this session; "Skip this version" is stored by the core.
    fn update_banner(&mut self, cx: &mut Context<Self>) -> Div {
        let view = self.update.clone();
        let version = view.available.clone().unwrap_or_default();
        let staged = view.state == UpdateState::Staged;
        let title = if staged {
            format!("Syncraft {version} is ready to install")
        } else {
            format!("Syncraft {version} is available")
        };
        let detail = if self.update_notes_open {
            view.notes.clone().unwrap_or_default()
        } else if view.can_self_update() {
            format!(
                "You are on {}. Update now to get the latest fixes; you can keep playing for now.",
                view.current
            )
        } else {
            view.notes
                .clone()
                .unwrap_or_else(|| format!("Syncraft {version} is available on the release page."))
        };
        let downloading = view.state == UpdateState::Downloading;
        let applying = view.state == UpdateState::Applying;
        let mut actions = div().flex().items_center().gap(px(8.)).flex_wrap();
        if view.can_self_update() {
            let primary = if downloading {
                loading_button("update-now", "Downloading…").into_any_element()
            } else if applying {
                loading_button("update-now", "Restarting…").into_any_element()
            } else {
                g::button(
                    "update-now",
                    if staged {
                        "Restart and update"
                    } else {
                        "Update now"
                    },
                    g::Kind::Primary,
                )
                .on_click(cx.listener(|this, _, _, cx| this.start_update(cx)))
                .into_any_element()
            };
            actions = actions.child(primary);
        } else {
            let url = view.release_url().to_string();
            actions = actions.child(
                g::button("update-release", "Open release page", g::Kind::Secondary)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        actions = actions.child(
            g::button("update-later", "Later", g::Kind::Ghost)
                .on_click(cx.listener(|this, _, _, cx| this.defer_update(cx))),
        );
        if !downloading && !applying {
            actions = actions.child(
                g::button("update-skip", "Skip this version", g::Kind::Ghost)
                    .on_click(cx.listener(|this, _, _, cx| this.skip_update(cx))),
            );
        }
        actions = actions.child(
            g::button(
                "update-notes",
                if self.update_notes_open {
                    "Hide notes"
                } else {
                    "What's new"
                },
                g::Kind::Ghost,
            )
            .on_click(cx.listener(|this, _, _, cx| this.toggle_update_notes(cx))),
        );
        notice(
            title,
            detail,
            Tone::Accent(g::look().accent_soft),
            Some(actions.into_any_element()),
        )
    }

    /// The FORCED update: a modal that blocks the app until the update is applied, on every
    /// screen including Login. Only Update now and Quit are offered while it can self-update;
    /// an install that cannot replace itself gets Retry / Open release page / Quit instead.
    /// Appended before `quit_dialog` so the quit confirmation stays on top.
    pub fn update_dialog(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.update.forced || self.quitting || self.quit_open {
            return None;
        }
        let view = self.update.clone();
        let version = view.available.clone().unwrap_or_default();
        let downloading = view.state == UpdateState::Downloading;
        let checking = view.state == UpdateState::Checking;
        let staged = view.state == UpdateState::Staged;
        let can = view.can_self_update();
        let title = if staged {
            "Restart to update"
        } else if downloading {
            "Updating Syncraft"
        } else {
            "Update required"
        };
        let view_error = view
            .error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let error_detail: Option<(&str, Option<&str>)> = if downloading || checking {
            None
        } else if let Some(msg) = view_error {
            let action = self
                .error
                .as_ref()
                .filter(|e| e.message.trim() == msg)
                .and_then(|e| e.action.as_deref());
            Some((msg, action))
        } else {
            self.error
                .as_ref()
                .map(|e| (e.message.as_str(), e.action.as_deref()))
        };
        let body = if staged {
            format!(
                "Syncraft {version} is downloaded and verified. Syncraft restarts in the new version; {} is the last version that works with your worlds.",
                view.current
            )
        } else if downloading {
            "Downloading and verifying the new version. Hosting keeps running until the update is ready; Syncraft then saves the world and restarts.".to_string()
        } else if checking {
            "Checking for the new version…".to_string()
        } else if can {
            format!(
                "Syncraft {version} must be installed to keep playing with friends. This update cannot be skipped."
            )
        } else if view.install_kind.self_updatable() {
            if error_detail.is_some() {
                format!(
                    "Syncraft {version} must be installed to keep playing with friends. Retry the check, or open the release page."
                )
            } else {
                // Offline with a cached below-minimum state: this copy *can* update, it just has
                // not reached GitHub yet.
                format!(
                    "Syncraft {version} must be installed to keep playing with friends. Syncraft could not reach GitHub just now; retry when you are online, or open the release page."
                )
            }
        } else {
            format!(
                "Syncraft {version} is required, but this copy cannot replace itself. Open the release page and install it the same way you installed this one."
            )
        };
        let mut actions = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.))
            .flex_wrap();
        if !downloading && !checking {
            if staged {
                actions = actions.child(
                    g::button("update-apply", "Restart now", g::Kind::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.start_update(cx))),
                );
            } else if can {
                actions = actions.child(
                    g::button("update-now", "Update now", g::Kind::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.start_update(cx))),
                );
            } else {
                actions = actions
                    .child(
                        g::button("update-retry", "Retry", g::Kind::Secondary)
                            .on_click(cx.listener(|this, _, _, _| this.check_update())),
                    )
                    .child({
                        let url = view.release_url().to_string();
                        g::button("update-release", "Open release page", g::Kind::Secondary)
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    });
            }
        }
        actions = actions.child(
            g::button("update-quit", "Quit", g::Kind::Ghost)
                .on_click(cx.listener(|this, _, _, _| this.request_quit())),
        );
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
                .bg(gpui::black().opacity(0.55))
                .child(
                    g::dialog_plate(radius::MODAL)
                        .w(px(500.))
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
                        .children(error_detail.map(|(message, action)| {
                            g::plate(radius::ROW)
                                .p(px(14.))
                                .flex()
                                .items_start()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .mt(px(7.))
                                        .flex_none()
                                        .child(div().size(px(6.)).rounded_full().bg(g::danger())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w_0()
                                        .gap(px(3.))
                                        .child(
                                            g::text(13., FontWeight::SEMIBOLD, ink::FULL)
                                                .line_height(px(19.5))
                                                .child(message.to_string()),
                                        )
                                        .children(action.map(|a| {
                                            g::text(12.5, FontWeight::NORMAL, ink::NOTE)
                                                .line_height(px(18.))
                                                .child(a.to_string())
                                        })),
                                )
                        }))
                        .when(downloading, |card| card.child(self.progress_rows()))
                        .child(actions),
                ),
        )
    }

    fn login_page(&mut self, cx: &mut Context<Self>) -> Div {
        let code = self
            .login
            .device_code
            .as_ref()
            .map(|d| (d.user_code.clone(), d.verification_uri.clone()));
        let waiting = self.login.waiting;
        let starting = self.login.starting;
        let countdown = code_countdown(self.login.expires_at);
        let mut card = g::dialog_plate(radius::MODAL)
            .flex()
            .flex_col()
            .w(px(520.))
            .max_w_full()
            .p(px(32.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(logo(44.))
                    .child(
                        div()
                            .font_family(g::DISPLAY_FONT)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(28.))
                            .line_height(px(35.))
                            .text_color(g::white(ink::FULL))
                            .child("Syncraft"),
                    ),
            )
            .child(
                g::text(13., FontWeight::MEDIUM, ink::QUIET)
                    .mt(px(24.))
                    .child("GitHub account"),
            )
            .child(
                div()
                    .mt(px(8.))
                    .font_family(g::DISPLAY_FONT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(28.))
                    .line_height(px(35.))
                    .text_color(g::white(ink::FULL))
                    .child(if waiting {
                        "Finish signing in"
                    } else {
                        "Your worlds, one click away"
                    }),
            )
            .child(
                div()
                    .mt(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(g::text(14., FontWeight::NORMAL, ink::BODY).child(if waiting {
                        "Your browser is open at GitHub. Enter the code below and approve Syncraft."
                    } else {
                        "Syncraft uses GitHub to create private world repositories and invite friends. No Minecraft username setup, no port forwarding."
                    })),
            );
        if let Some((user_code, url)) = code {
            card = card
                .child(
                    div()
                        .mt(px(20.))
                        .p(px(20.))
                        .rounded(px(radius::POPOVER))
                        .bg(g::white(0.045))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(4.))
                                .child(
                                    g::text(13., FontWeight::NORMAL, ink::NOTE)
                                        .child("Open github.com/login/device in your browser and enter this code:"),
                                )
                                .child(
                                    div()
                                        .font_family(g::MONO)
                                        .font_weight(FontWeight::BOLD)
                                        .text_size(px(30.))
                                        .line_height(px(38.))
                                        .text_color(g::white(ink::FULL))
                                        .child(user_code),
                                )
                                .children(countdown.map(|text| {
                                    g::text(12., FontWeight::NORMAL, ink::DIM).child(text)
                                })),
                        )
                        .child(g::quiet("copy-code", "Copy code", 36.).on_click(
                            cx.listener({
                                let text = self
                                    .login
                                    .device_code
                                    .as_ref()
                                    .map(|d| d.user_code.clone())
                                    .unwrap_or_default();
                                move |_, _, _, cx| {
                                    cx.write_to_clipboard(
                                        gpui::ClipboardItem::new_string(text.clone()),
                                    );
                                }
                            }),
                        )),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            g::button("open-github", "Open GitHub", g::Kind::Primary).on_click(
                                cx.listener(move |this, _, _, _| {
                                    this.open_url(url.clone());
                                }),
                            ),
                        )
                        .child(
                            g::button("login-refresh", "I approved", g::Kind::Ghost).on_click(
                                cx.listener(|this, _, _, _| {
                                    this.refresh_health();
                                    this.refresh_invites();
                                }),
                            ),
                        ),
                );
        } else {
            card = card.child(
                div().mt(px(20.)).child(
                    g::button("continue-github", "Continue with GitHub", g::Kind::Primary)
                        .h(px(44.))
                        .w_full()
                        .when(starting, |b| b.opacity(0.6))
                        .on_click(cx.listener(|this, _, _, _| {
                            if !this.login.starting {
                                this.start_login();
                            }
                        })),
                ),
            );
        }
        card.child(
            g::text(12., FontWeight::NORMAL, ink::FAINT)
                .mt(px(16.))
                .line_height(px(18.))
                .child("GitHub sign-in is the only Syncraft identity. Your Minecraft account signs in separately when you play."),
        )
    }

    fn home_page(&mut self, cx: &mut Context<Self>) -> Div {
        let cards = self.worlds.clone();
        let requests = self.request_count();
        let mut page = div().flex().flex_col().w_full().gap(px(0.));
        page = page.child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(16.))
                .child(g::page_head(
                    "Worlds",
                    "Private Minecraft worlds, versioned on GitHub and bridged over iroh.",
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .mb(px(28.))
                        .child(
                            g::quiet("home-requests", format!("Requests  {requests}"), 36.)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.go(Screen::Requests, cx)),
                                ),
                        )
                        .child(
                            g::button("home-new", "New world", g::Kind::Primary).on_click(
                                cx.listener(|this, _, _, cx| this.go(Screen::NewWorld, cx)),
                            ),
                        ),
                ),
        );
        let mut panel = panel_card();
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(12.))
                .pt(px(4.))
                .pb(px(8.))
                .child(
                    g::text(13., FontWeight::NORMAL, ink::NOTE).child(if cards.len() == 1 {
                        "1 world".to_string()
                    } else {
                        format!("{} worlds", cards.len())
                    }),
                )
                .child(
                    g::text(12., FontWeight::NORMAL, ink::DIM)
                        .font_family(g::MONO)
                        .child(if self.busy.is_some() {
                            "SYNCING"
                        } else {
                            "PRIVATE"
                        }),
                ),
        );
        if cards.is_empty() {
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.))
                    .py(px(48.))
                    .child(
                        g::text(14., FontWeight::NORMAL, ink::NOTE)
                            .max_w(px(420.))
                            .child("No worlds yet. Create a private world, invite a friend by GitHub username, and start hosting."),
                    )
                    .child(
                        g::button("empty-new", "Create your first world", g::Kind::Secondary)
                            .on_click(cx.listener(|this, _, _, cx| this.go(Screen::NewWorld, cx))),
                    ),
            );
        }
        for (index, card) in cards.into_iter().enumerate() {
            let record = card.record.clone();
            let open_id = record.repo_name.clone();
            let members = self.world_member_count(&card);
            let (status, tone) = if card
                .lock
                .as_ref()
                .map(|l| self.lock_is_mine(l))
                .unwrap_or(false)
            {
                ("Hosting by you".to_string(), Tone::Live)
            } else if let Some(lock) = &card.lock {
                (format!("Hosted by {}", lock.holder), Tone::Warn)
            } else if card.server.phase == ServerPhase::Running {
                ("Running".to_string(), Tone::Live)
            } else {
                ("Idle".to_string(), Tone::Off)
            };
            let version = record.minecraft_version.clone();
            let name = record.name.clone();
            let local = if card.local_copy {
                "Local copy"
            } else {
                "Join mode"
            };
            let note = format!(
                "{status} · Minecraft {version} · {members} member{} · {local}",
                if members == 1 { "" } else { "s" }
            );
            let row_id = open_id.clone();
            panel = panel.child(
                g::list_row(format!("world-row-{index}"), false)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_world(row_id.clone(), cx);
                    }))
                    .child(world_tile(&name, 36.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                g::text(14., FontWeight::MEDIUM, ink::FULL)
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(g::dot(tone))
                                    .child(
                                        g::text(13., FontWeight::NORMAL, ink::QUIET)
                                            .truncate()
                                            .child(note),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .child(g::text(13., FontWeight::MEDIUM, ink::FULL).child("Open"))
                            .child(g::icon("arrow-right-01", 15., g::white(ink::FULL))),
                    ),
            );
        }
        page.child(panel)
    }

    fn new_world_page(&mut self, cx: &mut Context<Self>) -> Div {
        let mode = self.new_world_mode;
        let header = div()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(16.))
            .child(g::page_head(
                "New world",
                "Start fresh, link an existing GitHub world, or copy a world folder from this device.",
            ))
            .child(
                div().mb(px(28.)).child(
                    g::button("new-back", "Back", g::Kind::Ghost)
                        .on_click(cx.listener(|this, _, _, cx| this.go(Screen::Home, cx))),
                ),
            );
        let choices = div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .child(
                choice_card(
                    "new-mode-create",
                    "plus-sign",
                    "Create new world",
                    "Download the official server, create a private repository, and start from a fresh save.",
                    mode == NewWorldMode::Create,
                    self.creating,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.set_new_world_mode(NewWorldMode::Create, cx)
                })),
            )
            .child(
                choice_card(
                    "new-mode-add",
                    "download-04",
                    "Add existing",
                    "Bring a world you already have: link a GitHub repository or copy a folder from this device.",
                    mode != NewWorldMode::Create,
                    self.creating,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.new_world_mode == NewWorldMode::Create {
                        this.set_new_world_mode(NewWorldMode::LinkRepo, cx);
                    }
                })),
            );
        let mut page = div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(16.))
            .child(header)
            .child(choices);
        if mode != NewWorldMode::Create {
            page = page.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(
                        sub_choice_card(
                            "new-mode-link",
                            "github",
                            "Link GitHub repository",
                            "Import a public repository, or adopt one you own.",
                            mode == NewWorldMode::LinkRepo,
                            self.creating,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_new_world_mode(NewWorldMode::LinkRepo, cx)
                        })),
                    )
                    .child(
                        sub_choice_card(
                            "new-mode-folder",
                            "folder-01",
                            "Select a folder",
                            "Copy a world save or server folder into Syncraft and publish it.",
                            mode == NewWorldMode::ImportFolder,
                            self.creating,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.set_new_world_mode(NewWorldMode::ImportFolder, cx)
                        })),
                    ),
            );
        }
        let card = match mode {
            NewWorldMode::Create => self.create_world_card(cx),
            NewWorldMode::LinkRepo => self.link_repo_card(cx),
            NewWorldMode::ImportFolder => self.folder_import_card(cx),
        };
        page.child(card).child(match mode {
            NewWorldMode::Create => notice(
                "Before you host",
                "Invite friends by GitHub username. Their request appears in their Syncraft Requests tab automatically.",
                Tone::Accent(g::look().accent_soft),
                None,
            ),
            NewWorldMode::LinkRepo => notice(
                "Owned or public",
                "Repositories you own are adopted in place and made private; no second repository is created. Public repositories owned by someone else are copied into a new private syncraft-<slug> repository.",
                Tone::Accent(g::look().accent_soft),
                None,
            ),
            NewWorldMode::ImportFolder => notice(
                "The original stays put",
                "Syncraft copies the folder into its own data directory. The folder you choose is not moved or changed.",
                Tone::Accent(g::look().accent_soft),
                None,
            ),
        })
    }

    fn create_world_card(&mut self, cx: &mut Context<Self>) -> Div {
        let card = panel_card()
            .child(g::setting_row_stacked(
                "World name",
                Some(
                    div()
                        .child("This becomes a private repo named syncraft-<slug>.")
                        .into_any_element(),
                ),
                field_width(self.new_name.clone(), 560.).into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "Minecraft version",
                Some(
                    div()
                        .child("Official Mojang Java Edition releases. Snapshots can break worlds.")
                        .into_any_element(),
                ),
                self.new_version.clone().into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "World seed",
                Some(
                    div()
                        .child("Optional. A number or words; the same seed generates the same terrain. Leave empty for a random world.")
                        .into_any_element(),
                ),
                field_width(self.new_seed.clone(), 560.).into_any_element(),
            ))
            .child(self.ram_row("4096 is a good start for a few friends."))
            .child(self.new_world_switches(cx));
        self.inline_progress(card).child(self.creation_footer(
            cx,
            "The repository stays private. Friends are added by GitHub username from Members.",
            "create-world",
            "Create world",
            "Creating world…",
            Self::create_world,
        ))
    }

    fn link_repo_card(&mut self, cx: &mut Context<Self>) -> Div {
        let card = panel_card()
            .child(g::setting_row_stacked(
                "GitHub repository",
                Some(
                    div()
                        .child("Paste a repository URL or owner/repo. A repository you own is adopted in place and made private (renamed to syncraft-<slug> if needed). A public repository owned by someone else is copied into a new private syncraft-<slug> repository.")
                        .into_any_element(),
                ),
                field_width(self.link_repo_input.clone(), 560.).into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "World name",
                Some(
                    div()
                        .child("Leave empty to keep the world name already in the repository (or derive one from the repo name).")
                        .into_any_element(),
                ),
                field_width(self.new_name.clone(), 560.).into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "Minecraft version",
                Some(
                    div()
                        .child("A repository with syncraft.toml keeps its version. Otherwise pick a release or type the exact version the server last ran.")
                        .into_any_element(),
                ),
                self.new_version.clone().into_any_element(),
            ))
            .child(self.ram_row("4096 is a good start for a few friends."))
            .child(
                div()
                    .px(px(16.))
                    .pt(px(12.))
                    .child(g::text(13., FontWeight::NORMAL, ink::QUIET).child(
                        "New-server defaults. They are written only when the repository has no server.properties.",
                    )),
            )
            .child(self.new_world_switches(cx));
        self.inline_progress(card).child(self.creation_footer(
            cx,
            "Repos you own are adopted and made private; public repos owned by someone else are copied.",
            "add-repo-world",
            "Link repository",
            "Adding world…",
            Self::add_world_from_repo,
        ))
    }

    fn folder_import_card(&mut self, cx: &mut Context<Self>) -> Div {
        let path_row = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(field_width(self.import_dir_input.clone(), 520.))
            .child(
                g::button("browse-world-folder", "Browse…", g::Kind::Secondary)
                    .on_click(cx.listener(|this, _, _, cx| this.browse_world_folder(cx))),
            );
        let card = panel_card()
            .child(g::setting_row_stacked(
                "World folder",
                Some(
                    div()
                        .child("Choose the save folder that contains level.dat, or an existing server folder. Stop any server using it first.")
                        .into_any_element(),
                ),
                path_row.into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "World name",
                Some(
                    div()
                        .child("Leave empty to keep the world name already in the folder (or use the folder name). Syncraft creates a private syncraft-<slug> repository.")
                        .into_any_element(),
                ),
                field_width(self.new_name.clone(), 560.).into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "Minecraft version",
                Some(
                    div()
                        .child("Pick a release or type the exact version the world last ran. Snapshots can break worlds.")
                        .into_any_element(),
                ),
                self.new_version.clone().into_any_element(),
            ))
            .child(self.ram_row("4096 is a good start for a few friends."))
            .child(
                div()
                    .px(px(16.))
                    .pt(px(12.))
                    .child(g::text(13., FontWeight::NORMAL, ink::QUIET).child(
                        "New-server defaults. An imported server.properties is preserved.",
                    )),
            )
            .child(self.new_world_switches(cx));
        self.inline_progress(card).child(self.creation_footer(
            cx,
            "The folder is copied into Syncraft's data directory; the original is untouched.",
            "add-folder-world",
            "Add world",
            "Adding world…",
            Self::add_world_from_directory,
        ))
    }

    fn inline_progress(&self, mut card: Div) -> Div {
        if self.creating && !self.progress.is_empty() {
            card = card.child(div().px(px(16.)).pb(px(4.)).child(self.progress_rows()));
        }
        card
    }

    fn creation_footer(
        &mut self,
        cx: &mut Context<Self>,
        note: &'static str,
        id: &'static str,
        label: &'static str,
        loading: &'static str,
        action: fn(&mut Self, &mut Context<Self>),
    ) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .px(px(16.))
            .py(px(16.))
            .child(
                g::text(13., FontWeight::NORMAL, ink::QUIET)
                    .max_w(px(440.))
                    .child(note),
            )
            .child(if self.creating {
                loading_button(id, loading).into_any_element()
            } else {
                g::button(id, label, g::Kind::Primary)
                    .h(px(40.))
                    .on_click(cx.listener(move |this, _, _, cx| action(this, cx)))
                    .into_any_element()
            })
    }

    fn ram_row(&mut self, note: &'static str) -> Div {
        g::setting_row_stacked(
            "Memory (MB)",
            Some(div().child(note).into_any_element()),
            field_width(self.new_ram.clone(), 220.).into_any_element(),
        )
    }

    /// The member-only Settings card that moves an existing world to another Minecraft version.
    /// It embeds the same version section New world uses; the save is upgraded when the next
    /// server starts, and Git keeps the state before the change.
    fn server_version_card(&mut self, cx: &mut Context<Self>, world: &WorldState) -> Div {
        let current = world.config.minecraft_version.clone();
        let action = if self.changing_version {
            loading_button("change-version", "Changing version…")
                .h(px(40.))
                .into_any_element()
        } else {
            g::button("change-version", "Change version", g::Kind::Primary)
                .h(px(40.))
                .on_click(cx.listener(|this, _, _, cx| this.change_world_version(cx)))
                .into_any_element()
        };
        panel_card()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .child(g::card_heading("Minecraft version"))
                    .child(g::card_note(format!(
                        "This world runs Minecraft {current}. Any member can change it: the version is written to syncraft.toml, so every device hosts the same version and the next host downloads the matching server and Java runtime. Minecraft can upgrade a save when it opens, but an older version can damage it; GitHub keeps the previous state. Stop hosting before changing."
                    ))),
            )
            .child(
                div()
                    .px(px(16.))
                    .py(px(8.))
                    .child(self.server_version.clone()),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .px(px(16.))
                    .pb(px(16.))
                    .child(action),
            )
            .when(self.changing_version && !self.progress.is_empty(), |d| {
                d.child(div().px(px(16.)).pb(px(12.)).child(self.progress_rows()))
            })
    }

    fn new_world_switches(&mut self, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col();
        for (key, label, checked) in [
            ("new-hardcore", "Hardcore mode", self.new_settings.hardcore),
            (
                "new-online-mode",
                "Online authentication required",
                self.new_settings.online_mode,
            ),
            ("new-pvp", "PvP enabled", self.new_settings.pvp),
            (
                "new-allow-flight",
                "Allow flight",
                self.new_settings.allow_flight,
            ),
        ] {
            col = col.child(g::setting_row(
                label,
                None,
                Some(
                    g::switch(key, checked)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match key {
                                "new-hardcore" => {
                                    this.new_settings.hardcore = !this.new_settings.hardcore
                                }
                                "new-online-mode" => {
                                    this.new_settings.online_mode = !this.new_settings.online_mode
                                }
                                "new-pvp" => this.new_settings.pvp = !this.new_settings.pvp,
                                "new-allow-flight" => {
                                    this.new_settings.allow_flight = !this.new_settings.allow_flight
                                }
                                _ => {}
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
            ));
        }
        col
    }

    fn world_page(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(world) = self.world.clone() else {
            return div()
                .child(g::text(14., FontWeight::NORMAL, ink::NOTE).child("Loading world…"));
        };
        let repo_url = format!("https://github.com/{}", world.record.repo_full_name);
        let (status, tone) = if self.is_hosting()
            || (world.server.phase == ServerPhase::Running && self.is_host())
        {
            ("Hosting by you".to_string(), Tone::Live)
        } else if let Some(lock) = &world.lock {
            if lock.is_stale(self.config.force_takeover_hours) {
                (format!("Stale lock by {}", lock.holder), Tone::Warn)
            } else {
                (
                    format!("Hosted by {}", lock.holder),
                    Tone::Accent(g::look().accent_soft),
                )
            }
        } else {
            ("Idle".to_string(), Tone::Off)
        };
        let tabs = [
            ("Play", WorldTab::Play, "play", None),
            ("Console", WorldTab::Console, "computer-terminal-01", None),
            ("Performance", WorldTab::Performance, "computer", None),
            (
                "Members",
                WorldTab::Members,
                "user-multiple-02",
                Some(member_count(&world)),
            ),
            ("Settings", WorldTab::Settings, "sliders-horizontal", None),
        ];
        let mut strip = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(8.))
            .pt(px(8.))
            .pb(px(4.));
        for (label, tab, icon, count) in tabs {
            strip = strip.child(
                g::count_tab(
                    format!("world-tab-{label}"),
                    Some(icon),
                    label,
                    count.filter(|n| *n > 0),
                    self.tab == tab,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let changed = this.tab != tab;
                    this.tab = tab;
                    if tab == WorldTab::Performance {
                        this.refresh_performance();
                    }
                    if tab == WorldTab::Console {
                        // Opening the log shows its newest line, as a terminal does.
                        this.console_scroll.scroll_to_bottom();
                    }
                    if changed && matches!(tab, WorldTab::Play | WorldTab::Settings) {
                        this.refresh_world();
                    }
                    cx.notify();
                })),
            );
        }
        let content = match self.tab {
            WorldTab::Play => self.play_tab(cx),
            WorldTab::Console => self.console_tab(cx),
            WorldTab::Performance => self.performance_tab(cx),
            WorldTab::Members => self.members_tab(cx),
            WorldTab::Settings => self.world_settings_tab(cx),
        };
        let console = self.tab == WorldTab::Console;
        let panel = g::plate(radius::PANEL)
            .flex()
            .flex_col()
            // `flex_1` alone leaves this plate at its content height inside the stretched wrapper;
            // an explicit 100 % height is what makes the console's panel fill the page.
            .when(console, |d| d.h_full().min_h_0())
            .child(strip)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .px(px(4.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .when(console, |d| d.flex_1().min_h_0())
                    .child(content),
            );
        let actions = self.host_actions(cx);
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(0.))
            .when(console, |d| d.flex_1().min_h_0())
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(20.))
                    .pt(px(28. - CONTENT_INSET))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(16.))
                                    .min_w_0()
                                    .child(world_tile(&world.config.name, 46.))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(g::DISPLAY_FONT)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_size(px(46.))
                                            .line_height(px(46.))
                                            .text_color(g::white(ink::FULL))
                                            .child(world.config.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .mt(px(16.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(g::dot(tone))
                                    .child(
                                        g::text(15., FontWeight::NORMAL, ink::STRONG).child(status),
                                    ),
                            )
                            .child(
                                div()
                                    .mt(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        g::text(13., FontWeight::NORMAL, ink::QUIET)
                                            .font_family(g::MONO)
                                            .child(format!(
                                                "Minecraft {}  ·  {}",
                                                world.config.minecraft_version,
                                                world.record.repo_full_name
                                            )),
                                    )
                                    .child(
                                        g::icon_button(
                                            "world-github",
                                            "github",
                                            24.,
                                            14.,
                                            radius::CONTROL,
                                            false,
                                        )
                                        .tooltip(move |_, cx| {
                                            cx.new(|_| Tip {
                                                text: "Open on GitHub".into(),
                                                warn: false,
                                                width: 170.,
                                            })
                                            .into()
                                        })
                                        .on_click(
                                            cx.listener({
                                                let url = repo_url.clone();
                                                move |this, _, _, _| this.open_url(url.clone())
                                            }),
                                        ),
                                    ),
                            )
                            .child(actions),
                    )
                    .child(
                        g::button("world-back", "Back to worlds", g::Kind::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.go(Screen::Home, cx))),
                    ),
            )
            .child(
                div()
                    .mt(px(20.))
                    .when(console, |d| d.flex_1().min_h_0())
                    .child(panel),
            )
    }

    /// Home's action row (the design's Play group and folder): the one main action, then the
    /// world's folder.
    fn host_actions(&mut self, cx: &mut Context<Self>) -> Div {
        let world = self.world.clone().unwrap();
        let hosting = self.is_hosting();
        let mine = self.is_host();
        let has_lock = world.lock.is_some();
        let mut row = div().flex().items_center().gap(px(10.)).mt(px(32.));
        if let Some(action) = self.host_action {
            let (label, primary) = match action {
                HostAction::Starting => ("Starting…", true),
                HostAction::Stopping => ("Stopping…", false),
            };
            row = row.child(loading_action("host-loading", label, primary));
        } else if hosting || (mine && has_lock) {
            row = row.child(
                big_action("stop-hosting", "Stop hosting", "stop", false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.stop_hosting();
                        cx.notify();
                    },
                )),
            );
        } else if world.lock.is_some() {
            if let Some(address) = self.bridge_address.clone() {
                row = row.child(
                    big_action("copy-join", "Copy address", "copy-01", false).on_click(
                        cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(address.clone()));
                        }),
                    ),
                );
                row = row.child(
                    g::button("stop-join", "Stop bridge", g::Kind::Ghost)
                        .on_click(cx.listener(|this, _, _, _| this.stop_bridge())),
                );
            } else {
                row = row.child(
                    big_action("join-world", "Join world", "arrow-right-01", true)
                        .on_click(cx.listener(|this, _, _, _| this.start_bridge())),
                );
            }
        } else {
            row = row.child(
                big_action("start-hosting", "Start hosting", "play", true).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.start_hosting(false);
                        cx.notify();
                    },
                )),
            );
        }
        let folder = g::keyboard(
            div()
                .id("home-folder")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(56.))
                .rounded(px(radius::LARGE))
                .bg(g::white(fill::BUTTON))
                .hover(|s| s.bg(g::white(fill::ACTIVE)))
                .cursor_pointer()
                .child(g::icon("folder-01", 21., g::white(ink::STRONG)))
                .on_click(cx.listener(|this, _, _, _| this.open_world_folder())),
        );
        row.child(folder)
    }

    fn play_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let world = self.world.clone().unwrap();
        let hosting = self.is_hosting();
        let mine = self.is_host();
        let has_lock = world.lock.is_some();
        let stale = self.lock_is_stale();
        if !hosting
            && !mine
            && let Some(lock) = world.lock.clone()
        {
            return self.join_or_wait(world, lock, stale, cx);
        }
        let summary = if hosting {
            "The server is running on this device. Friends join over iroh from their own app."
        } else if mine && has_lock {
            "You hold the lock, but the server is not running. Save and release it so a friend can host."
        } else {
            "Nobody is hosting. Start the server, and Syncraft takes the host lock and pushes before launching."
        };
        let mut page = div().flex().flex_col().w_full().gap(px(12.));
        page = page.child(
            tile()
                .child(
                    g::text(13., FontWeight::MEDIUM, ink::NOTE).child(if hosting {
                        "LIVE NOW"
                    } else {
                        "READY WHEN YOU ARE"
                    }),
                )
                .child(
                    g::text(24., FontWeight::SEMIBOLD, ink::FULL)
                        .line_height(px(30.))
                        .child(if hosting {
                            "Your world is live"
                        } else {
                            "Start a session"
                        }),
                )
                .child(
                    g::text(14., FontWeight::NORMAL, ink::BODY)
                        .line_height(px(21.))
                        .max_w(px(650.))
                        .child(summary),
                ),
        );
        if self.needs_eula {
            page = page.child(notice(
                "Minecraft EULA",
                "Starting a session accepts the Minecraft EULA automatically and shares that acceptance through this world's GitHub repository.",
                Tone::Off,
                Some(
                    g::button("read-eula", "Read EULA", g::Kind::Secondary)
                        .on_click(cx.listener(|this, _, _, _| {
                            this.open_url(syncraft_core::server::eula::EULA_URL.to_string());
                        }))
                        .into_any_element(),
                ),
            ));
        }
        if hosting || self.bridge_address.is_some() {
            let address = self
                .bridge_address
                .clone()
                .or_else(|| world.bridge_location.clone())
                .unwrap_or_else(|| format!("localhost:{}", self.server_port.read(cx).value()));
            let copy_addr = address.clone();
            page = page.child(
                tile()
                    .child(g::card_heading("Minecraft server address"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .font_family(g::MONO)
                                    .text_size(px(20.))
                                    .line_height(px(28.))
                                    .text_color(g::white(ink::FULL))
                                    .child(address),
                            )
                            .child(
                                g::quiet("copy-address", "Copy", 32.).on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            copy_addr.clone(),
                                        ));
                                    },
                                )),
                            ),
                    )
                    .when(self.bridge_address.is_some() && !has_lock, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(16.))
                                .child(g::card_note(
                                    "Your local bridge is ready. Open Minecraft and join this address.",
                                ))
                                .child(
                                    g::button("stop-bridge", "Stop bridge", g::Kind::Ghost)
                                        .on_click(cx.listener(|this, _, _, _| {
                                            this.stop_bridge()
                                        })),
                                ),
                        )
                    }),
            );
        }
        page.child(self.sync_tile(&world))
    }

    fn join_or_wait(
        &mut self,
        world: WorldState,
        lock: LockFile,
        stale: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let bridge = self.bridge_address.clone();
        let mut page = div().flex().flex_col().w_full().gap(px(12.));
        page = page.child(
            tile()
                .child(
                    g::text(13., FontWeight::MEDIUM, ink::NOTE).child(if bridge.is_some() {
                        "BRIDGE READY"
                    } else {
                        "A FRIEND IS HOSTING"
                    }),
                )
                .child(
                    g::text(24., FontWeight::SEMIBOLD, ink::FULL)
                        .line_height(px(30.))
                        .child(format!("{} is hosting", lock.holder)),
                )
                .child(
                    g::text(14., FontWeight::NORMAL, ink::BODY)
                        .line_height(px(21.))
                        .max_w(px(620.))
                        .child(if bridge.is_some() {
                            "Your local bridge is ready. Open Minecraft and connect to the address below."
                        } else {
                            "Join through your own Syncraft bridge. No port forwarding or router setup."
                        }),
                )
                .when(bridge.is_some(), |d| {
                    let addr = bridge.clone().unwrap_or_default();
                    let copy = addr.clone();
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .font_family(g::MONO)
                                    .text_size(px(20.))
                                    .line_height(px(28.))
                                    .text_color(g::white(ink::FULL))
                                    .child(addr),
                            )
                            .child(
                                g::quiet("copy-join-address", "Copy", 32.).on_click(cx.listener(
                                    move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            copy.clone(),
                                        ));
                                    },
                                )),
                            ),
                    )
                }),
        );
        if stale {
            page = page.child(notice(
                format!("{} has held the lock for a while", lock.holder),
                "Force takeover is available, but the stale host's unpushed progress may be lost.",
                Tone::Warn,
                Some(
                    danger_button(
                        "force-join",
                        if self.confirm_force {
                            "Confirm force takeover"
                        } else {
                            "Force take over"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.confirm_force {
                            this.start_hosting(true);
                        } else {
                            this.confirm_force = true;
                            this.set_notice("Force takeover can lose the stale host's unpushed progress. Press Confirm force takeover to proceed.");
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
                ),
            ));
        }
        page.child(self.sync_tile(&world))
    }

    fn sync_tile(&self, world: &WorldState) -> Div {
        let sync = &world.sync;
        let (status, tone) = if !sync.has_clone {
            ("Join mode: no clone on this device", Tone::Off)
        } else if sync.clean {
            ("Working tree clean", Tone::Live)
        } else {
            ("Uncommitted local changes", Tone::Warn)
        };
        tile()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(g::card_heading("Sync status"))
                    .child(status_badge(tone, status)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.))
                    .child(
                        g::text(13., FontWeight::NORMAL, ink::QUIET)
                            .child(format!("↑{} unpushed", sync.ahead)),
                    )
                    .child(
                        g::text(13., FontWeight::NORMAL, ink::QUIET)
                            .child(format!("↓{} behind", sync.behind)),
                    ),
            )
            .children(sync.detail.clone().map(|detail| {
                g::text(12.5, FontWeight::NORMAL, ink::NOTE)
                    .text_color(g::warn())
                    .child(detail)
            }))
            .child(
                g::text(12., FontWeight::NORMAL, ink::FAINT)
                    .font_family(g::MONO)
                    .truncate()
                    .child(
                        sync.last_commit
                            .clone()
                            .unwrap_or_else(|| "No commit information".into()),
                    ),
            )
    }

    fn console_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let hosting = self.is_hosting();
        // While the log is at its bottom, keep it there as lines arrive: a terminal follows its
        // newest line and stops following as soon as the reader scrolls back.
        if self.console_follows() {
            self.console_scroll.scroll_to_bottom();
        }
        let lines = self.console.clone();
        let mut terminal = div()
            .id("console-log")
            .flex()
            .flex_col()
            .w_full()
            .flex_1()
            .min_h(px(96.))
            .p(px(16.))
            .gap(px(2.))
            .rounded(px(radius::ROW))
            .bg(gpui::black().opacity(0.25))
            .overflow_y_scroll()
            // New lines follow the bottom while the log is there; see `console_follows`.
            .track_scroll(&self.console_scroll);
        for line in lines.iter().rev().take(400).rev() {
            terminal = terminal.child(
                g::text(
                    12.,
                    FontWeight::NORMAL,
                    if line.starts_with("[MC!]") { 0.9 } else { 0.75 },
                )
                .font_family(g::MONO)
                .line_height(px(21.))
                .text_color(if line.starts_with("[MC!]") {
                    g::warn()
                } else {
                    g::white(0.75)
                })
                .child(line.clone()),
            );
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .flex_1()
            .min_h_0()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(g::card_heading(if hosting {
                        "Server console"
                    } else {
                        "Server offline"
                    }))
                    .child(
                        g::text(12., FontWeight::NORMAL, ink::DIM)
                            .font_family(g::MONO)
                            .child(format!("{} lines", self.console.len())),
                    ),
            )
            .child(terminal)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().child(self.console_input.clone()))
                    .child(
                        g::button("console-send", "Send", g::Kind::Primary)
                            .h(px(44.))
                            .when(!hosting, |b| b.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| this.send_console(cx))),
                    ),
            )
    }

    fn performance_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let perf = self.performance.clone();
        let history = self.perf_history.clone();
        let status_label = match &perf {
            Some(p) if p.hosting => "Hosting live (2s)",
            Some(_) => "Idle",
            None => "Loading…",
        };
        let status_tone = match &perf {
            Some(p) if p.hosting => Tone::Live,
            Some(_) => Tone::Off,
            None => Tone::Busy,
        };
        let mut page = div().flex().flex_col().w_full().gap(px(12.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            g::text(20., FontWeight::SEMIBOLD, ink::FULL)
                                .line_height(px(24.))
                                .child("Performance monitor"),
                        )
                        .child(status_badge(status_tone, status_label)),
                )
                .child(
                    g::button("perf-refresh", "Refresh", g::Kind::Secondary)
                        .on_click(cx.listener(|this, _, _, _| this.refresh_performance())),
                ),
        );
        let Some(p) = perf else {
            return page.child(
                tile().child(
                    g::text(14., FontWeight::NORMAL, ink::NOTE)
                        .child("Collecting system and server metrics…"),
                ),
            );
        };
        let server_ram_pct = p
            .server_ram_mb
            .map(|used| (used as f32 / p.allocated_ram_mb.max(1) as f32).clamp(0.0, 1.0))
            .unwrap_or(0.0);
        let sys_ram_pct = if p.system_total_ram_mb > 0 {
            (p.system_used_ram_mb as f32 / p.system_total_ram_mb as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let uptime_text = p
            .uptime_secs
            .map(|s| {
                let h = s / 3600;
                let m = (s % 3600) / 60;
                let sec = s % 60;
                if h > 0 {
                    format!("{h}h {m}m {sec}s")
                } else if m > 0 {
                    format!("{m}m {sec}s")
                } else {
                    format!("{sec}s")
                }
            })
            .unwrap_or_else(|| "—".into());
        let disk_text = if p.world_disk_bytes >= 1024 * 1024 * 1024 {
            format!(
                "{:.2} GB",
                p.world_disk_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
            )
        } else {
            format!("{:.1} MB", p.world_disk_bytes as f64 / (1024.0 * 1024.0))
        };
        let metric =
            |label: &'static str, value: String, detail: String, bar: Option<(f32, Hsla)>| {
                let mut t = tile()
                    .flex_1()
                    .min_w(px(300.))
                    .gap(px(6.))
                    .p(px(20.))
                    .child(g::card_heading(label))
                    .child(
                        g::text(28., FontWeight::SEMIBOLD, ink::FULL)
                            .line_height(px(34.))
                            .child(value),
                    )
                    .child(g::card_note(detail));
                if let Some((pct, color)) = bar {
                    t = t.child(
                        div()
                            .mt(px(6.))
                            .h(px(4.))
                            .w_full()
                            .rounded_full()
                            .bg(g::white(fill::ACTIVE))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(pct.clamp(0.0, 1.0)))
                                    .rounded_full()
                                    .bg(color),
                            ),
                    );
                }
                t
            };
        page = page.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .child(metric(
                    "Server RAM",
                    p.server_ram_mb
                        .map(|m| format!("{m} / {} MB", p.allocated_ram_mb))
                        .unwrap_or_else(|| format!("Idle ({} MB max)", p.allocated_ram_mb)),
                    if p.hosting {
                        format!("{:.0}% of allocated heap", server_ram_pct * 100.0)
                    } else {
                        "Start hosting to measure Java heap".into()
                    },
                    Some((server_ram_pct, g::color(g::look().accent_soft))),
                ))
                .child(metric(
                    "Server CPU & uptime",
                    p.server_cpu_pct
                        .map(|c| format!("{c:.1}%"))
                        .unwrap_or_else(|| "—".into()),
                    format!(
                        "PID {} · {uptime_text}",
                        p.server_pid
                            .map(|id| id.to_string())
                            .unwrap_or_else(|| "—".into())
                    ),
                    p.server_cpu_pct
                        .map(|c| ((c / 100.0).clamp(0.0, 1.0), g::live())),
                ))
                .child(metric(
                    "System memory & CPU",
                    format!("{} / {} MB", p.system_used_ram_mb, p.system_total_ram_mb),
                    format!("CPU {:.1}% · {} cores", p.system_cpu_pct, p.cpu_cores),
                    Some((sys_ram_pct, g::color(g::look().accent))),
                ))
                .child(metric(
                    "World disk & logs",
                    disk_text,
                    format!("{} console lines buffered", p.console_lines),
                    None,
                )),
        );
        let mut bars = div()
            .flex()
            .items_end()
            .gap(px(4.))
            .h(px(72.))
            .w_full()
            .pt(px(8.));
        let sample_count = history.len().max(1);
        for sample in &history {
            let pct = if sample.hosting {
                sample
                    .server_ram_mb
                    .map(|m| (m as f32 / sample.allocated_ram_mb.max(1) as f32).clamp(0.05, 1.0))
                    .unwrap_or(0.05)
            } else {
                (sample.system_cpu_pct / 100.0).clamp(0.05, 1.0)
            };
            bars = bars.child(div().flex_1().h(px(64. * pct)).rounded(px(3.)).bg(
                if sample.hosting {
                    g::color(g::look().accent).opacity(0.85)
                } else {
                    g::white(0.25)
                },
            ));
        }
        for _ in history.len()..24 {
            bars = bars.child(div().flex_1().h(px(4.)).rounded(px(3.)).bg(g::white(0.08)));
        }
        page.child(
            tile()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(g::card_heading(if p.hosting {
                            "Recent server RAM history"
                        } else {
                            "Recent system CPU history"
                        }))
                        .child(
                            g::text(12., FontWeight::NORMAL, ink::DIM)
                                .font_family(g::MONO)
                                .child(format!("{sample_count} / 24 samples · 2s")),
                        ),
                )
                .child(bars),
        )
    }

    fn members_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let world = self.world.clone().unwrap();
        let owner = world.config.owner().github.clone();
        let user = self
            .user
            .as_ref()
            .map(|u| u.login.clone())
            .unwrap_or_default();
        let is_owner = user.eq_ignore_ascii_case(&owner);
        let members_locked = world.lock.is_some() || self.host_action.is_some();
        let members = world.config.members.clone();
        let mut list = div().flex().flex_col().w_full();
        for member in members {
            let github = member.github.clone();
            let is_self = github.eq_ignore_ascii_case(&user);
            let linked = !member.iroh_id.is_empty();
            list = list.child(
                g::list_row(format!("member-{github}"), false)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(36.))
                            .rounded(px(9.))
                            .bg(g::color(g::look().accent))
                            .font_family(g::HEADING_FONT)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(16.))
                            .text_color(g::color(g::look().on_accent))
                            .child(github.chars().next().unwrap_or('?').to_uppercase().to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                g::text(14., FontWeight::MEDIUM, ink::FULL)
                                    .truncate()
                                    .child(format!("@{github}")),
                            )
                            .child(
                                g::text(13., FontWeight::NORMAL, ink::QUIET)
                                    .child(if is_self {
                                        "You · this device"
                                    } else {
                                        "GitHub member"
                                    }),
                            ),
                    )
                    .child(status_badge(
                        if linked { Tone::Live } else { Tone::Warn },
                        if linked {
                            "Bridge linked"
                        } else {
                            "Waiting for app"
                        },
                    ))
                    .when(is_owner && !is_self && !members_locked, |d| {
                        d.child(
                            g::button(
                                format!("remove-member-{github}"),
                                if self.confirm_remove.as_deref() == Some(github.as_str()) {
                                    "Confirm remove"
                                } else {
                                    "Remove"
                                },
                                g::Kind::Ghost,
                            )
                            .on_click(cx.listener({
                                let github = github.clone();
                                move |this, _, _, cx| {
                                    if this.confirm_remove.as_deref() == Some(github.as_str()) {
                                        this.remove_member(github.clone());
                                    } else {
                                        this.confirm_remove = Some(github.clone());
                                        this.set_notice(format!(
                                            "Remove @{github} from this world and revoke their GitHub access? Press Confirm remove."
                                        ));
                                        cx.notify();
                                    }
                                }
                            })),
                        )
                    }),
            );
        }
        let mut page = div().flex().flex_col().w_full().gap(px(12.)).child(
            tile()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(g::card_heading("Members"))
                        .child(
                            g::text(12., FontWeight::NORMAL, ink::DIM)
                                .font_family(g::MONO)
                                .child("GITHUB ACCOUNTS ONLY"),
                        ),
                )
                .child(g::card_note(
                    "Every member gets push access to this private repo and can join through their own Syncraft app. Minecraft accounts are not whitelisted.",
                ))
                .child(list),
        );
        let hosting_me = world
            .lock
            .as_ref()
            .is_some_and(|lock| lock.holder.eq_ignore_ascii_case(&user));
        let waiting_members = world.config.members.iter().any(|member| {
            member.iroh_id.trim().is_empty() && !member.github.eq_ignore_ascii_case(&user)
        });
        if hosting_me && waiting_members {
            page = page.child(
                tile().child(g::card_note(
                    "A pending member has not linked their device yet. Stop hosting, let them accept the request, then start hosting again — the bridge's allowed list is fixed for a hosting session.",
                )),
            );
        }
        if is_owner && members_locked {
            page = page.child(
                tile().child(g::card_note(
                    "Membership changes are locked while this world is hosted. Stop hosting on the device that holds the lock, then try again.",
                )),
            );
        }
        if is_owner && !members_locked {
            page = page.child(
                tile()
                    .child(g::card_heading("Invite a friend"))
                    .child(g::card_note(
                        "Only their GitHub username is needed. The request appears in their Syncraft Requests tab.",
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .w(px(280.))
                                    .child(self.invite_github.clone()),
                            )
                            .child(
                                g::button("send-invite", "Send invite", g::Kind::Primary)
                                    .h(px(44.))
                                    .on_click(cx.listener(|this, _, _, cx| this.invite(cx))),
                            ),
                    ),
            );
            if let Some((github, link)) = self.last_invite_link.clone() {
                let copy = link.clone();
                page = page.child(
                    tile()
                        .gap(px(8.))
                        .child(g::card_heading("Invite link"))
                        .child(g::card_note(format!(
                            "Send this link to @{github} along with the GitHub invitation. In their app: Requests → paste → Review on GitHub. It works while this app stays open."
                        )))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div().flex_1().min_w_0().child(
                                        g::text(12., FontWeight::NORMAL, ink::NOTE)
                                            .font_family(g::MONO)
                                            .truncate()
                                            .child(link),
                                    ),
                                )
                                .child(
                                    g::button("copy-invite-link", "Copy link", g::Kind::Secondary)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy.clone(),
                                            ));
                                            this.set_notice("Invite link copied.");
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
        }
        page
    }

    fn world_settings_tab(&mut self, cx: &mut Context<Self>) -> Div {
        let world = self.world.clone().unwrap();
        let user = self
            .user
            .as_ref()
            .map(|u| u.login.clone())
            .unwrap_or_default();
        let is_owner = user.eq_ignore_ascii_case(&world.record.owner);
        // Every member can host, so every member can move the world to another server version.
        let can_change_version = is_owner || world.config.is_member(&user);
        let local_changes = self.local_changes_need_resolution();
        let github_url = format!("https://github.com/{}", world.record.repo_full_name);
        let changes = local_changes.then(|| {
            let mut local = Vec::new();
            if !world.sync.clean {
                local.push("uncommitted changes".to_string());
            }
            if world.sync.ahead > 0 {
                local.push(format!(
                    "{} unpushed commit{}",
                    world.sync.ahead,
                    plural_suffix(world.sync.ahead)
                ));
            }
            let mut sentences = Vec::new();
            if !local.is_empty() {
                sentences.push(format!(
                    "This device has {}.",
                    local
                        .iter()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(" and ")
                ));
            }
            if world.sync.behind > 0 {
                sentences.push(format!(
                    "GitHub has {} newer commit{}.",
                    world.sync.behind,
                    plural_suffix(world.sync.behind)
                ));
            }
            if sentences.is_empty() {
                sentences.push("This device has work that is not on GitHub yet.".to_string());
            }
            let sync_available = world.lock.is_none();
            let detail = if sync_available {
                format!(
                    "{} Sync commits and rebases this device's work onto GitHub. If both copies changed the same file, Syncraft stops instead of guessing.",
                    sentences.join(" ")
                )
            } else {
                format!(
                    "{} Sync is unavailable while a host lock exists. Stop hosting on the device that holds it; Discard changes still resets this device to GitHub.",
                    sentences.join(" ")
                )
            };
            let force_push_available = sync_available;
            panel_card()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .px(px(16.))
                        .pt(px(16.))
                        .pb(px(16.))
                        .child(g::card_heading("Local changes"))
                        .child(g::card_note(detail)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .px(px(16.))
                        .pb(px(16.))
                        .child(if sync_available {
                            g::button(
                                "sync-local-changes",
                                "Sync (rebase + push)",
                                g::Kind::Primary,
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.sync_local_changes(cx)),
                            )
                            .into_any_element()
                        } else {
                            g::text(
                                13.,
                                FontWeight::NORMAL,
                                ink::QUIET,
                            )
                            .child("Sync unavailable while a host lock exists")
                            .into_any_element()
                        })
                        .child(
                            danger_button(
                                "discard-local-changes",
                                if self.confirm_discard {
                                    "Confirm discard"
                                } else {
                                    "Discard changes"
                                },
                            )
                            .on_click(
                                cx.listener(|this, _, _, cx| this.discard_local_changes(cx)),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(div().mx(px(16.)).h(px(1.)).bg(g::white(0.07)))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.))
                                .px(px(16.))
                                .pt(px(12.))
                                .pb(px(16.))
                                .child(g::card_heading("Advanced"))
                                .child(g::card_note(if force_push_available {
                                    "Force push overwrites GitHub with this device's copy. This deletes other devices' commits and cannot be undone. Syncraft tags the current GitHub commit as a rescue point first."
                                } else {
                                    "Force push is unavailable while a host lock exists. Stop hosting on the device that holds it, then try again."
                                }))
                                .when(force_push_available, |d| {
                                    d.child(
                                        div().flex().justify_end().child(
                                            danger_button(
                                                "force-push-local-changes",
                                                if self.confirm_force_push {
                                                    "Confirm force push"
                                                } else {
                                                    "Force push…"
                                                },
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.force_push_local_changes(cx)
                                            })),
                                        ),
                                    )
                                }),
                        ),
                )
        });

        let entity = cx.entity();
        let gamemode = g::segments(
            "gamemode",
            &[
                ("survival", "Survival"),
                ("creative", "Creative"),
                ("adventure", "Adventure"),
                ("spectator", "Spectator"),
            ],
            {
                let current = self.prop_value("gamemode", "survival");
                if current == "creative" {
                    "creative"
                } else if current == "adventure" {
                    "adventure"
                } else if current == "spectator" {
                    "spectator"
                } else {
                    "survival"
                }
            },
            {
                let entity = entity.clone();
                move |value, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.set_property("gamemode", value, cx);
                    });
                }
            },
        );
        let difficulty = g::segments(
            "difficulty",
            &[
                ("peaceful", "Peaceful"),
                ("easy", "Easy"),
                ("normal", "Normal"),
                ("hard", "Hard"),
            ],
            {
                let current = self.prop_value("difficulty", "normal");
                if current == "peaceful" {
                    "peaceful"
                } else if current == "easy" {
                    "easy"
                } else if current == "hard" {
                    "hard"
                } else {
                    "normal"
                }
            },
            {
                let entity = entity.clone();
                move |value, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.set_property("difficulty", value, cx);
                    });
                }
            },
        );

        let toggles: [(&'static str, &'static str, bool); 11] = [
            ("pvp", "PvP", true),
            ("hardcore", "Hardcore", false),
            ("allow-flight", "Allow flight", false),
            ("spawn-monsters", "Spawn monsters", true),
            ("spawn-animals", "Spawn animals", true),
            ("spawn-npcs", "Spawn NPCs", true),
            ("generate-structures", "Generate structures", true),
            ("allow-nether", "Allow Nether", true),
            ("enable-command-block", "Command blocks", true),
            ("force-gamemode", "Force game mode", false),
            ("online-mode", "Online mode", true),
        ];
        let mut rules = div().flex().flex_col();
        for (key, label, default) in toggles {
            let on = self.prop_bool(key, default);
            rules = rules.child(g::setting_row(
                label,
                None,
                Some(
                    g::switch(key, on)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_property(key, default, cx);
                        }))
                        .into_any_element(),
                ),
            ));
        }

        let identity = panel_card()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .child(g::card_heading("Server"))
                    .child(g::card_note(
                        "The name shown across Syncraft and synced to every device through syncraft.toml. Renaming also renames the GitHub repository to syncraft-<slug>. Stop hosting before renaming.",
                    )),
            )
            .child(g::setting_row_stacked(
                "Name",
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(div().flex_1().max_w(px(560.)).child(self.server_name.clone()))
                    .child(if self.renaming {
                        loading_button("rename-server", "Renaming…")
                            .h(px(44.))
                            .into_any_element()
                    } else {
                        g::button("rename-server", "Rename server", g::Kind::Primary)
                            .h(px(44.))
                            .on_click(cx.listener(|this, _, _, cx| this.rename_server(cx)))
                            .into_any_element()
                    })
                    .into_any_element(),
            ))
            .when(self.renaming && !self.progress.is_empty(), |d| {
                d.child(div().px(px(16.)).pb(px(12.)).child(self.progress_rows()))
            });

        let properties = panel_card()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .child(g::card_heading("Server properties"))
                    .child(g::card_note(
                        "Stored in this world's server.properties. Changes apply on the next start; stop hosting before saving.",
                    )),
            )
            .when(!world.local_copy, |d| {
                d.child(g::setting_row(
                    "Join mode",
                    Some(
                        div()
                            .child("This device is in join mode; host once to create the local server files.")
                            .into_any_element(),
                    ),
                    None,
                ))
            })
            .child(g::setting_row(
                "Game mode",
                None,
                Some(gamemode.into_any_element()),
            ))
            .child(g::setting_row(
                "Difficulty",
                None,
                Some(difficulty.into_any_element()),
            ))
            .child(
                div()
                    .px(px(16.))
                    .pt(px(8.))
                    .child(g::card_heading("Rules")),
            )
            .child(rules)
            .child(g::setting_row_stacked(
                "Limits",
                None,
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(14.))
                    .child(field_width(self.max_players.clone(), 130.))
                    .child(field_width(self.view_distance.clone(), 130.))
                    .child(field_width(self.simulation_distance.clone(), 150.))
                    .into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .px(px(16.))
                    .pb(px(16.))
                    .child(
                        g::button(
                            "save-properties",
                            "Save server properties",
                            g::Kind::Primary,
                        )
                        .on_click(
                            cx.listener(|this, _, _, cx| this.save_server_properties(cx)),
                        ),
                    ),
            );

        let runtime = panel_card()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .child(g::card_heading("This device's runtime"))
                    .child(g::card_note(
                        "The port players reach through the bridge, the Java heap, and the server's message of the day.",
                    )),
            )
            .child(g::setting_row_stacked(
                "Server port",
                None,
                field_width(self.server_port.clone(), 190.).into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "RAM (MB)",
                None,
                field_width(self.world_ram.clone(), 190.).into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "MOTD",
                None,
                self.motd.clone().into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .px(px(16.))
                    .pb(px(16.))
                    .child(
                        g::button("save-prefs", "Save runtime settings", g::Kind::Primary)
                            .on_click(cx.listener(|this, _, _, cx| this.save_prefs(cx))),
                    ),
            );

        let files = panel_card().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.))
                .px(px(16.))
                .py(px(16.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .min_w_0()
                        .child(
                            g::text(15., FontWeight::SEMIBOLD, ink::FULL)
                                .truncate()
                                .child(world.record.repo_full_name.clone()),
                        )
                        .child(
                            g::text(13., FontWeight::NORMAL, ink::QUIET)
                                .child(format!("Minecraft {}", world.config.minecraft_version)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            g::button("copy-world-path", "Copy path", g::Kind::Ghost).on_click(
                                cx.listener({
                                    let path = world.record.repo_full_name.clone();
                                    move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            path.clone(),
                                        ));
                                    }
                                }),
                            ),
                        )
                        .child(
                            g::button("open-world-github", "Open on GitHub", g::Kind::Ghost)
                                .on_click(cx.listener({
                                    let url = github_url.clone();
                                    move |this, _, _, _| this.open_url(url.clone())
                                })),
                        )
                        .child(
                            g::button("open-world-files", "Open local files", g::Kind::Secondary)
                                .on_click(cx.listener(|this, _, _, _| this.open_world_folder())),
                        ),
                ),
        );

        let mut danger = panel_card()
            .child(
                div().px(px(16.)).pt(px(16.)).child(
                    g::text(15., FontWeight::SEMIBOLD, ink::FULL)
                        .text_color(g::danger())
                        .child("Danger zone"),
                ),
            )
            .child(g::setting_row(
                "Delete local copy",
                Some(
                    div()
                        .child(if local_changes {
                            "Sync (rebase + push) or discard local changes first. The GitHub world and its history stay untouched."
                        } else {
                            "The GitHub world and its history stay untouched."
                        })
                        .into_any_element(),
                ),
                Some(
                    danger_button(
                        "delete-local",
                        if self.confirm_delete {
                            "Confirm delete"
                        } else {
                            "Delete local copy"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.delete_local_copy(cx)))
                    .into_any_element(),
                ),
            ));
        if is_owner {
            danger = danger.child(g::setting_row(
                "Delete GitHub repository",
                Some(
                    div()
                        .child("Permanently deletes the private repository and this local copy.")
                        .into_any_element(),
                ),
                Some(
                    danger_button(
                        "delete-repository",
                        if self.confirm_repo_delete {
                            "Confirm delete repository"
                        } else {
                            "Delete repository"
                        },
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.delete_repository(cx)))
                    .into_any_element(),
                ),
            ));
        }

        let version = if can_change_version {
            Some(self.server_version_card(cx, &world))
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(12.))
            .when(is_owner, |d| d.child(identity))
            .children(version)
            .child(properties)
            .child(runtime)
            .child(files)
            .children(changes)
            .child(danger)
    }

    /// Card for the optional `repo:invite` OAuth session. Hidden until a client ID is configured.
    fn invite_auth_card(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.invite_auth.configured {
            return None;
        }
        let connected = self.invite_auth.connected.clone();
        let current = self.invite_auth_is_current();
        if let Some(code) = self.invite_auth.device_code.clone() {
            return Some(
                tile()
                    .gap(px(8.))
                    .child(g::card_heading("Turn on private invite sync"))
                    .child(g::card_note(
                        "GitHub App tokens cannot see invitations to private repos before you accept. Enter this code at github.com/login/device to let Syncraft list them for you.",
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(
                                g::text(26., FontWeight::SEMIBOLD, ink::FULL)
                                    .font_family(g::MONO)
                                    .child(code.user_code),
                            )
                            .child(
                                g::button("copy-invite-auth-code", "Copy code", g::Kind::Secondary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.copy_invite_auth_code(cx)
                                    })),
                            )
                            .child(
                                g::button("open-invite-auth", "Open GitHub", g::Kind::Primary)
                                    .on_click(
                                        cx.listener(|this, _, _, _| this.open_invite_auth_url()),
                                    ),
                            ),
                    )
                    .children(code_countdown(self.invite_auth.expires_at).map(|text| {
                        g::text(12., FontWeight::NORMAL, ink::DIM).child(text)
                    })),
            );
        }
        if connected.is_some() && current {
            let login = connected
                .as_ref()
                .map(|user| user.login.clone())
                .unwrap_or_default();
            return Some(
                tile()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .child(
                                g::text(13., FontWeight::NORMAL, ink::NOTE).child(format!(
                                    "Private invite sync is on for @{login}."
                                )),
                            )
                            .child(
                                g::button("disconnect-invite-auth", "Disconnect", g::Kind::Ghost)
                                    .on_click(cx.listener(|this, _, _, _| {
                                        this.disconnect_invite_auth()
                                    })),
                            ),
                    )
                    .child(g::card_note(
                        "Private world invitations now appear here automatically, before you accept them.",
                    )),
            );
        }
        let detail = match &connected {
            Some(old) => format!(
                "Connected as @{}, but you are signed in as @{}. Reconnect to list this account's private invitations.",
                old.login,
                self.user.as_ref().map(|u| u.login.clone()).unwrap_or_default()
            ),
            None => "GitHub App tokens cannot see invitations to private repos before you accept. Connect an invitation-only token to list them here automatically.".to_string(),
        };
        Some(
            tile().gap(px(8.)).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(g::card_heading("Private invites"))
                            .child(g::card_note(detail)),
                    )
                    .child(
                        g::button(
                            "connect-invite-auth",
                            if self.invite_auth.starting {
                                "Connecting…"
                            } else {
                                "Turn on private invites"
                            },
                            g::Kind::Primary,
                        )
                        .flex_none()
                        .on_click(cx.listener(|this, _, _, _| this.start_invite_auth())),
                    ),
            ),
        )
    }

    fn requests_page(&mut self, cx: &mut Context<Self>) -> Div {
        let requests = self.invitations.clone();
        let worlds = self.worlds.clone();
        let incoming: Vec<_> = self
            .incoming
            .iter()
            .filter(|invite| self.incoming_is_for_current_user(invite))
            .filter(|invite| {
                !requests
                    .iter()
                    .any(|request| request.repo_full_name == invite.repo_full_name)
            })
            .filter(|invite| {
                !worlds
                    .iter()
                    .any(|world| world.record.repo_full_name == invite.repo_full_name)
            })
            .cloned()
            .collect();
        let mut page = div().flex().flex_col().w_full().gap(px(0.)).child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(16.))
                .child(g::page_head(
                    "Requests",
                    "Private world requests from your friends. Accepting adds the world and links your device.",
                ))
                .child(
                    div().mb(px(28.)).child(
                        g::button("refresh-requests", "Refresh", g::Kind::Secondary)
                            .on_click(cx.listener(|this, _, _, _| this.refresh_invites())),
                    ),
                ),
        );
        if let Some(card) = self.invite_auth_card(cx) {
            page = page.child(div().mb(px(12.)).child(card));
        }
        page = page.child(
            div().mb(px(12.)).child(
                tile()
                    .gap(px(8.))
                    .child(g::card_heading("Have an invite link?"))
                    .child(g::card_note(
                        "If a friend invited you but no request appears here, paste the syncraft:invite link they sent. Their Syncraft must stay open while this fetches.",
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(self.link_input.clone()),
                            )
                            .child(
                                g::button("add-invite-link", "Add request", g::Kind::Primary)
                                    .h(px(44.))
                                    .flex_none()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.fetch_invite_link(cx)
                                    })),
                            ),
                    ),
            ),
        );
        if let Some(url) = self.browser_url.clone() {
            page = page.child(
                div().mb(px(12.)).child(notice(
                    "GitHub needs one browser approval",
                    format!("Open {url}, accept the invitation, then press I approved."),
                    Tone::Accent(g::look().accent_soft),
                    Some(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                g::button("open-invite", "Open invitation", g::Kind::Secondary)
                                    .on_click(cx.listener({
                                        let url = url.clone();
                                        move |this, _, _, _| this.open_url(url.clone())
                                    })),
                            )
                            .child(
                                g::button("approved-invite", "I approved", g::Kind::Primary)
                                    .on_click(cx.listener(|this, _, _, _| this.import_invited())),
                            )
                            .into_any_element(),
                    ),
                )),
            );
        }
        if !incoming.is_empty() {
            let mut links = panel_card().child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(12.))
                    .pt(px(4.))
                    .pb(px(8.))
                    .child(g::text(13., FontWeight::NORMAL, ink::NOTE).child(
                        if incoming.len() == 1 {
                            "1 link request".to_string()
                        } else {
                            format!("{} link requests", incoming.len())
                        },
                    ))
                    .child(
                        g::text(12., FontWeight::NORMAL, ink::DIM)
                            .font_family(g::MONO)
                            .child("INVITE LINKS"),
                    ),
            );
            for invite in incoming.into_iter() {
                let repo = invite.repo_full_name.clone();
                let world = if invite.world_name.is_empty() {
                    "Syncraft world".to_string()
                } else {
                    invite.world_name.clone()
                };
                let inviter = if invite.inviter.is_empty() {
                    "a friend".to_string()
                } else {
                    format!("@{}", invite.inviter)
                };
                let addressed_to = if invite.invitee.is_empty() {
                    String::new()
                } else {
                    format!(" · for @{}", invite.invitee)
                };
                let waiting = self
                    .link_review
                    .as_ref()
                    .is_some_and(|(_, pending)| pending == &repo);
                let review = invite.clone();
                let check = invite.clone();
                links = links.child(
                    g::list_row(format!("link-{repo}"), false)
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(36.))
                                .rounded(px(9.))
                                .bg(g::white(fill::BUTTON))
                                .child(g::icon("link-01", 18., g::white(ink::STRONG))),
                        )
                        .child(g::list_text(
                            repo.clone(),
                            format!("{world} · requested by {inviter}{addressed_to}"),
                        ))
                        .child(
                            g::button(
                                format!("review-link-{repo}"),
                                "Review on GitHub",
                                g::Kind::Secondary,
                            )
                            .on_click(
                                cx.listener(move |this, _, _, _| this.review_link(review.clone())),
                            ),
                        )
                        .child(
                            g::button(
                                format!("check-link-{repo}"),
                                if waiting {
                                    "Checking…"
                                } else {
                                    "Check acceptance"
                                },
                                g::Kind::Primary,
                            )
                            .on_click(
                                cx.listener(move |this, _, _, _| this.check_link(check.clone())),
                            ),
                        ),
                );
            }
            page = page.child(div().mb(px(12.)).child(links));
        }
        let mut panel = panel_card().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(12.))
                .pt(px(4.))
                .pb(px(8.))
                .child(
                    g::text(13., FontWeight::NORMAL, ink::NOTE).child(if requests.len() == 1 {
                        "1 request".to_string()
                    } else {
                        format!("{} requests", requests.len())
                    }),
                )
                .child(
                    g::text(12., FontWeight::NORMAL, ink::DIM)
                        .font_family(g::MONO)
                        .child("GITHUB INVITATIONS"),
                ),
        );
        if requests.is_empty() {
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(16.))
                    .py(px(48.))
                    .child(
                        g::text(14., FontWeight::NORMAL, ink::NOTE)
                            .max_w(px(440.))
                            .child("No GitHub invitations. If a friend sent you an invite link, paste it above."),
                    ),
            );
        }
        for (index, invite) in requests.into_iter().enumerate() {
            let accept = invite.clone();
            let id = invite.id;
            let inviter = if invite.inviter.is_empty() {
                invite.owner.clone()
            } else {
                invite.inviter.clone()
            };
            panel = panel.child(
                g::list_row(format!("invite-{index}"), false)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(36.))
                            .rounded(px(9.))
                            .bg(g::white(fill::BUTTON))
                            .child(g::icon("earth", 18., g::white(ink::STRONG))),
                    )
                    .child(g::list_text(
                        invite.repo_full_name.clone(),
                        format!("Requested by {inviter}"),
                    ))
                    .child(
                        g::button(format!("decline-{id}"), "Decline", g::Kind::Ghost)
                            .on_click(cx.listener(move |this, _, _, _| this.decline_invite(id))),
                    )
                    .child(
                        g::button(format!("accept-{id}"), "Accept", g::Kind::Primary).on_click(
                            cx.listener(move |this, _, _, _| this.accept_invite(accept.clone())),
                        ),
                    ),
            );
        }
        page.child(panel)
    }

    /// One of the two sliders under the frosted-glass switch: a 208 px track and its value.
    fn glass_slider(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        kind: GlassSlider,
        value: u8,
        max: u8,
        suffix: &'static str,
    ) -> Div {
        let area = match kind {
            GlassSlider::Frost => self.frost_track.clone(),
            GlassSlider::Transparency => self.transparency_track.clone(),
            GlassSlider::Blur => self.blur_track.clone(),
        };
        let fraction = (value as f32 / max as f32).clamp(0., 1.);
        let track = div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .w(px(208.))
            .h(px(24.))
            .cursor_pointer()
            .child(
                canvas(move |bounds, _, _| area.set(Some(bounds)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(g::white(0.12))
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(fraction))
                            .rounded_full()
                            .bg(g::accent_soft()),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(fraction * (208. - 16.)))
                    .size(px(16.))
                    .rounded_full()
                    .bg(g::paper()),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.start_glass_slider(kind, ev.position, cx);
                }),
            )
            .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                if ev.pressed_button == Some(MouseButton::Left) && this.glass_dragging == Some(kind)
                {
                    this.pick_glass_slider(kind, ev.position, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.finish_glass_slider(kind, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.finish_glass_slider(kind, cx)),
            );
        div().flex().items_center().gap(px(16.)).child(track).child(
            g::text(13., FontWeight::NORMAL, 0.6)
                .w(px(56.))
                .text_right()
                .child(format!("{value}{suffix}")),
        )
    }

    fn settings_page(&mut self, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity();
        let modes = g::segments(
            "appearance",
            &[
                (ThemeMode::System, "System"),
                (ThemeMode::Light, "Light"),
                (ThemeMode::Dark, "Dark"),
            ],
            self.theme_mode,
            move |mode, _, cx| {
                entity.update(cx, |this, cx| {
                    this.set_theme(mode, cx);
                });
            },
        );
        let mut swatches = div().flex().items_center().gap(px(8.)).flex_wrap();
        for (index, accent) in [
            Accent::Purple,
            Accent::Blue,
            Accent::Teal,
            Accent::Orange,
            Accent::Rose,
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.config.accent == accent;
            let c = g::color(g::accent_rgb(accent));
            swatches = swatches.child(
                div()
                    .id(("accent", index))
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded_full()
                    .cursor_pointer()
                    .bg(g::white(if active { fill::BUTTON } else { 0.02 }))
                    .border_2()
                    .border_color(if active {
                        g::white(0.6)
                    } else {
                        gpui::transparent_black()
                    })
                    .child(div().size(px(18.)).rounded_full().bg(c))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_accent(accent, cx);
                    })),
            );
        }
        let frost_control = self.glass_slider(
            cx,
            "frost-slider",
            GlassSlider::Frost,
            self.config.frost,
            100,
            "%",
        );
        let transparency_control = self.glass_slider(
            cx,
            "transparency-slider",
            GlassSlider::Transparency,
            self.config.transparency,
            100,
            "%",
        );
        let blur_control = self.glass_slider(
            cx,
            "blur-slider",
            GlassSlider::Blur,
            self.config.blur,
            100,
            "",
        );
        let frost_switch = g::switch("frosted-glass", self.config.frosted_glass).on_click(
            cx.listener(|this, _, _, cx| {
                let on = !this.config.frosted_glass;
                this.set_frosted_glass(on, cx);
            }),
        );
        let appearance = panel_card()
            .child(g::setting_row(
                "Appearance",
                Some(
                    div()
                        .child("Dark, light, or whatever this computer uses.")
                        .into_any_element(),
                ),
                Some(modes.into_any_element()),
            ))
            .child(g::setting_row(
                "Accent",
                Some(
                    div()
                        .child("The one accent: the main action, links and focus.")
                        .into_any_element(),
                ),
                Some(swatches.into_any_element()),
            ))
            .child(g::setting_row(
                "Frosted glass",
                Some(
                    div()
                        .child(
                            "Translucent frosted panels with a see-through window behind. Off keeps the plain look.",
                        )
                        .into_any_element(),
                ),
                Some(frost_switch.into_any_element()),
            ))
            .when(self.config.frosted_glass, |card| {
                card.child(g::setting_row(
                    "Frost",
                    Some(
                        div()
                            .child("How milky the frosted panels are.")
                            .into_any_element(),
                    ),
                    Some(frost_control.into_any_element()),
                ))
                .child(g::setting_row(
                    "Transparency",
                    Some(
                        div()
                            .child(
                                "How transparent the app is. 0 is opaque; 100 lets the windows behind show through completely.",
                            )
                            .into_any_element(),
                    ),
                    Some(transparency_control.into_any_element()),
                ))
                .child(g::setting_row(
                    "Blur",
                    Some(
                        div()
                            .child(
                                "How strongly the windows behind are blurred. 0 keeps them sharp; higher values blur more.",
                            )
                            .into_any_element(),
                    ),
                    Some(blur_control.into_any_element()),
                ))
            });
        let device = panel_card()
            .child(
                div()
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .child(g::card_heading("This device")),
            )
            .child(g::setting_row_stacked(
                "Device name",
                Some(
                    div()
                        .child("The name other members see when this device hosts.")
                        .into_any_element(),
                ),
                field_width(self.device_name.clone(), 280.).into_any_element(),
            ))
            .child(g::setting_row_stacked(
                "Force takeover after hours",
                Some(
                    div()
                        .child("A host lock older than this can be taken over.")
                        .into_any_element(),
                ),
                field_width(self.force_hours.clone(), 190.).into_any_element(),
            ))
            .child(
                div().flex().justify_end().px(px(16.)).pb(px(16.)).child(
                    g::button("save-device", "Save device settings", g::Kind::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.save_device(cx))),
                ),
            );
        let port = DEFAULT_SERVER_PORT;
        let owners = self.port_owners.clone();
        let own_pid = std::process::id();
        let by_self = owners.iter().any(|o| o.pid == own_pid);
        let hosting = self.is_hosting();
        let occupied = !owners.is_empty();
        let owner_text = owners
            .iter()
            .map(|o| format!("{} (PID {})", o.name, o.pid))
            .collect::<Vec<_>>()
            .join(", ");
        let (port_tone, port_status) = if self.port_checking {
            (Tone::Busy, format!("Checking port {port}…"))
        } else if !self.port_checked {
            (Tone::Off, format!("Port {port} has not been checked"))
        } else if self.port_error.is_some() {
            (Tone::Warn, format!("Could not check port {port}"))
        } else if !occupied {
            (Tone::Live, format!("Port {port} is free"))
        } else if by_self {
            (
                Tone::Warn,
                format!("Port {port} is used by Syncraft itself (PID {own_pid})"),
            )
        } else {
            (Tone::Warn, format!("Port {port} is used by {owner_text}"))
        };
        let port_warning = if !occupied {
            None
        } else if hosting {
            Some(format!(
                "Syncraft is hosting on port {port}. Stop hosting first; this button never stops Syncraft's own server."
            ))
        } else if by_self {
            Some(format!(
                "Syncraft itself is holding port {port}. Stop hosting or the bridge instead of freeing it."
            ))
        } else if self.confirm_free_port {
            Some(format!(
                "Click Confirm free port to terminate {owner_text} and free port {port}. This cannot be undone."
            ))
        } else {
            Some(format!(
                "Freeing port {port} terminates whichever process is listening on it. Save anything that process is running first. This cannot be undone."
            ))
        };
        let port_note = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(g::dot(port_tone))
                    .child(g::text(13., FontWeight::NORMAL, 0.7).child(port_status)),
            )
            .children(self.port_error.clone().map(|err| {
                g::text(12.5, FontWeight::NORMAL, 1.)
                    .text_color(g::danger())
                    .child(err)
            }));
        let check = if self.port_checking {
            g::quiet("check-port", "Checking…", 36.)
                .opacity(0.5)
                .cursor_default()
        } else {
            g::quiet("check-port", "Check again", 36.).on_click(cx.listener(|this, _, _, cx| {
                this.refresh_port();
                cx.notify();
            }))
        };
        let tip_text = port_warning.clone().unwrap_or_else(|| {
            if self.port_checking {
                format!("Checking who owns port {port}…")
            } else if !self.port_checked {
                format!("Check the port to see who owns {port}.")
            } else {
                format!("Port {port} is free. Nothing is listening on it.")
            }
        });
        let tip_warn = port_warning.is_some();
        let port_info = g::icon_button(
            "port-info",
            "information-circle",
            32.,
            16.,
            radius::CONTROL,
            false,
        )
        .tooltip(move |_, cx| {
            cx.new(|_| Tip {
                text: tip_text.clone(),
                warn: tip_warn,
                width: 340.,
            })
            .into()
        });
        let mut port_actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(port_info)
            .child(check);
        if occupied && !by_self && !hosting && !self.port_checking {
            port_actions = port_actions.child(
                danger_button(
                    "free-port",
                    if self.confirm_free_port {
                        "Confirm free port".to_string()
                    } else {
                        format!("Free port {port}")
                    },
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.confirm_free_port {
                        this.free_port();
                    } else {
                        this.confirm_free_port = true;
                    }
                    cx.notify();
                })),
            );
        }
        let port_card = panel_card()
            .child(
                div()
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(g::card_heading("Server port"))
                    .child(g::card_note(format!(
                        "Minecraft and the local bridge use port {port}."
                    ))),
            )
            .child(g::setting_row(
                format!("Port {port}"),
                Some(port_note.into_any_element()),
                Some(port_actions.into_any_element()),
            ));

        let auto_update_switch = g::switch("auto-update-check", self.config.auto_update_check)
            .on_click(cx.listener(|this, _, _, cx| {
                let on = !this.config.auto_update_check;
                this.set_auto_update_check(on, cx);
            }));
        let update_status = update_status_text(&self.update);
        let update_note = format!(
            "Installed v{} · {} · {} install · {update_status}",
            env!("CARGO_PKG_VERSION"),
            last_checked_label(self.update.last_checked.as_deref()),
            self.update.install_kind.label(),
        );
        let check_button = if self.update.state == UpdateState::Checking {
            loading_button("check-update", "Checking…").into_any_element()
        } else {
            g::button("check-update", "Check now", g::Kind::Secondary)
                .on_click(cx.listener(|this, _, _, _| this.check_update()))
                .into_any_element()
        };
        let updates = panel_card()
            .child(
                div()
                    .px(px(16.))
                    .pt(px(16.))
                    .pb(px(4.))
                    .child(g::card_heading("Updates")),
            )
            .child(g::setting_row(
                "Check automatically",
                Some(
                    div()
                        .child(
                            "Look for a signed Syncraft release about 10 seconds after launch and every 6 hours. Off makes no update requests.",
                        )
                        .into_any_element(),
                ),
                Some(auto_update_switch.into_any_element()),
            ))
            .child(g::setting_row(
                "Check now",
                Some(div().child(update_note).into_any_element()),
                Some(check_button),
            ));

        let data_dir = self
            .health
            .as_ref()
            .map(|h| h.data_dir.to_string_lossy().to_string())
            .unwrap_or_default();
        let data = panel_card().child(g::setting_row(
            "Data folder",
            Some(
                div()
                    .child(
                        g::text(13., FontWeight::NORMAL, ink::BODY)
                            .font_family(g::MONO)
                            .truncate()
                            .child(data_dir.clone()),
                    )
                    .into_any_element(),
            ),
            Some(
                g::button("open-folder", "Open folder", g::Kind::Secondary)
                    .on_click(cx.listener({
                        let data_dir = data_dir.clone();
                        move |this, _, _, _| this.open_path(data_dir.clone())
                    }))
                    .into_any_element(),
            ),
        ));
        let about = panel_card().child(g::setting_row(
            "Syncraft",
            Some(
                div()
                    .child("Private worlds, together. Versioned on GitHub, bridged over iroh.")
                    .into_any_element(),
            ),
            Some(
                g::text(13., FontWeight::NORMAL, ink::QUIET)
                    .font_family(g::MONO)
                    .child(format!("v{}", env!("CARGO_PKG_VERSION")))
                    .into_any_element(),
            ),
        ));
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(12.))
            .child(g::page_head(
                "Settings",
                "Per-device appearance and runtime preferences. GitHub account controls are in the account menu.",
            ))
            .child(appearance)
            .child(port_card)
            .child(device)
            .child(data)
            .child(updates)
            .child(about)
    }
}

fn busy_card(label: String, close: impl IntoElement) -> AnyElement {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    label.hash(&mut hasher);
    let key = hasher.finish() as usize;
    g::float(20.)
        .w_full()
        .px(px(16.))
        .py(px(12.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            g::text(13., FontWeight::NORMAL, ink::FULL)
                .flex_1()
                .min_w_0()
                .text_color(g::white(ink::FULL))
                .child(label),
        )
        .child(close)
        .with_animation(
            ElementId::named_usize("toast", key),
            g::eased(g::POP),
            |d, p| d.relative().opacity(p).top(px(g::POP_RISE * (1. - p))),
        )
        .into_any_element()
}

impl Render for SyncraftApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_theme(window, cx);
        g::set_look(self.theme.look);
        g::set_light(!self.theme.dark);
        g::set_frosted(
            self.config.frosted_glass,
            self.config.frost as f32 / 100.,
            self.config.transparency as f32 / 100.,
        );
        let background = if !self.config.frosted_glass || self.config.transparency == 0 {
            gpui::WindowBackgroundAppearance::Opaque
        } else if self.config.blur == 0 {
            // 0 means the windows behind stay sharp.
            gpui::WindowBackgroundAppearance::Transparent
        } else {
            gpui::WindowBackgroundAppearance::Blurred
        };
        if self.window_background != Some(background) {
            window.set_background_appearance(background);
            self.window_background = Some(background);
        }
        if background == gpui::WindowBackgroundAppearance::Blurred {
            let size = window.viewport_size();
            let key = (
                self.config.blur,
                f32::from(size.width),
                f32::from(size.height),
            );
            if self.window_blur != Some(key) {
                // GPUI gives the blurred window background one fixed system radius. Push the
                // slider's strength into the native backdrop so adjacent values differ smoothly.
                // The effect view builds its backdrop layer lazily, so a bounded frame retry
                // waits for it instead of depending on an unrelated repaint.
                self.window_blur = Some(key);
                let blur = self.config.blur;
                if !window_blur::set_backdrop_blur_radius(window, blur) {
                    window.on_next_frame(move |window, _| {
                        window_blur::retry_backdrop_blur_radius(window, blur, 8);
                    });
                }
            }
        } else {
            self.window_blur = None;
        }
        let wide = f32::from(window.viewport_size().width) >= 1280.;
        let root_background = if self.config.frosted_glass && self.config.transparency > 0 {
            gpui::transparent_black()
        } else {
            g::page()
        };
        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .font_family(g::FONT)
            .text_color(g::white(ink::FULL))
            .bg(root_background)
            .child(g::app_background());
        // On a Wayland compositor that leaves the frame to the client, the title bar and the
        // resize handles are the app's to draw. Close runs the app's close-to-menu-bar path
        // directly (see `crate::chrome::render`); ⌘Q/Ctrl+Q and the tray's Quit are the ways to
        // end the process.
        if let Some(bar) = crate::chrome::render(
            window,
            cx.listener(|this, _, window, cx| {
                if !this.close_or_quit(window, cx) {
                    this.request_quit();
                }
            }),
        ) {
            root = root.child(bar);
        }
        if self.screen == Screen::Login {
            root = root.child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .p(px(24.))
                    .child(self.login_page(cx).with_animation(
                        ElementId::Name("login-page".into()),
                        g::eased(g::POP),
                        |d, p| d.relative().opacity(p).top(px(g::POP_RISE * (1. - p))),
                    )),
            );
        } else {
            let sidebar = self.glass_sidebar(cx);
            let topbar = self.glass_topbar(cx, wide);
            let page = self.page(cx);
            root = root.child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(sidebar)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .child(topbar)
                            .child(page),
                    ),
            );
        }
        if let Some(handles) = crate::chrome::resize_handles(window) {
            root = root.child(handles);
        }
        if let Some(overlay) = self.status_overlay(cx, wide) {
            root = root.child(overlay);
        }
        if let Some(menu) = self.glass_account_menu(window, cx) {
            root = root.child(menu);
        }
        if let Some(dialog) = self.update_dialog(cx) {
            root = root.child(dialog);
        }
        if let Some(dialog) = self.quit_dialog(cx) {
            root = root.child(dialog);
        }
        root.into_any_element()
    }
}
