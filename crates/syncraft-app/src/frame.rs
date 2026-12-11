//! The glass look's frame: the sidebar plate with the worlds, the top bar's glass tab strip, the
//! player's chip, Settings and the menus they open. Sizes and motion follow the glass
//! proportions: a 248 px sidebar 14 px from the window's edges, a top bar padded 32 px across and
//! 14 px down, a 4 px glass strip around 36 px tabs.

use gpui::{Context, Div, FontWeight, ObjectFit, Transformation, Window, div, img, prelude::*, px};
use syncraft_core::models::ServerPhase;

use crate::assets::LOGO_MAIN;
use crate::glass::{self as g, Tone, fill, ink, radius};
use crate::state::{Screen, SyncraftApp};

/// The sidebar's width and its distance from the window's edges.
pub const SIDEBAR: f32 = 248.;
pub const MARGIN: f32 = 14.;
/// How far below the top bar the pages' scroll area starts, as the design's
/// `glass::CONTENT_INSET`.
pub const CONTENT_INSET: f32 = 14.;

fn initial(name: &str) -> String {
    name.chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default()
}

/// A world's tile, the design's `ColorTile`: its initial on the accent, round at 26 %.
pub fn world_tile(name: &str, size: f32) -> Div {
    let letter = (size * 0.46).round();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px((size * 0.26).round()))
        .bg(g::color(g::look().accent))
        .font_family(if letter >= 40. {
            g::DISPLAY_FONT
        } else {
            g::HEADING_FONT
        })
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(letter))
        .line_height(px(letter))
        .text_color(g::color(g::look().on_accent))
        .child(initial(name))
}

fn world_state(app: &SyncraftApp, card: &syncraft_core::events::WorldCard) -> (Tone, String) {
    if let Some(lock) = &card.lock {
        if app
            .user
            .as_ref()
            .is_some_and(|u| lock.holder.eq_ignore_ascii_case(&u.login))
        {
            return (Tone::Live, "Hosting by you".into());
        }
        if card.server.phase == ServerPhase::Running {
            return (
                Tone::Accent(g::look().accent_soft),
                format!("Hosted by {}", lock.holder),
            );
        }
        return (Tone::Warn, format!("Hosted by {}", lock.holder));
    }
    if card.server.phase == ServerPhase::Running {
        return (Tone::Live, "Running".into());
    }
    if card.local_copy {
        (Tone::Off, "Idle".into())
    } else {
        (Tone::Off, "Join mode".into())
    }
}

impl SyncraftApp {
    /// The glass sidebar: a plate 248 wide, 14 from the window's edges, holding the worlds, the
    /// requests and the launcher's own line at its foot.
    pub fn glass_sidebar(&mut self, cx: &mut Context<Self>) -> Div {
        let selected = self.selected.clone();
        let requests = self.request_count();
        let user = self.user.as_ref().map(|u| u.login.clone());
        let add = g::icon_button("add-world", "plus-sign", 36., 16., radius::CONTROL, false)
            .on_click(cx.listener(|this, _, _, cx| this.go(Screen::NewWorld, cx)));
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(16.))
            .pt(px(16.))
            .pb(px(8.))
            .child(g::text(13., FontWeight::MEDIUM, ink::NOTE).child("Worlds"))
            .child(add);

        let mut list = div()
            .id("side-worlds")
            .flex()
            .flex_col()
            .gap(px(4.))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(10.));
        for card in self.worlds.clone() {
            let id = card.record.repo_name.clone();
            let open = selected.as_deref() == Some(id.as_str());
            let (tone, state) = world_state(self, &card);
            let name = card.record.name.clone();
            let open_id = id.clone();
            list = list.child(
                g::row(format!("side-world-{id}"), open, 8.)
                    .child(world_tile(&name, 38.))
                    .child(g::row_text(name, (tone, state)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_world(open_id.clone(), cx);
                    })),
            );
        }
        let mut foot = div()
            .flex()
            .flex_col()
            .flex_none()
            .px(px(12.))
            .pt(px(16.))
            .pb(px(12.));

        // The requests, as one more section in the design's sidebar pattern.
        list = list.child(
            g::text(12., FontWeight::MEDIUM, ink::DIM)
                .px(px(8.))
                .pt(px(16.))
                .pb(px(6.))
                .child("Sync"),
        );
        let requests_row = g::row("side-requests", self.screen == Screen::Requests, 8.)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(38.))
                    .rounded(px(radius::CONTROL))
                    .bg(g::white(fill::BUTTON))
                    .child(g::icon("user-multiple-02", 18., g::white(ink::STRONG))),
            )
            .child(g::row_text(
                "Requests",
                (
                    if requests > 0 {
                        Tone::Accent(g::look().accent_soft)
                    } else {
                        Tone::Off
                    },
                    if requests == 0 {
                        "Nothing pending".into()
                    } else if requests == 1 {
                        "1 pending".into()
                    } else {
                        format!("{requests} pending")
                    },
                ),
            ))
            .on_click(cx.listener(|this, _, _, cx| this.go(Screen::Requests, cx)));
        list = list.child(requests_row);

        let mut footer_right = div().flex().flex_col().items_start().gap(px(4.));
        if let Some(login) = &user {
            let url = format!("https://github.com/{login}");
            footer_right = footer_right.child(
                div()
                    .id("side-github")
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(26.))
                    .rounded(px(radius::CONTROL))
                    .cursor_pointer()
                    .text_color(g::white(ink::SOFT))
                    .hover(|s| s.text_color(g::white(ink::FULL)))
                    .child(g::icon("github", 16., g::white(ink::SOFT)))
                    .child(
                        div()
                            .font_family(g::FONT)
                            .text_size(px(15.))
                            .child("GitHub"),
                    )
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        footer_right = footer_right.child(
            g::text(14., FontWeight::NORMAL, ink::DIM)
                .id("launcher-version")
                .child(format!("Syncraft (beta) {}", env!("CARGO_PKG_VERSION"))),
        );
        if self.update.has_update() && !self.update_deferred && !self.update.forced {
            footer_right = footer_right.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(g::dot(Tone::Accent(g::look().accent_soft)))
                    .child(g::text(12.5, FontWeight::NORMAL, ink::DIM).child(
                        match self.update.available.as_deref() {
                            Some(version) => format!("Update to {version}"),
                            None => "Update available".to_string(),
                        },
                    )),
            );
        }
        foot = foot.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    img(LOGO_MAIN)
                        .flex_none()
                        .size(px(56.))
                        .rounded(px(14.))
                        .object_fit(ObjectFit::Contain),
                )
                .child(footer_right),
        );

        g::plate(radius::PANEL)
            .flex()
            .flex_col()
            .flex_none()
            .w(px(SIDEBAR))
            .my(px(MARGIN))
            .ml(px(MARGIN))
            .overflow_hidden()
            .child(header)
            .child(list)
            .child(foot)
    }

    /// The glass top bar: the pages in a glass strip, the busy line, the player and Settings.
    pub fn glass_topbar(&mut self, cx: &mut Context<Self>, show_busy: bool) -> Div {
        let mut tabs = div().flex().items_center().gap(px(4.)).min_w_0();
        for (screen, label) in [
            (Screen::Home, "Worlds"),
            (Screen::NewWorld, "New world"),
            (Screen::Requests, "Requests"),
        ] {
            let open =
                self.screen == screen || (screen == Screen::Home && self.screen == Screen::World);
            let mut item = g::tab(format!("nav-{label}"), label, open);
            item = item.on_click(cx.listener(move |this, _, _, cx| {
                if screen == Screen::Requests {
                    this.go(Screen::Requests, cx);
                } else {
                    this.go(screen, cx);
                }
            }));
            tabs = tabs.child(item);
        }
        let strip = g::plate(radius::LARGE)
            .p(px(4.))
            .flex_none()
            .child(tabs.id("nav-pages"));

        let busy = show_busy.then(|| self.busy.clone()).flatten().map(|label| {
            g::text(13., FontWeight::NORMAL, 0.7)
                .flex_1()
                .min_w_0()
                .pl(px(16.))
                .truncate()
                .child(label)
        });

        let account = match &self.user {
            Some(user) => {
                let login = user.login.clone();
                let initial = initial(&login);
                let open = self.account_menu_open;
                let chip =
                    div()
                        .id("account")
                        .relative()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(px(44.))
                        .pl(px(8.))
                        .pr(px(12.))
                        .rounded(px(radius::ROW))
                        .bg(g::white(if open { fill::ACTIVE } else { fill::ROW_HOVER }))
                        .when(!open, |d| d.hover(|s| s.bg(g::white(0.09))))
                        .cursor_pointer()
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(px(26.))
                                .rounded(px(7.))
                                .bg(g::color(g::look().accent))
                                .font_family(g::FONT)
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(g::color(g::look().on_accent))
                                .child(initial),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .max_w(px(150.))
                                .child(
                                    g::text(14., FontWeight::SEMIBOLD, ink::FULL)
                                        .line_height(px(17.))
                                        .truncate()
                                        .child(format!("@{login}")),
                                )
                                .child(
                                    g::text(12., FontWeight::NORMAL, ink::QUIET)
                                        .line_height(px(15.))
                                        .child("GitHub"),
                                ),
                        )
                        .child(
                            g::icon("arrow-down-01", 16., g::white(ink::FAINT))
                                .ml(px(4.))
                                .with_transformation(Transformation::rotate(gpui::radians(
                                    if open { std::f32::consts::PI } else { 0. },
                                ))),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.account_menu_open = !this.account_menu_open;
                            cx.notify();
                        }));
                g::keyboard(chip).into_any_element()
            }
            None => g::button("top-sign-in", "Sign in", g::Kind::Primary)
                .on_click(cx.listener(|this, _, _, _| this.start_login()))
                .into_any_element(),
        };

        let settings = g::icon_button(
            "nav-settings",
            "sliders-horizontal",
            40.,
            19.,
            radius::CONTROL,
            self.screen == Screen::Settings,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            if this.screen == Screen::Settings {
                this.go(Screen::Home, cx);
            } else {
                this.go(Screen::Settings, cx);
            }
        }));

        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(12.))
            .px(px(32.))
            .pt(px(14.))
            .child(strip)
            .children(busy)
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(account)
                    .child(settings),
            )
    }

    /// The menu under the player's chip (`Switch player` in the design): the account, its
    /// settings and Sign out.
    pub fn glass_account_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.account_menu_open {
            return None;
        }
        let user = self.user.as_ref()?;
        let login = user.login.clone();
        let initial = initial(&login);
        let mut menu = g::popover(250.)
            .id("account-menu")
            .occlude()
            .on_mouse_down_out(cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                this.account_menu_open = false;
                this.account_menu_closed_at = Some(event.position);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(10.))
                    .py(px(10.))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(30.))
                            .rounded(px(8.))
                            .bg(g::color(g::look().accent))
                            .font_family(g::FONT)
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(g::color(g::look().on_accent))
                            .child(initial),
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
                                    .child(format!("@{login}")),
                            )
                            .child(g::text(12., FontWeight::NORMAL, ink::FAINT).child("GitHub")),
                    )
                    .child(g::icon("tick-02", 16., g::accent_soft())),
            );
        menu = menu.child(
            g::menu_row("account-profile", "user", "GitHub profile", false).on_click(cx.listener(
                {
                    let login = login.clone();
                    move |this, _, _, _| {
                        this.account_menu_open = false;
                        this.open_url(format!("https://github.com/{login}"));
                    }
                },
            )),
        );
        menu = menu.child(
            g::menu_row(
                "account-settings",
                "sliders-horizontal",
                "GitHub settings",
                false,
            )
            .on_click(cx.listener(|this, _, _, _| {
                this.account_menu_open = false;
                this.open_url(
                    "https://github.com/settings/connections/applications/Iv23li5LAvR6NvPq92G3"
                        .into(),
                );
            })),
        );
        menu = menu.child(
            g::menu_row("account-install", "link-01", "Manage installation", false).on_click(
                cx.listener(|this, _, _, _| {
                    this.account_menu_open = false;
                    this.open_url("https://github.com/settings/installations".into());
                }),
            ),
        );
        menu = menu.child(div().mt(px(4.)).child(
            g::menu_row("account-sign-out", "cancel-01", "Sign out", true).on_click(cx.listener(
                |this, _, _, _| {
                    this.account_menu_open = false;
                    this.logout();
                },
            )),
        ));
        Some(
            div()
                .absolute()
                .top(px(64. + crate::chrome::height(window)))
                .right(px(78.))
                .child(menu),
        )
    }
}
