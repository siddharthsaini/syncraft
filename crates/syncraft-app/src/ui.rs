use gpui::{
    Animation, AnimationExt, Context, ElementId, FontWeight, Hsla, IntoElement, ObjectFit, Render,
    SharedString, Stateful, Window, div, img, prelude::*, px, rgb,
};
use syncraft_core::config::{Accent, FontChoice, ThemeMode, ThemePreset};
use syncraft_core::models::{LockFile, ServerPhase, WorldState};

use crate::assets::{LOGO_DARK, LOGO_LIGHT};
use crate::state::{Screen, SyncraftApp, UiError, WorldTab};
use crate::theme::Theme;
use std::time::Duration;

#[derive(Clone, Copy)]
enum BtnKind {
    Primary,
    Soft,
    Ghost,
    Danger,
}

fn text(size: f32, color: Hsla) -> gpui::Div {
    div().text_size(px(size)).text_color(color)
}

fn title(theme: Theme, size: f32, value: impl Into<SharedString>) -> gpui::Div {
    let family = if theme.font == FontChoice::System && size >= 20.0 {
        crate::theme::FONT_DISPLAY
    } else {
        theme.font_family().unwrap_or(crate::theme::FONT_UI)
    };
    text(size, theme.ink)
        .font_family(family)
        .font_weight(FontWeight::BOLD)
        .line_height(px(size * if size >= 28.0 { 1.05 } else { 1.18 }))
        .child(value.into())
}

fn body(theme: Theme, value: impl Into<SharedString>) -> gpui::Div {
    text(15.0, theme.muted)
        .line_height(px(24.0))
        .child(value.into())
}

fn button(
    theme: Theme,
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: BtnKind,
) -> Stateful<gpui::Div> {
    let (bg, fg, border) = match kind {
        BtnKind::Primary => (theme.accent, theme.on_accent, theme.accent),
        BtnKind::Soft => (theme.panel_hover, theme.ink, theme.border_soft()),
        BtnKind::Ghost => (
            gpui::transparent_black(),
            theme.muted,
            gpui::transparent_black(),
        ),
        BtnKind::Danger => (
            theme.danger.opacity(0.14),
            theme.danger,
            theme.danger.opacity(0.4),
        ),
    };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .h(px(34.0))
        .px(px(14.0))
        .rounded(px(crate::theme::RADIUS_MD))
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .cursor_pointer()
        .rounded(px(crate::theme::RADIUS_MD))
        .hover(move |s| {
            s.bg(if matches!(kind, BtnKind::Primary) {
                theme.accent_soft
            } else if matches!(kind, BtnKind::Ghost) {
                theme.panel_hover
            } else {
                bg.opacity(0.82)
            })
        })
        .child(label.into())
}

fn badge(_theme: Theme, label: impl Into<SharedString>, color: Hsla) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(crate::theme::RADIUS_SM))
        .bg(color.opacity(0.13))
        .border_1()
        .border_color(color.opacity(0.28))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(div().size(px(5.0)).rounded_full().bg(color))
        .child(label.into())
}

fn logo(theme: Theme, size: f32) -> impl IntoElement {
    img(if theme.dark { LOGO_LIGHT } else { LOGO_DARK })
        .w(px(size))
        .h(px(size))
        .flex_none()
        .object_fit(ObjectFit::Contain)
}

fn menu_item(
    theme: Theme,
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(crate::theme::RADIUS_SM))
        .cursor_pointer()
        .rounded(px(crate::theme::RADIUS_MD))
        .text_size(px(12.0))
        .text_color(theme.muted)
        .hover(move |s| s.bg(theme.panel_hover).text_color(theme.ink))
        .child(label)
        .on_click(on_click)
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn accent_swatch(accent: Accent) -> Hsla {
    match accent {
        Accent::Purple => rgb(0x9b7bff).into(),
        Accent::Blue => rgb(0x65b7ff).into(),
        Accent::Teal => rgb(0x51dbc8).into(),
        Accent::Orange => rgb(0xffa45e).into(),
        Accent::Rose => rgb(0xff86b7).into(),
    }
}

fn section_row(theme: Theme, label: &'static str, control: gpui::Div) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(field_label(theme, label))
        .child(control)
}

fn card(theme: Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .p(px(24.0))
        .gap(px(16.0))
        .rounded(px(crate::theme::RADIUS_LG))
        .bg(theme.card())
        .border_1()
        .border_color(theme.border_soft())
}

fn divider(theme: Theme) -> gpui::Div {
    div().w_full().h(px(1.0)).bg(theme.border_soft())
}

fn perf_metric_card(
    theme: Theme,
    label: &'static str,
    value: String,
    detail: String,
    bar: Option<(f32, Hsla)>,
) -> gpui::Div {
    let mut c = card(theme)
        .w(px(350.0))
        .gap(px(8.0))
        .child(
            text(11.0, theme.faint)
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(
            text(20.0, theme.ink)
                .font_weight(FontWeight::BOLD)
                .child(value),
        )
        .child(text(11.5, theme.muted).child(detail));
    if let Some((pct, color)) = bar {
        c = c.child(
            div()
                .w_full()
                .h(px(6.0))
                .rounded_full()
                .bg(theme.panel_hover)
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
    c
}

fn setting_checkbox(
    theme: Theme,
    id: impl Into<ElementId>,
    label: &'static str,
    checked: bool,
) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(0.0))
        .cursor_pointer()
        .rounded(px(crate::theme::RADIUS_MD))
        .bg(if checked {
            theme.accent.opacity(0.14)
        } else {
            theme.page_deep
        })
        .border_1()
        .border_color(if checked {
            theme.accent.opacity(0.50)
        } else {
            theme.border_soft()
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(16.0))
                .rounded(px(0.0))
                .bg(if checked {
                    theme.accent
                } else {
                    theme.panel_hover
                })
                .border_1()
                .border_color(if checked {
                    theme.accent
                } else {
                    theme.border_soft()
                })
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.on_accent)
                .child(if checked { "✓" } else { "" }),
        )
        .child(
            text(12.0, if checked { theme.ink } else { theme.muted })
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        )
}

fn field_label(theme: Theme, value: impl Into<SharedString>) -> gpui::Div {
    text(12.0, theme.muted)
        .font_weight(FontWeight::MEDIUM)
        .child(value.into())
}

fn input_shell(theme: Theme, label: impl Into<SharedString>, input: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(field_label(theme, label))
        .child(input)
}

fn sky_art(theme: Theme) -> gpui::Div {
    let mut sky = div()
        .absolute()
        .size_full()
        .flex()
        .flex_col()
        .overflow_hidden();
    for (band, share) in theme.sky.iter().zip([0.12, 0.14, 0.15, 0.17, 0.19, 0.23]) {
        sky = sky.child(div().w_full().h(gpui::relative(share)).bg(*band));
    }
    sky.child(
        div()
            .absolute()
            .bottom(gpui::relative(0.20))
            .right(gpui::relative(0.13))
            .flex()
            .flex_col()
            .items_center()
            .child(div().w(px(76.0)).h(px(18.0)).bg(theme.sun.opacity(0.92)))
            .child(div().w(px(108.0)).h(px(18.0)).bg(theme.sun.opacity(0.76)))
            .child(div().w(px(144.0)).h(px(18.0)).bg(theme.sun.opacity(0.55))),
    )
}

fn background(theme: Theme) -> gpui::Div {
    let mut root = div().absolute().size_full();
    if let Some(family) = theme.font_family() {
        root = root.font_family(family);
    }
    root.bg(theme.page).child(sky_art(theme)).child(
        div()
            .absolute()
            .bottom(px(-22.0))
            .right(px(20.0))
            .font_family(crate::theme::FONT_DISPLAY)
            .font_weight(FontWeight::BOLD)
            .text_size(px(176.0))
            .line_height(px(160.0))
            .text_color(theme.ink.opacity(if theme.dark { 0.045 } else { 0.05 }))
            .child("SYNCRAFT"),
    )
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

    fn rail(&self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let theme = self.theme;
        let expanded = self.sidebar_hovered;
        let requests = self.invitations.len();
        let mut rail = div()
            .id("sidebar")
            .flex()
            .flex_col()
            .items_start()
            .w(px(if expanded { 224.0 } else { 78.0 }))
            .h_full()
            .py(px(16.0))
            .px(px(10.0))
            .gap(px(8.0))
            .overflow_hidden()
            .bg(theme.panel.opacity(if theme.dark { 0.84 } else { 0.86 }))
            .border_r_1()
            .border_color(theme.border_soft())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.demo {
                    return;
                }
                if this.sidebar_hovered != *hovered {
                    this.sidebar_hovered = *hovered;
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(48.0))
                    .w_full()
                    .child(logo(theme, 46.0))
                    .when(expanded, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(0.0))
                                .child(title(theme, 17.0, "Syncraft"))
                                .child(text(8.5, theme.faint).child("PRIVATE WORLDS")),
                        )
                    }),
            )
            .child(div().h(px(8.0)))
            .child(self.rail_button(
                "＋",
                "New world",
                "rail-new",
                self.screen == Screen::NewWorld,
                expanded,
                cx,
            ))
            .child(self.rail_button(
                "⌂",
                "Worlds",
                "rail-home",
                matches!(self.screen, Screen::Home),
                expanded,
                cx,
            ))
            .child(self.rail_button(
                "◎",
                if requests == 0 {
                    "Requests".to_string()
                } else {
                    format!("Requests  {requests}")
                },
                "rail-requests",
                self.screen == Screen::Requests,
                expanded,
                cx,
            ))
            .child(div().flex_1())
            .child(self.rail_button(
                "⚙",
                "Settings",
                "rail-settings",
                self.screen == Screen::Settings,
                expanded,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(20.0))
                    .when(expanded, |d| {
                        d.child(text(9.0, theme.faint).child("Syncraft 0.1.0"))
                    }),
            );
        if !expanded {
            rail = rail.child(
                div().flex().items_center().justify_center().w_full().child(
                    text(9.0, theme.faint)
                        .font_family(crate::theme::FONT_MONO)
                        .child("0.1"),
                ),
            );
        }
        rail
    }

    fn rail_button(
        &self,
        icon: &'static str,
        label: impl Into<String>,
        id: &'static str,
        active: bool,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let theme = self.theme;
        let label = label.into();
        let mut button = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(11.0))
            .h(px(42.0))
            .w_full()
            .px(px(11.0))
            .rounded(px(crate::theme::RADIUS_MD))
            .cursor_pointer()
            .rounded(px(crate::theme::RADIUS_MD))
            .bg(if active {
                theme.card_hi.opacity(0.90)
            } else {
                gpui::transparent_black()
            })
            .border_1()
            .border_color(if active {
                theme.border_soft()
            } else {
                gpui::transparent_black()
            })
            .hover(move |s| s.bg(theme.card_hi.opacity(0.55)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(24.0))
                    .child(
                        text(
                            17.0,
                            if active {
                                theme.accent_soft
                            } else {
                                theme.muted
                            },
                        )
                        .line_height(px(20.0))
                        .child(icon),
                    ),
            );
        if expanded {
            button = button.child(
                text(12.5, if active { theme.ink } else { theme.muted })
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .child(label),
            );
        }
        button.on_click(cx.listener(move |this, _, _, cx| match id {
            "rail-home" => this.go(Screen::Home, cx),
            "rail-requests" => this.go(Screen::Requests, cx),
            "rail-settings" => this.go(Screen::Settings, cx),
            "rail-new" => this.go(Screen::NewWorld, cx),
            _ => {}
        }))
    }

    fn topbar(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let (eyebrow, page) = match self.screen {
            Screen::Home => ("LIBRARY", "Worlds"),
            Screen::NewWorld => ("LIBRARY", "New world"),
            Screen::World => ("WORLD", "Overview"),
            Screen::Requests => ("SOCIAL", "Requests"),
            Screen::Settings => ("SYNCRAFT", "Settings"),
            Screen::Login => ("WELCOME", "Sign in"),
        };
        let user = self
            .user
            .as_ref()
            .map(|u| u.login.clone())
            .unwrap_or_default();
        let busy = self.busy.clone();
        let current = format!("{eyebrow} · {page}");
        div()
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .h(px(64.0))
            .w_full()
            .px(px(28.0))
            .border_b_1()
            .border_color(theme.rule)
            .bg(gpui::transparent_black())
            .child(
                text(10.0, theme.faint)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(current),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .when_some(busy, |d, label| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .h(px(30.0))
                                .px(px(10.0))
                                .rounded_full()
                                .bg(theme.accent.opacity(0.14))
                                .text_size(px(11.0))
                                .text_color(theme.accent_soft)
                                .child("●")
                                .child(label),
                        )
                    })
                    .when(!user.is_empty(), |d| {
                        d.child(
                            div()
                                .id("account-button")
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .h(px(36.0))
                                .pl(px(5.0))
                                .pr(px(11.0))
                                .cursor_pointer()
                                .rounded(px(crate::theme::RADIUS_MD))
                                .bg(theme.panel)
                                .border_1()
                                .border_color(theme.border_soft())
                                .hover(move |s| s.bg(theme.panel_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.account_menu_open = !this.account_menu_open;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(26.0))
                                        .rounded(px(0.0))
                                        .bg(theme.accent.opacity(0.22))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(theme.accent_soft)
                                        .child(user[..1].to_uppercase()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(0.0))
                                        .child(
                                            text(11.5, theme.ink)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(format!("@{user}")),
                                        )
                                        .child(text(9.5, theme.faint).child("GitHub")),
                                )
                                .child(text(12.0, theme.muted).child("⌄")),
                        )
                    })
                    .when(user.is_empty(), |d| {
                        d.child(
                            button(theme, "top-sign-in", "Sign in", BtnKind::Primary)
                                .on_click(cx.listener(|this, _, _, _| this.start_login())),
                        )
                    }),
            )
    }

    fn account_menu(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let user = self
            .user
            .as_ref()
            .map(|u| u.login.clone())
            .unwrap_or_default();
        div()
            .absolute()
            .top(px(54.0))
            .right(px(22.0))
            .w(px(236.0))
            .p(px(8.0))
            .rounded(px(crate::theme::RADIUS_LG))
            .bg(theme.page_deep)
            .border_1()
            .border_color(theme.border_soft())
            .shadow_lg()
            .occlude()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .p(px(9.0))
                    .pb(px(10.0))
                    .child(
                        text(12.5, theme.ink)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("@{user}")),
                    )
                    .child(text(10.0, theme.mint).child("GitHub connected")),
            )
            .child(menu_item(
                theme,
                "github-profile",
                "GitHub profile",
                cx.listener({
                    let login = user.clone();
                    move |this, _, _, _| {
                        this.account_menu_open = false;
                        this.open_url(format!("https://github.com/{login}"));
                    }
                }),
            ))
            .child(menu_item(
                theme,
                "github-app",
                "GitHub settings",
                cx.listener(|this, _, _, _| {
                    this.account_menu_open = false;
                    this.open_url(
                        "https://github.com/settings/connections/applications/Iv23li5LAvR6NvPq92G3"
                            .into(),
                    );
                }),
            ))
            .child(menu_item(
                theme,
                "github-install",
                "Manage installation",
                cx.listener(|this, _, _, _| {
                    this.account_menu_open = false;
                    this.open_url("https://github.com/settings/installations".into());
                }),
            ))
            .child(menu_item(
                theme,
                "sign-out",
                "Sign out",
                cx.listener(|this, _, _, _| {
                    this.account_menu_open = false;
                    this.logout();
                }),
            ))
    }

    fn page(&mut self, cx: &mut Context<Self>) -> Stateful<gpui::Div> {
        let page = match self.screen {
            Screen::Login => self.login_page(cx),
            Screen::Home => self.home_page(cx),
            Screen::NewWorld => self.new_world_page(cx),
            Screen::World => self.world_page(cx),
            Screen::Requests => self.requests_page(cx),
            Screen::Settings => self.settings_page(cx),
        };
        div()
            .id("main-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w(px(1080.0))
                    .mx_auto()
                    .p(px(32.0))
                    .gap(px(18.0))
                    .child(self.alerts(cx))
                    .when(!self.progress.is_empty(), |d| d.child(self.progress_card()))
                    .child(page),
            )
    }

    fn alerts(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let mut col = div().flex().flex_col().gap(px(10.0));
        if let Some(error) = self.error.clone() {
            col = col.child(self.alert_card(error, false, cx));
        }
        if let Some(notice) = self.notice.clone() {
            col = col.child(self.alert_card(
                UiError {
                    message: notice,
                    action: None,
                },
                true,
                cx,
            ));
        }
        let _ = theme;
        col
    }

    fn alert_card(&self, alert: UiError, success: bool, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let color = if success { theme.mint } else { theme.danger };
        let mut card =
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(16.0))
                .w_full()
                .p(px(14.0))
                .rounded(px(crate::theme::RADIUS_MD))
                .bg(color.opacity(0.10))
                .border_1()
                .border_color(color.opacity(0.28))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            text(12.5, color)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(alert.message),
                        )
                        .children(alert.action.map(|action| {
                            text(12.0, theme.muted).line_height(px(18.0)).child(action)
                        })),
                )
                .child(
                    button(
                        theme,
                        ("dismiss-alert", success as usize),
                        "Dismiss",
                        BtnKind::Ghost,
                    )
                    .h(px(28.0))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_error();
                        cx.notify();
                    })),
                );
        card = card.w_full();
        card
    }

    fn progress_card(&self) -> gpui::Div {
        let theme = self.theme;
        let mut col = card(theme).gap(px(8.0));
        for item in &self.progress {
            let pct = item.pct.unwrap_or(0.0).clamp(0.0, 1.0);
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .child(text(12.0, theme.ink_soft).child(item.task.clone()))
                            .child(
                                text(11.0, theme.faint).child(format!("{}%", (pct * 100.0) as u32)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(4.0))
                            .rounded_full()
                            .bg(theme.panel_hover)
                            .child(div().w(gpui::relative(pct)).h_full().rounded_full().bg(
                                gpui::linear_gradient(
                                    90.,
                                    gpui::linear_color_stop(theme.accent, 0.0),
                                    gpui::linear_color_stop(theme.blue, 1.0),
                                ),
                            )),
                    ),
            );
        }
        col
    }
}

impl SyncraftApp {
    fn login_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let code = self
            .login
            .device_code
            .as_ref()
            .map(|d| (d.user_code.clone(), d.verification_uri.clone()));
        let waiting = self.login.waiting;
        let starting = self.login.starting;
        let mut card = div()
            .flex()
            .flex_col()
            .w(px(440.0))
            .p(px(32.0))
            .gap(px(20.0))
            .rounded(px(crate::theme::RADIUS_LG))
            .bg(theme.card())
            .border_1()
            .border_color(theme.border_soft())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(64.0))
                            .child(logo(theme, 64.0)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(title(theme, 25.0, "Syncraft"))
                            .child(text(11.0, theme.faint).child("PRIVATE WORLDS, TOGETHER")),
                    ),
            )
            .child(
                text(19.0, theme.ink)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if waiting {
                        "Finish signing in"
                    } else {
                        "Your worlds, one click away"
                    }),
            )
            .child(
                body(
                    theme,
                    if waiting {
                        "Your browser is open at GitHub. Enter the code below and approve Syncraft."
                    } else {
                        "Syncraft uses GitHub to create private world repositories and invite friends. No Minecraft username setup, no port forwarding."
                    },
                )
                .line_height(px(22.0)),
            );
        if let Some((user_code, url)) = code {
            card = card
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .p(px(16.0))
                        .rounded(px(crate::theme::RADIUS_MD))
                        .bg(theme.page_deep)
                        .border_1()
                        .border_color(theme.border_soft())
                        .child(
                            text(10.0, theme.faint)
                                .font_weight(FontWeight::BOLD)
                                .child("DEVICE CODE"),
                        )
                        .child(
                            text(28.0, theme.accent_soft)
                                .font_family(crate::theme::FONT_MONO)
                                .font_weight(FontWeight::BOLD)
                                .child(user_code),
                        )
                        .child(text(11.0, theme.muted).child("Copied to your clipboard.")),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            button(theme, "open-github", "Open GitHub", BtnKind::Soft)
                                .flex_1()
                                .on_click(cx.listener(move |this, _, _, _| {
                                    this.open_url(url.clone());
                                })),
                        )
                        .child(
                            button(theme, "login-refresh", "I approved", BtnKind::Ghost).on_click(
                                cx.listener(|this, _, _, _| {
                                    this.refresh_health();
                                    this.refresh_invites();
                                }),
                            ),
                        ),
                );
        } else {
            card = card.child(
                button(
                    theme,
                    "continue-github",
                    "Continue with GitHub",
                    BtnKind::Primary,
                )
                .h(px(44.0))
                .when(starting, |b| b.opacity(0.6))
                .on_click(cx.listener(|this, _, _, _| {
                    if !this.login.starting {
                        this.start_login();
                    }
                })),
            );
        }
        card.child(
            text(10.5, theme.faint)
                .line_height(px(16.0))
                .child("GitHub sign-in is the only Syncraft identity. Your Minecraft account signs in separately when you play."),
        )
    }

    fn home_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let cards = self.worlds.clone();
        let requests = self.invitations.len();
        let mut page = div().flex().flex_col().w_full().gap(px(18.0));
        page = page.child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(title(theme, 56.0, "Worlds"))
                        .child(
                            body(theme, "Private Minecraft worlds, versioned on GitHub and bridged over iroh.")
                                .max_w(px(620.0)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            button(theme, "home-requests", format!("Requests  {requests}"), BtnKind::Soft)
                                .on_click(cx.listener(|this, _, _, cx| this.go(Screen::Requests, cx))),
                        )
                        .child(
                            button(theme, "home-new", "New world", BtnKind::Primary)
                                .on_click(cx.listener(|this, _, _, cx| this.go(Screen::NewWorld, cx))),
                        ),
                ),
        );
        if cards.is_empty() {
            page = page.child(
                card(theme)
                    .items_center()
                    .justify_center()
                    .py(px(54.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(10.0))
                            .child(text(28.0, theme.accent_soft).child("◇"))
                            .child(title(theme, 18.0, "No worlds yet"))
                            .child(body(theme, "Create a private world, invite a friend by GitHub username, and start hosting."))
                            .child(
                                button(theme, "empty-new", "Create your first world", BtnKind::Primary)
                                    .on_click(cx.listener(|this, _, _, cx| this.go(Screen::NewWorld, cx))),
                            ),
                    ),
            );
        }
        let mut list = div()
            .flex()
            .flex_col()
            .w_full()
            .rounded(px(crate::theme::RADIUS_LG))
            .bg(theme.panel.opacity(if theme.dark { 0.82 } else { 0.88 }))
            .border_1()
            .border_color(theme.border_soft());
        list = list.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .h(px(36.0))
                .px(px(16.0))
                .border_b_1()
                .border_color(theme.rule)
                .child(
                    text(11.0, theme.faint)
                        .font_family(crate::theme::FONT_MONO)
                        .font_weight(FontWeight::MEDIUM)
                        .child("WORLDS"),
                )
                .child(
                    text(11.0, theme.faint)
                        .font_family(crate::theme::FONT_MONO)
                        .child(format!("{:02}", cards.len())),
                ),
        );
        for (index, card_state) in cards.into_iter().enumerate() {
            let record = card_state.record.clone();
            let open_id = record.repo_name.clone();
            let members = self.world_member_count(&card_state);
            let lock = card_state.lock.clone();
            let (status, color) = if lock.as_ref().map(|l| self.lock_is_mine(l)).unwrap_or(false) {
                ("Hosting by you".to_string(), theme.mint)
            } else if let Some(lock) = &lock {
                (format!("Hosted by {}", lock.holder), theme.amber)
            } else if card_state.server.phase == ServerPhase::Running {
                ("Hosting".to_string(), theme.mint)
            } else {
                ("Idle".to_string(), theme.muted)
            };
            let version = record.minecraft_version.clone();
            let repo = record.repo_full_name.clone();
            let name = record.name.clone();
            let local = if card_state.local_copy {
                "Local copy"
            } else {
                "Join mode"
            };
            let row_id = open_id.clone();
            list = list.child(
                div()
                    .id(("world-row", index))
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .h(px(86.0))
                    .px(px(16.0))
                    .rounded(px(crate::theme::RADIUS_MD))
                    .border_b_1()
                    .border_color(theme.rule)
                    .cursor_pointer()
            .rounded(px(crate::theme::RADIUS_MD))
                    .hover(move |s| s.bg(theme.panel.opacity(0.55)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_world(row_id.clone(), cx);
                    }))
                    .child(
                        text(11.0, theme.faint)
                            .font_family(crate::theme::FONT_MONO)
                            .child(format!("{:02}", index + 1)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(44.0))
                            .bg(theme.accent.opacity(0.14))
                            .border_1()
                            .border_color(theme.accent.opacity(0.30))
                            .text_size(px(20.0))
                            .text_color(theme.accent_soft)
                            .child("◈"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .flex_1()
                            .min_w_0()
                            .child(title(theme, 28.0, name))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(div().size(px(6.0)).bg(color))
                                    .child(
                                        text(12.0, theme.ink_soft).child(format!(
                                            "{status}  ·  Minecraft {version}  ·  {members} member{}  ·  {local}",
                                            if members == 1 { "" } else { "s" }
                                        )),
                                    ),
                            )
                            .child(
                                text(11.0, theme.faint)
                                    .font_family(crate::theme::FONT_MONO)
                                    .truncate()
                                    .child(repo),
                            ),
                    )
                    .child(
                        button(theme, ("open-world", index), "Open", BtnKind::Ghost)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_world(open_id.clone(), cx);
                            })),
                    ),
            );
        }
        page = page.child(list);
        page
    }

    fn new_world_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let selected = self.selected_version.clone().unwrap_or_default();
        let versions = if self.versions.is_empty() {
            vec![
                "1.21.4".to_string(),
                "1.21.1".to_string(),
                "1.20.6".to_string(),
                "1.20.1".to_string(),
            ]
        } else {
            self.versions.iter().take(8).map(|v| v.id.clone()).collect()
        };
        let mut version_row = div().flex().flex_wrap().gap(px(8.0));
        for (index, version) in versions.into_iter().enumerate() {
            let active = version == selected;
            let pick = version.clone();
            version_row = version_row.child(
                div()
                    .id(("version", index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(34.0))
                    .px(px(13.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if active {
                        theme.accent.opacity(0.18)
                    } else {
                        theme.page_deep
                    })
                    .border_1()
                    .border_color(if active {
                        theme.accent.opacity(0.55)
                    } else {
                        theme.border_soft()
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        theme.accent_soft
                    } else {
                        theme.muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_version = Some(pick.clone());
                        cx.notify();
                    }))
                    .child(version),
            );
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(18.0))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(title(theme, 56.0, "New world"))
                            .child(body(theme, "Syncraft creates a private GitHub repository and downloads the official server runtime.")),
                    )
                    .child(
                        button(theme, "new-back", "Back", BtnKind::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.go(Screen::Home, cx))),
                    ),
            )
            .child(
                card(theme)
                    .max_w(px(760.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(7.0))
                            .child(field_label(theme, "World name"))
                            .child(text(11.0, theme.faint).child("This becomes a private repo named syncraft-<slug>."))
                            .child(self.new_name.clone()),
                    )
                    .child(divider(theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(9.0))
                            .child(field_label(theme, "Minecraft version"))
                            .child(version_row)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .child(
                                        text(10.5, theme.faint)
                                            .child("Official Mojang Java Edition releases. Snapshots can break worlds."),
                                    )
                                    .child(
                                        div()
                                            .id("toggle-snapshots")
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .cursor_pointer()
            .rounded(px(crate::theme::RADIUS_MD))
                                            .text_size(px(11.0))
                                            .text_color(if self.include_snapshots { theme.accent_soft } else { theme.muted })
                                            .on_click(cx.listener(|this, _, _, _| {
                                                let include = !this.include_snapshots;
                                                this.set_snapshots(include);
                                            }))
                                            .child(
                                                div()
                                                    .w(px(28.0))
                                                    .h(px(16.0))
                                                    .rounded_full()
                                                    .bg(if self.include_snapshots { theme.accent } else { theme.panel_hover })
                                                    .flex()
                                                    .items_center()
                                                    .justify_end()
                                                    .child(
                                                        div()
                                                            .size(px(12.0))
                                                            .m(px(2.0))
                                                            .rounded_full()
                                                            .bg(if self.include_snapshots { theme.on_accent } else { theme.muted }),
                                                    ),
                                            )
                                            .child("Include snapshots"),
                                    ),
                            ),
                    )
                    .child(divider(theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(7.0))
                            .child(field_label(theme, "RAM (MB)"))
                            .child(text(11.0, theme.faint).child("4096 is a good start for a few friends."))
                            .child(div().w(px(220.0)).child(self.new_ram.clone())),
                    )
                    .child(divider(theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(9.0))
                            .child(field_label(theme, "Basic settings"))
                            .child(text(11.0, theme.faint).child("Saved to server.properties when the world is created."))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(10.0))
                                    .child(setting_checkbox(
                                        theme,
                                        "new-hardcore",
                                        "Hardcore mode",
                                        self.new_settings.hardcore,
                                    ).on_click(cx.listener(|this, _, _, cx| {
                                        this.new_settings.hardcore = !this.new_settings.hardcore;
                                        cx.notify();
                                    })))
                                    .child(setting_checkbox(
                                        theme,
                                        "new-online-mode",
                                        "Online authentication required",
                                        self.new_settings.online_mode,
                                    ).on_click(cx.listener(|this, _, _, cx| {
                                        this.new_settings.online_mode = !this.new_settings.online_mode;
                                        cx.notify();
                                    })))
                                    .child(setting_checkbox(
                                        theme,
                                        "new-pvp",
                                        "PvP enabled",
                                        self.new_settings.pvp,
                                    ).on_click(cx.listener(|this, _, _, cx| {
                                        this.new_settings.pvp = !this.new_settings.pvp;
                                        cx.notify();
                                    })))
                                    .child(setting_checkbox(
                                        theme,
                                        "new-allow-flight",
                                        "Allow flight",
                                        self.new_settings.allow_flight,
                                    ).on_click(cx.listener(|this, _, _, cx| {
                                        this.new_settings.allow_flight = !this.new_settings.allow_flight;
                                        cx.notify();
                                    }))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(16.0))
                            .child(
                                text(11.0, theme.faint)
                                    .max_w(px(420.0))
                                    .child("The repository stays private. Friends are added by GitHub username from Members."),
                            )
                            .child(
                                button(theme, "create-world", "Create world", BtnKind::Primary)
                                    .h(px(42.0))
                                    .on_click(cx.listener(|this, _, _, cx| this.create_world(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .p(px(15.0))
                    .bg(theme.blue.opacity(0.08))
                    .border_1()
                    .border_color(theme.blue.opacity(0.20))
                    .child(text(16.0, theme.blue).child("ⓘ"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(text(12.0, theme.ink_soft).font_weight(FontWeight::SEMIBOLD).child("Before you host"))
                            .child(text(12.0, theme.muted).child("Invite friends by GitHub username. Their request appears in their Syncraft Requests tab automatically.")),
                    ),
            )
    }

    fn world_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let Some(world) = self.world.clone() else {
            return div().child(title(theme, 22.0, "Loading world…"));
        };
        let (status, color) = if self.is_hosting()
            || (world.server.phase == ServerPhase::Running && self.is_host())
        {
            ("Hosting by you".to_string(), theme.mint)
        } else if let Some(lock) = &world.lock {
            if lock.is_stale(self.config.force_takeover_hours) {
                (format!("Stale lock by {}", lock.holder), theme.amber)
            } else {
                (format!("Hosted by {}", lock.holder), theme.blue)
            }
        } else {
            ("Idle".to_string(), theme.faint)
        };
        let tabs = [
            ("Play", WorldTab::Play),
            ("Console", WorldTab::Console),
            ("Performance", WorldTab::Performance),
            ("Members", WorldTab::Members),
            ("Settings", WorldTab::Settings),
        ];
        let mut tab_row = div().flex().items_center().gap(px(4.0)).w_full();
        for (tab_index, (label, tab)) in tabs.into_iter().enumerate() {
            let active = self.tab == tab;
            tab_row = tab_row.child(
                div()
                    .id(("world-tab", tab_index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(36.0))
                    .px(px(18.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if active {
                        theme.panel_hover
                    } else {
                        gpui::transparent_black()
                    })
                    .text_size(px(12.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active { theme.ink } else { theme.muted })
                    .hover(move |s| s.bg(theme.panel_hover.opacity(0.7)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        if tab == WorldTab::Performance {
                            this.refresh_performance();
                        }
                        cx.notify();
                    }))
                    .child(label),
            );
        }
        let content = match self.tab {
            WorldTab::Play => self.play_tab(cx),
            WorldTab::Console => self.console_tab(cx),
            WorldTab::Performance => self.performance_tab(cx),
            WorldTab::Members => self.members_tab(cx),
            WorldTab::Settings => self.world_settings_tab(cx),
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(20.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(title(theme, 56.0, world.config.name.clone()))
                                    .child(badge(theme, status, color)),
                            )
                            .child(
                                text(11.5, theme.faint)
                                    .font_family(crate::theme::FONT_MONO)
                                    .child(format!(
                                        "Minecraft {}  ·  {}",
                                        world.config.minecraft_version, world.record.repo_full_name
                                    )),
                            ),
                    )
                    .child(
                        button(theme, "world-back", "Back to worlds", BtnKind::Ghost)
                            .on_click(cx.listener(|this, _, _, cx| this.go(Screen::Home, cx))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .p(px(4.0))
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.border_soft())
                    .child(tab_row),
            )
            .child(content)
    }

    fn play_tab(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let world = self.world.clone().unwrap();
        let hosting = self.is_hosting();
        let mine = self.is_host();
        let has_lock = world.lock.is_some();
        let stale = self.lock_is_stale();
        let summary = if hosting {
            "The server is running on this device. Friends join over iroh from their own app."
        } else if mine && has_lock {
            "You hold the lock, but the server is not running. Save and release it so a friend can host."
        } else if let Some(lock) = world.lock.clone() {
            return self.join_or_wait(theme, world, lock, stale, cx);
        } else {
            "Nobody is hosting. Start the server, and Syncraft takes the host lock and pushes before launching."
        };
        let mut actions = div().flex().items_center().gap(px(9.0));
        if hosting || (mine && has_lock) {
            actions = actions.child(
                button(theme, "stop-hosting", "Stop hosting", BtnKind::Danger)
                    .on_click(cx.listener(|this, _, _, _| this.stop_hosting())),
            );
        } else {
            actions = actions.child(
                button(theme, "start-hosting", "Start hosting", BtnKind::Primary)
                    .on_click(cx.listener(|this, _, _, _| this.start_hosting(false))),
            );
            if stale {
                actions = actions.child(
                    button(
                        theme,
                        "force-hosting",
                        if self.confirm_force { "Confirm force takeover" } else { "Force take over" },
                        BtnKind::Danger,
                    )
                    .on_click(cx.listener(|this, _, _, _| {
                        if this.confirm_force {
                            this.start_hosting(true);
                        } else {
                            this.confirm_force = true;
                            this.set_notice("Force takeover can lose the stale host's unpushed progress. Press Confirm force takeover to proceed.");
                        }
                    })),
                );
            }
        }
        let mut page = div().flex().flex_col().w_full().gap(px(14.0));
        page = page.child(
            card(theme)
                .p(px(24.0))
                .gap(px(12.0))
                .bg(gpui::linear_gradient(
                    130.,
                    gpui::linear_color_stop(theme.accent.opacity(0.13), 0.0),
                    gpui::linear_color_stop(theme.card(), 0.7),
                ))
                .child(
                    text(10.0, theme.accent_soft)
                        .font_weight(FontWeight::BOLD)
                        .child(if hosting {
                            "LIVE NOW"
                        } else {
                            "READY WHEN YOU ARE"
                        }),
                )
                .child(title(
                    theme,
                    24.0,
                    if hosting {
                        "Your world is live"
                    } else {
                        "Start a session"
                    },
                ))
                .child(body(theme, summary).max_w(px(650.0)))
                .child(actions),
        );
        if self.needs_eula {
            page = page.child(
                card(theme)
                    .bg(theme.amber.opacity(0.08))
                    .border_color(theme.amber.opacity(0.28))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(text(17.0, theme.amber).child("⚠"))
                            .child(text(14.0, theme.amber).font_weight(FontWeight::SEMIBOLD).child("Minecraft EULA")),
                    )
                    .child(text(12.5, theme.muted).child("Minecraft requires accepting the EULA before the server starts. Syncraft writes it only after you accept."))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                button(theme, "accept-eula", "Accept EULA", BtnKind::Primary)
                                    .on_click(cx.listener(|this, _, _, _| this.accept_eula())),
                            )
                            .child(
                                button(theme, "read-eula", "Read EULA", BtnKind::Soft)
                                    .on_click(cx.listener(|this, _, _, _| {
                                        this.open_url(syncraft_core::server::eula::EULA_URL.to_string());
                                    })),
                            ),
                    ),
            );
        }
        if hosting || self.bridge_address.is_some() {
            let address = self
                .bridge_address
                .clone()
                .or_else(|| world.bridge_location.clone())
                .unwrap_or_else(|| format!("localhost:{}", self.server_port.read(cx).value()));
            let copy_addr = address.clone();
            page = page.child(
                card(theme)
                    .child(text(11.0, theme.faint).font_weight(FontWeight::SEMIBOLD).child("MINECRAFT SERVER ADDRESS"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                text(20.0, theme.ink)
                                    .font_family(crate::theme::FONT_MONO)
                                    .child(address),
                            )
                            .child(
                                button(theme, "copy-address", "Copy", BtnKind::Soft)
                                    .h(px(32.0))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_addr.clone()));
                                    })),
                            ),
                    )
                    .when(self.bridge_address.is_some() && !has_lock, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(text(11.5, theme.muted).child("Your local bridge is ready. Open Minecraft and join this address."))
                                .child(
                                    button(theme, "stop-bridge", "Stop bridge", BtnKind::Ghost)
                                        .on_click(cx.listener(|this, _, _, _| this.stop_bridge())),
                                ),
                        )
                    }),
            );
        }
        page = page.child(self.sync_card(&world));
        page
    }

    fn join_or_wait(
        &mut self,
        theme: Theme,
        world: WorldState,
        lock: LockFile,
        stale: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut page = div().flex().flex_col().w_full().gap(px(14.0));
        let bridge = self.bridge_address.clone();
        page = page.child(
            card(theme)
                .p(px(24.0))
                .gap(px(12.0))
                .child(
                    text(10.0, theme.blue)
                        .font_weight(FontWeight::BOLD)
                        .child(if bridge.is_some() { "BRIDGE READY" } else { "A FRIEND IS HOSTING" }),
                )
                .child(title(theme, 24.0, format!("{} is hosting", lock.holder)))
                .child(
                    body(
                        theme,
                        if bridge.is_some() {
                            "Your local bridge is ready. Open Minecraft and connect to the address below."
                        } else {
                            "Join through your own Syncraft bridge. No port forwarding or router setup."
                        },
                    )
                    .max_w(px(620.0)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .when(bridge.is_none(), |d| {
                            d.child(
                                button(theme, "join-world", "Join world", BtnKind::Primary)
                                    .on_click(cx.listener(|this, _, _, _| this.start_bridge())),
                            )
                        })
                        .when(bridge.is_some(), |d| {
                            let addr = bridge.clone().unwrap();
                            let copy = addr.clone();
                            d.child(
                                text(18.0, theme.ink)
                                    .font_family(crate::theme::FONT_MONO)
                                    .child(addr),
                            )
                            .child(
                                button(theme, "copy-join", "Copy address", BtnKind::Soft)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                                    })),
                            )
                            .child(
                                button(theme, "stop-join", "Stop bridge", BtnKind::Ghost)
                                    .on_click(cx.listener(|this, _, _, _| this.stop_bridge())),
                            )
                        }),
                ),
        );
        if stale {
            page = page.child(
                card(theme)
                    .bg(theme.amber.opacity(0.08))
                    .border_color(theme.amber.opacity(0.28))
                    .child(text(12.5, theme.muted).child(format!(
                        "{} has held the lock for a while. Force takeover is available, but the stale host's unpushed progress may be lost.",
                        lock.holder
                    )))
                    .child(
                        button(
                            theme,
                            "force-join",
                            if self.confirm_force { "Confirm force takeover" } else { "Force take over" },
                            BtnKind::Danger,
                        )
                        .on_click(cx.listener(|this, _, _, _| {
                            if this.confirm_force {
                                this.start_hosting(true);
                            } else {
                                this.confirm_force = true;
                                this.set_notice("Force takeover can lose the stale host's unpushed progress. Press Confirm force takeover to proceed.");
                            }
                        })),
                    ),
            );
        }
        let _ = world;
        page.child(self.sync_card(&self.world.clone().unwrap()))
    }

    fn sync_card(&self, world: &WorldState) -> gpui::Div {
        let theme = self.theme;
        let sync = &world.sync;
        let status = if !sync.has_clone {
            "Join mode: no clone on this device"
        } else if sync.clean {
            "Working tree clean"
        } else {
            "Uncommitted local changes"
        };
        card(theme)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        text(13.0, theme.ink)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Sync status"),
                    )
                    .child(badge(
                        theme,
                        status,
                        if sync.clean { theme.mint } else { theme.amber },
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .child(text(11.5, theme.muted).child(format!("↑{} unpushed", sync.ahead)))
                    .child(text(11.5, theme.muted).child(format!("↓{} behind", sync.behind))),
            )
            .child(
                text(11.0, theme.faint)
                    .font_family(crate::theme::FONT_MONO)
                    .child(
                        sync.last_commit
                            .clone()
                            .unwrap_or_else(|| "No commit information".into()),
                    ),
            )
    }

    fn console_tab(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let hosting = self.is_hosting();
        let lines = self.console.clone();
        let mut terminal = div()
            .id("console-log")
            .flex()
            .flex_col()
            .w_full()
            .max_h(px(420.0))
            .p(px(15.0))
            .gap(px(3.0))
            .rounded(px(crate::theme::RADIUS_MD))
            .bg(theme.page_deep)
            .border_1()
            .border_color(theme.border_soft())
            .overflow_y_scroll()
            .child(
                text(10.0, theme.faint)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if hosting {
                        "SERVER CONSOLE"
                    } else {
                        "SERVER OFFLINE"
                    }),
            );
        for line in lines.iter().rev().take(400).rev() {
            terminal = terminal.child(
                text(
                    11.5,
                    if line.starts_with("[MC!]") {
                        theme.amber
                    } else {
                        theme.ink_soft.opacity(0.78)
                    },
                )
                .font_family(crate::theme::FONT_MONO)
                .line_height(px(17.0))
                .child(line.clone()),
            );
        }
        let input = self.console_input.clone();
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(10.0))
            .child(terminal)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(input))
                    .child(
                        button(theme, "console-send", "Send", BtnKind::Primary)
                            .when(!hosting, |b| b.opacity(0.5))
                            .on_click(cx.listener(|this, _, _, cx| this.send_console(cx))),
                    ),
            )
    }

    fn performance_tab(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let perf = self.performance.clone();
        let history = self.perf_history.clone();
        let mut page = div().flex().flex_col().w_full().gap(px(14.0));

        let status_label = match &perf {
            Some(p) if p.hosting => "Hosting live (2s)",
            Some(_) => "Idle",
            None => "Loading…",
        };
        let status_color = match &perf {
            Some(p) if p.hosting => theme.mint,
            Some(_) => theme.faint,
            None => theme.amber,
        };

        page = page.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(title(theme, 18.0, "Performance monitor"))
                        .child(badge(theme, status_label, status_color)),
                )
                .child(
                    button(theme, "perf-refresh", "Refresh", BtnKind::Soft)
                        .on_click(cx.listener(|this, _, _, _| this.refresh_performance())),
                ),
        );

        let Some(p) = perf else {
            return page.child(
                card(theme)
                    .items_center()
                    .justify_center()
                    .py(px(36.0))
                    .child(text(13.0, theme.muted).child("Collecting system and server metrics…")),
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

        page = page.child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.0))
                .child(perf_metric_card(
                    theme,
                    "Server RAM",
                    p.server_ram_mb
                        .map(|m| format!("{m} MB / {} MB", p.allocated_ram_mb))
                        .unwrap_or_else(|| format!("Idle ({} MB max)", p.allocated_ram_mb)),
                    if p.hosting {
                        format!("{:.0}% of allocated heap", server_ram_pct * 100.0)
                    } else {
                        "Start hosting to measure Java heap".into()
                    },
                    Some((server_ram_pct, theme.accent)),
                ))
                .child(perf_metric_card(
                    theme,
                    "Server CPU & Uptime",
                    p.server_cpu_pct
                        .map(|c| format!("{c:.1}%"))
                        .unwrap_or_else(|| "—".into()),
                    format!(
                        "PID: {}  ·  Uptime: {uptime_text}",
                        p.server_pid
                            .map(|id| id.to_string())
                            .unwrap_or_else(|| "—".into())
                    ),
                    p.server_cpu_pct
                        .map(|c| ((c / 100.0).clamp(0.0, 1.0), theme.mint)),
                ))
                .child(perf_metric_card(
                    theme,
                    "System Memory & CPU",
                    format!("{} / {} MB", p.system_used_ram_mb, p.system_total_ram_mb),
                    format!("CPU: {:.1}% across {} cores", p.system_cpu_pct, p.cpu_cores),
                    Some((sys_ram_pct, theme.blue)),
                ))
                .child(perf_metric_card(
                    theme,
                    "World Disk & Logs",
                    disk_text,
                    format!("{} console lines buffered", p.console_lines),
                    None,
                )),
        );

        let mut bars = div()
            .flex()
            .items_end()
            .gap(px(4.0))
            .h(px(72.0))
            .w_full()
            .pt(px(8.0));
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
            bars = bars.child(div().flex_1().h(px(64.0 * pct)).rounded(px(0.0)).bg(
                if sample.hosting {
                    theme.accent.opacity(0.85)
                } else {
                    theme.blue.opacity(0.65)
                },
            ));
        }
        for _ in history.len()..24 {
            bars = bars.child(div().flex_1().h(px(4.0)).bg(theme.panel_hover));
        }

        page.child(
            card(theme)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            text(12.5, theme.ink)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if p.hosting {
                                    "Recent Server RAM history"
                                } else {
                                    "Recent System CPU history"
                                }),
                        )
                        .child(
                            text(11.0, theme.faint)
                                .child(format!("{sample_count} / 24 samples (2s interval)")),
                        ),
                )
                .child(bars),
        )
    }

    fn members_tab(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let world = self.world.clone().unwrap();
        let owner = world.config.owner().github.clone();
        let user = self
            .user
            .as_ref()
            .map(|u| u.login.clone())
            .unwrap_or_default();
        let is_owner = user.eq_ignore_ascii_case(&owner);
        let members = world.config.members.clone();
        let mut list = div().flex().flex_col().w_full().gap(px(8.0));
        for (member_index, member) in members.into_iter().enumerate() {
            let github = member.github.clone();
            let is_self = github.eq_ignore_ascii_case(&user);
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .p(px(13.0))
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(theme.page_deep)
                    .border_1()
                    .border_color(theme.border_soft())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(34.0))
                            .rounded_full()
                            .bg(theme.accent.opacity(0.18))
                            .text_size(px(13.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.accent_soft)
                            .child(github[..1].to_uppercase()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .child(
                                text(13.0, theme.ink)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("@{github}")),
                            )
                            .child(text(11.0, theme.faint).child(if is_self {
                                "You · this device"
                            } else {
                                "GitHub member"
                            })),
                    )
                    .child(badge(
                        theme,
                        if member.iroh_id.is_empty() {
                            "Waiting for app"
                        } else {
                            "Bridge linked"
                        },
                        if member.iroh_id.is_empty() {
                            theme.amber
                        } else {
                            theme.mint
                        },
                    ))
                    .when(is_owner && !is_self, |d| {
                        d.child(
                            button(
                                theme,
                                ("remove-member", member_index),
                                if self.confirm_remove.as_deref() == Some(github.as_str()) {
                                    "Confirm remove"
                                } else {
                                    "Remove"
                                },
                                BtnKind::Ghost,
                            )
                            .h(px(30.0))
                            .on_click(cx.listener(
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
                                },
                            )),
                        )
                    }),
            );
        }
        let mut page = div().flex().flex_col().w_full().gap(px(14.0));
        page = page.child(
            card(theme)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(title(theme, 17.0, "Members"))
                        .child(text(11.0, theme.faint).child("GitHub accounts only")),
                )
                .child(text(12.0, theme.muted).child("Every member gets push access to this private repo and can join through their own Syncraft app. Minecraft accounts are not whitelisted."))
                .child(list),
        );
        if is_owner {
            let mut invite_row = div().flex().items_end().gap(px(8.0));
            invite_row = invite_row
                .child(div().w(px(280.0)).child(input_shell(
                    theme,
                    "GitHub username",
                    self.invite_github.clone(),
                )))
                .child(
                    button(theme, "send-invite", "Send invite", BtnKind::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.invite(cx))),
                );
            page = page.child(
                card(theme)
                    .child(title(theme, 17.0, "Invite a friend"))
                    .child(text(12.0, theme.muted).child("Only their GitHub username is needed. The request appears in their Syncraft Requests tab."))
                    .child(invite_row),
            );
        }
        page
    }

    fn world_settings_tab(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let world = self.world.clone().unwrap();
        let user = self
            .user
            .as_ref()
            .map(|u| u.login.clone())
            .unwrap_or_default();
        let is_owner = user.eq_ignore_ascii_case(&world.record.owner);

        let mut game_modes = div().flex().flex_wrap().gap(px(6.0));
        for (index, mode) in ["survival", "creative", "adventure", "spectator"]
            .into_iter()
            .enumerate()
        {
            let active = self.prop_value("gamemode", "survival") == mode;
            game_modes = game_modes.child(
                div()
                    .id(("gamemode", index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(32.0))
                    .px(px(13.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if active {
                        theme.accent.opacity(0.17)
                    } else {
                        theme.page_deep
                    })
                    .border_1()
                    .border_color(if active {
                        theme.accent.opacity(0.45)
                    } else {
                        theme.border_soft()
                    })
                    .text_size(px(11.5))
                    .text_color(if active {
                        theme.accent_soft
                    } else {
                        theme.muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_property("gamemode", mode, cx);
                    }))
                    .child(capitalize(mode)),
            );
        }
        let mut difficulties = div().flex().flex_wrap().gap(px(6.0));
        for (index, difficulty) in ["peaceful", "easy", "normal", "hard"]
            .into_iter()
            .enumerate()
        {
            let active = self.prop_value("difficulty", "normal") == difficulty;
            difficulties = difficulties.child(
                div()
                    .id(("difficulty", index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(32.0))
                    .px(px(13.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if active {
                        theme.accent.opacity(0.17)
                    } else {
                        theme.page_deep
                    })
                    .border_1()
                    .border_color(if active {
                        theme.accent.opacity(0.45)
                    } else {
                        theme.border_soft()
                    })
                    .text_size(px(11.5))
                    .text_color(if active {
                        theme.accent_soft
                    } else {
                        theme.muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_property("difficulty", difficulty, cx);
                    }))
                    .child(capitalize(difficulty)),
            );
        }

        let toggles: [(&str, &str, bool); 11] = [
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
        let mut toggle_grid = div().flex().flex_wrap().gap(px(6.0));
        for (toggle_index, (key, label, default)) in toggles.into_iter().enumerate() {
            let on = self.prop_bool(key, default);
            toggle_grid = toggle_grid.child(
                div()
                    .id(("prop", toggle_index))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(34.0))
                    .px(px(10.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if on {
                        theme.accent.opacity(0.12)
                    } else {
                        theme.page_deep
                    })
                    .border_1()
                    .border_color(if on {
                        theme.accent.opacity(0.35)
                    } else {
                        theme.border_soft()
                    })
                    .text_size(px(11.5))
                    .text_color(if on { theme.ink } else { theme.muted })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_property(key, default, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(15.0))
                            .bg(if on { theme.accent } else { theme.panel })
                            .text_size(px(9.0))
                            .text_color(if on { theme.on_accent } else { theme.faint })
                            .child(if on { "✓" } else { "" }),
                    )
                    .child(label),
            );
        }

        let mut page = div().flex().flex_col().w_full().gap(px(14.0));
        page = page.child(
            card(theme)
                .max_w(px(820.0))
                .child(title(theme, 17.0, "Server properties"))
                .child(text(11.5, theme.faint).child("Stored in this world's server.properties. Changes apply on the next start; stop hosting before saving."))
                .when(!world.local_copy, |d| {
                    d.child(text(12.0, theme.amber).child("This device is in join mode; host once to create the local server files."))
                })
                .child(section_row(theme, "Game mode", game_modes))
                .child(section_row(theme, "Difficulty", difficulties))
                .child(section_row(theme, "Rules", toggle_grid))
                .child(
                    div()
                        .flex()
                        .gap(px(14.0))
                        .child(input_shell(theme, "Max players", div().w(px(130.0)).child(self.max_players.clone())))
                        .child(input_shell(theme, "View distance", div().w(px(130.0)).child(self.view_distance.clone())))
                        .child(input_shell(theme, "Simulation distance", div().w(px(150.0)).child(self.simulation_distance.clone()))),
                )
                .child(
                    button(theme, "save-properties", "Save server properties", BtnKind::Primary)
                        .on_click(cx.listener(|this, _, _, cx| this.save_server_properties(cx))),
                ),
        );
        page = page.child(
            card(theme)
                .max_w(px(820.0))
                .child(title(theme, 17.0, "This device's runtime"))
                .child(
                    div()
                        .flex()
                        .gap(px(14.0))
                        .child(input_shell(
                            theme,
                            "Server port",
                            div().w(px(190.0)).child(self.server_port.clone()),
                        ))
                        .child(input_shell(
                            theme,
                            "RAM (MB)",
                            div().w(px(190.0)).child(self.world_ram.clone()),
                        )),
                )
                .child(input_shell(theme, "MOTD", self.motd.clone()))
                .child(
                    button(
                        theme,
                        "save-prefs",
                        "Save runtime settings",
                        BtnKind::Primary,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.save_prefs(cx))),
                ),
        );
        page = page.child(
            card(theme)
                .max_w(px(820.0))
                .child(title(theme, 17.0, "World files"))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .child(
                                    text(12.5, theme.ink)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(world.record.repo_full_name.clone()),
                                )
                                .child(text(11.0, theme.faint).child(format!(
                                    "Minecraft {}",
                                    world.config.minecraft_version
                                ))),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    button(theme, "copy-world-path", "Copy path", BtnKind::Ghost)
                                        .on_click(cx.listener({
                                            let path = world.record.repo_full_name.clone();
                                            move |_, _, _, cx| {
                                                cx.write_to_clipboard(
                                                    gpui::ClipboardItem::new_string(path.clone()),
                                                );
                                            }
                                        })),
                                )
                                .child(
                                    button(
                                        theme,
                                        "open-world-files",
                                        "Open local files",
                                        BtnKind::Soft,
                                    )
                                    .on_click(
                                        cx.listener(|this, _, _, _| this.open_world_folder()),
                                    ),
                                ),
                        ),
                ),
        );
        let mut danger = card(theme)
            .max_w(px(820.0))
            .border_color(theme.danger.opacity(0.28))
            .child(title(theme, 17.0, "Danger zone"));
        danger = danger.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            text(12.5, theme.ink)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Delete local copy"),
                        )
                        .child(
                            text(11.0, theme.faint)
                                .child("The GitHub world and its history stay untouched."),
                        ),
                )
                .child(
                    button(
                        theme,
                        "delete-local",
                        if self.confirm_delete {
                            "Confirm delete"
                        } else {
                            "Delete local copy"
                        },
                        BtnKind::Danger,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.delete_local_copy(cx))),
                ),
        );
        if is_owner {
            danger = danger.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                text(12.5, theme.danger)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Delete GitHub repository"),
                            )
                            .child(text(11.0, theme.faint).child(
                                "Permanently deletes the private repository and this local copy.",
                            )),
                    )
                    .child(
                        button(
                            theme,
                            "delete-repository",
                            if self.confirm_repo_delete {
                                "Confirm delete repository"
                            } else {
                                "Delete repository"
                            },
                            BtnKind::Danger,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.delete_repository(cx))),
                    ),
            );
        }
        page.child(danger)
    }

    fn requests_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let mut page = div().flex().flex_col().w_full().gap(px(16.0));
        page = page.child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(title(theme, 56.0, "Requests"))
                        .child(body(theme, "Private world requests from your friends. Accepting here adds the world and links your device.")),
                )
                .child(
                    button(theme, "refresh-requests", "Refresh", BtnKind::Soft)
                        .on_click(cx.listener(|this, _, _, _| this.refresh_invites())),
                ),
        );
        if let Some(url) = self.browser_url.clone() {
            page = page.child(
                card(theme)
                    .bg(theme.amber.opacity(0.08))
                    .border_color(theme.amber.opacity(0.28))
                    .child(
                        text(13.0, theme.amber)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("GitHub needs one browser approval"),
                    )
                    .child(text(12.0, theme.muted).child(format!(
                        "Open {url}, accept the invitation, then press I approved."
                    )))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                button(theme, "open-invite", "Open invitation", BtnKind::Soft)
                                    .on_click(
                                        cx.listener(move |this, _, _, _| {
                                            this.open_url(url.clone())
                                        }),
                                    ),
                            )
                            .child(
                                button(theme, "approved-invite", "I approved", BtnKind::Primary)
                                    .on_click(cx.listener(|this, _, _, _| this.import_invited())),
                            ),
                    ),
            );
        }
        if self.invitations.is_empty() {
            page = page.child(
                card(theme)
                    .items_center()
                    .justify_center()
                    .py(px(46.0))
                    .child(text(24.0, theme.accent_soft).child("◇"))
                    .child(title(theme, 17.0, "No pending requests"))
                    .child(body(theme, "When a friend adds your GitHub username to a world, it appears here automatically.")),
            );
        } else {
            let invites = self.invitations.clone();
            let mut list = div().flex().flex_col().w_full().gap(px(9.0));
            for invite in invites {
                let accept = invite.clone();
                let id = invite.id;
                let inviter = if invite.inviter.is_empty() {
                    invite.owner.clone()
                } else {
                    invite.inviter.clone()
                };
                list = list.child(
                    card(theme)
                        .flex_row()
                        .items_center()
                        .gap(px(14.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(42.0))
                                .bg(theme.accent.opacity(0.16))
                                .text_color(theme.accent_soft)
                                .text_size(px(18.0))
                                .child("◇"),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .flex_1()
                                .min_w_0()
                                .child(
                                    text(13.0, theme.ink)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(invite.repo_full_name.clone()),
                                )
                                .child(
                                    text(11.0, theme.faint)
                                        .child(format!("Requested by {inviter}")),
                                ),
                        )
                        .child(
                            button(theme, ("decline", id), "Decline", BtnKind::Ghost).on_click(
                                cx.listener(move |this, _, _, _| this.decline_invite(id)),
                            ),
                        )
                        .child(
                            button(theme, ("accept", id), "Accept", BtnKind::Primary).on_click(
                                cx.listener(move |this, _, _, _| {
                                    this.accept_invite(accept.clone())
                                }),
                            ),
                        ),
                );
            }
            page = page.child(list);
        }
        page
    }

    fn settings_page(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let mut page = div().flex().flex_col().w_full().gap(px(16.0));
        page = page.child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(title(theme, 56.0, "Settings"))
                .child(body(
                    theme,
                    "Per-device appearance and runtime preferences. GitHub account controls are in the account menu.",
                )),
        );

        let mut presets = div().flex().flex_wrap().gap(px(8.0));
        for (index, preset) in [
            ThemePreset::Horizon,
            ThemePreset::Sunrise,
            ThemePreset::HyprNeon,
            ThemePreset::DeepOcean,
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.config.theme_preset == preset;
            let look = Theme::dark().with_preset(preset);
            presets = presets.child(
                div()
                    .id(("preset", index))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .w(px(174.0))
                    .p(px(10.0))
                    .rounded(px(crate::theme::RADIUS_MD))
                    .cursor_pointer()
                    .bg(look.page)
                    .border_1()
                    .border_color(if active {
                        look.accent
                    } else {
                        theme.border_soft()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_preset(preset, cx)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                text(12.0, look.ink)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Aa"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(20.0))
                                    .px(px(8.0))
                                    .rounded(px(crate::theme::RADIUS_SM))
                                    .bg(look.accent)
                                    .text_size(px(10.0))
                                    .text_color(look.on_accent)
                                    .child("Play"),
                            ),
                    )
                    .child(
                        text(10.5, look.ink_soft)
                            .font_weight(FontWeight::MEDIUM)
                            .child(if active {
                                format!("{}  ✓", preset.label())
                            } else {
                                preset.label().to_string()
                            }),
                    )
                    .child(text(9.5, look.muted).child(preset.subtitle())),
            );
        }
        let mut modes = div().flex().gap(px(8.0));
        for (index, (label, mode)) in [
            ("System", ThemeMode::System),
            ("Light", ThemeMode::Light),
            ("Dark", ThemeMode::Dark),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.theme_mode == mode;
            modes = modes.child(
                div()
                    .id(("theme", index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(36.0))
                    .px(px(18.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if active {
                        theme.accent.opacity(0.18)
                    } else {
                        theme.page_deep
                    })
                    .border_1()
                    .border_color(if active {
                        theme.accent.opacity(0.5)
                    } else {
                        theme.border_soft()
                    })
                    .text_size(px(12.0))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active {
                        theme.accent_soft
                    } else {
                        theme.muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_theme(mode, cx)))
                    .child(label),
            );
        }
        let mut accents = div().flex().flex_wrap().gap(px(8.0));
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
            let color = accent_swatch(accent);
            accents = accents.child(
                div()
                    .id(("accent", index))
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .h(px(34.0))
                    .px(px(10.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if active {
                        theme.panel_hover
                    } else {
                        theme.page_deep
                    })
                    .border_1()
                    .border_color(if active { color } else { theme.border_soft() })
                    .text_size(px(11.5))
                    .text_color(if active { theme.ink } else { theme.muted })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_accent(accent, cx)))
                    .child(div().size(px(12.0)).rounded_full().bg(color))
                    .child(accent.label()),
            );
        }
        let mut fonts = div().flex().gap(px(8.0));
        for (index, font) in [
            FontChoice::System,
            FontChoice::Rounded,
            FontChoice::Mono,
            FontChoice::Serif,
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.config.font == font;
            fonts = fonts.child(
                div()
                    .id(("font", index))
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(34.0))
                    .px(px(14.0))
                    .cursor_pointer()
                    .rounded(px(crate::theme::RADIUS_MD))
                    .bg(if active {
                        theme.accent.opacity(0.16)
                    } else {
                        theme.page_deep
                    })
                    .border_1()
                    .border_color(if active {
                        theme.accent.opacity(0.45)
                    } else {
                        theme.border_soft()
                    })
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active {
                        theme.accent_soft
                    } else {
                        theme.muted
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_font(font, cx)))
                    .child(font.label()),
            );
        }
        page = page.child(
            card(theme)
                .child(title(theme, 16.0, "Appearance"))
                .child(text(12.0, theme.muted).child("Theme, accent and typeface. Changes apply immediately and are saved on this device."))
                .child(section_row(theme, "Preset", presets))
                .child(section_row(theme, "Theme", modes))
                .child(section_row(theme, "Accent", accents))
                .child(section_row(theme, "Font", fonts)),
        );
        page = page.child(
            card(theme)
                .child(title(theme, 16.0, "This device"))
                .child(
                    div()
                        .flex()
                        .gap(px(14.0))
                        .child(input_shell(
                            theme,
                            "Device name",
                            div().w(px(280.0)).child(self.device_name.clone()),
                        ))
                        .child(input_shell(
                            theme,
                            "Force takeover after hours",
                            div().w(px(190.0)).child(self.force_hours.clone()),
                        )),
                )
                .child(
                    button(
                        theme,
                        "save-device",
                        "Save device settings",
                        BtnKind::Primary,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.save_device(cx))),
                ),
        );
        let data_dir = self
            .health
            .as_ref()
            .map(|h| h.data_dir.to_string_lossy().to_string())
            .unwrap_or_default();
        page = page.child(
            card(theme)
                .child(title(theme, 16.0, "Data folder"))
                .child(
                    text(12.0, theme.muted)
                        .font_family(crate::theme::FONT_MONO)
                        .child(data_dir.clone()),
                )
                .child(
                    button(theme, "open-folder", "Open folder", BtnKind::Soft).on_click(
                        cx.listener(move |this, _, _, _| this.open_path(data_dir.clone())),
                    ),
                ),
        );
        page
    }
}

fn busy_toast(theme: Theme, label: String) -> gpui::Div {
    div()
        .absolute()
        .bottom(px(24.0))
        .right(px(24.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .h(px(42.0))
        .px(px(15.0))
        .rounded(px(crate::theme::RADIUS_MD))
        .bg(theme.panel)
        .border_1()
        .border_color(theme.accent.opacity(0.35))
        .text_size(px(12.0))
        .text_color(theme.ink)
        .child(
            div()
                .size(px(8.0))
                .rounded_full()
                .bg(theme.accent)
                .with_animation(
                    "busy-dot",
                    Animation::new(Duration::from_millis(850)).repeat_synced(),
                    |d, t| d.opacity(0.35 + 0.65 * t),
                ),
        )
        .child(label)
        .child(text(11.0, theme.faint).child("…"))
}

impl Render for SyncraftApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_theme(window, cx);
        let theme = self.theme;
        let busy = self.busy.clone();
        let mut root = background(theme);
        if self.screen == Screen::Login {
            root = root.child(
                div()
                    .flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .p(px(24.0))
                    .child(self.login_page(cx)),
            );
        } else {
            let rail = self.rail(cx);
            let topbar = self.topbar(cx);
            let page = self.page(cx);
            let page_key = format!("page-{:?}-{:?}-{:?}", self.screen, self.tab, self.selected);
            let page = page.with_animation(
                ElementId::Name(page_key.into()),
                Animation::new(Duration::from_millis(180)),
                |d, t| d.opacity(t),
            );
            root = root.child(
                div().flex().size_full().child(rail).child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .child(topbar)
                        .child(page),
                ),
            );
            if self.account_menu_open && self.user.is_some() {
                root = root.child(self.account_menu(cx));
            }
        }
        if let Some(label) = busy {
            root = root.child(busy_toast(theme, label));
        }
        root.into_any_element()
    }
}
