//! Rune screens. Everything here is presentation; all work goes through `State` into `Core`.

use std::sync::OnceLock;

use rune::tok::type_;
use rune::{Color, Cursor, Cx, El, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Callout, ControlSize, Field, Kit, Progress,
    ScrollBar as _, SegmentedControl, Select, Spinner, Switch, TextInput, root,
};
use syncraft_core::events::WorldCard;
use syncraft_core::models::{
    LockFile, ServerPhase, ServerStatus, SyncStatus, WorldConfig, WorldRecord, WorldState,
};

use crate::state::{Screen, State, WorldTab};
use syncraft_core::config::ThemeMode;

fn kit(dark: bool) -> &'static Kit {
    static DARK: OnceLock<Kit> = OnceLock::new();
    static LIGHT: OnceLock<Kit> = OnceLock::new();
    if dark {
        DARK.get_or_init(|| Kit::neutral(true))
    } else {
        LIGHT.get_or_init(|| Kit::neutral(false))
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = if s.demo {
        s.dark.unwrap_or(cx.system_dark())
    } else {
        match s.theme {
            ThemeMode::System => cx.system_dark(),
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    };
    let k = kit(dark);
    let mut layer: Vec<El> = Vec::new();
    let body = match s.screen {
        Screen::Login => login_screen(s, k, &mut layer),
        Screen::Home => shell(s, k, &mut layer, home_screen),
        Screen::NewWorld => shell(s, k, &mut layer, new_world_screen),
        Screen::World => shell(s, k, &mut layer, world_screen),
        Screen::Invitations => shell(s, k, &mut layer, invitations_screen),
        Screen::Settings => shell(s, k, &mut layer, global_settings_screen),
    };
    root(body, layer)
}

fn shell(
    s: &State,
    k: &Kit,
    _layer: &mut Vec<El>,
    content: fn(&State, &Kit, &mut Vec<El>) -> El,
) -> El {
    let body = el()
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .child(sidebar(s, k));
    let mut content_column = col().key("main").w_full().padding(26.0).gap(16.0);
    if s.in_flight > 0 {
        content_column = content_column.child(working_strip(k));
    }
    if let Some(error) = &s.error {
        content_column = content_column.child(error_callout(k, error));
    }
    if let Some(notice) = &s.notice {
        content_column = content_column.child(
            Callout::success()
                .title("Done")
                .description(notice.clone())
                .on_close(|s: &mut State| s.notice = None)
                .build(k),
        );
    }
    let content_el = content(s, k, _layer);
    let content_column = content_column.child(content_el);
    // Rune measures a scroll's first child. Keep the padding/margins on this content column,
    // never on the scroll viewport itself.
    let viewport = col()
        .key("page-scroll")
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_bar(k)
        .child(content_column);
    let main_area = col()
        .pin(Some(229.0), Some(0.0), Some(0.0), Some(0.0))
        .min_h(0.0)
        .child(viewport);
    body.child(
        el().absolute(228.0, 0.0)
            .w(1.0)
            .h_full()
            .fill(k.c.border_base),
    )
    .child(main_area)
}

fn sidebar(s: &State, k: &Kit) -> El {
    let user_label = s
        .user
        .as_ref()
        .map(|u| format!("@{}", u.login))
        .unwrap_or_else(|| "Not signed in".into());
    let invitations = if s.invitations.is_empty() {
        String::new()
    } else {
        format!(" ({})", s.invitations.len())
    };
    let mut nav = col().gap(4.0);
    nav = nav.child(nav_item(k, "Worlds", s.screen == Screen::Home, |s| {
        s.screen = Screen::Home;
        s.refresh_worlds();
    }));
    nav = nav.child(nav_item(
        k,
        &format!("Invitations{invitations}"),
        s.screen == Screen::Invitations,
        |s| {
            s.screen = Screen::Invitations;
            s.refresh_invitations();
        },
    ));
    nav = nav.child(nav_item(
        k,
        "Global settings",
        s.screen == Screen::Settings,
        |s| {
            s.screen = Screen::Settings;
            s.refresh_health_and_jres();
        },
    ));
    let new_world = Button::new("New world")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .on_press(|s: &mut State| {
            s.screen = Screen::NewWorld;
            if s.versions.is_empty() {
                s.load_versions(s.versions_include_snapshots);
            }
        })
        .build(k);
    let footer = col()
        .gap(8.0)
        .child(
            text(user_label)
                .font(k.ty.small_medium)
                .color(k.c.text_base),
        )
        .child(
            text(if s.user.is_some() {
                "GitHub connected"
            } else {
                "Sign in to sync"
            })
            .font(k.ty.caption())
            .color(k.c.text_faint),
        )
        .child(
            Button::new(if s.user.is_some() {
                "Sign out"
            } else {
                "Sign in"
            })
            .variant(ButtonVariant::GhostMuted)
            .control_size(ControlSize::Small)
            .on_press(|s: &mut State| {
                if s.user.is_some() {
                    s.logout();
                } else {
                    s.screen = Screen::Login;
                }
            })
            .build(k),
        );
    let top_inset = if cfg!(target_os = "macos") {
        42.0
    } else {
        16.0
    };
    col()
        .key("sidebar")
        .w(228.0)
        .h_full()
        .padding(16.0)
        .pt(top_inset)
        .gap(14.0)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(
            row()
                .gap(9.0)
                .center_y()
                .child(el().size(28.0, 28.0).radius(8.0).fill(k.c.bg_accent))
                .child(text("Syncraft").font(k.ty.ui_medium).color(k.c.text_base)),
        )
        .child(new_world)
        .child(nav)
        .child(el().grow(1.0))
        .child(footer)
}

fn nav_item(k: &Kit, label: &str, active: bool, on_press: impl Fn(&mut State) + 'static) -> El {
    let item = row()
        .key(format!("nav-{label}"))
        .h(34.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.sm)
        .fill(if active {
            k.c.layer_02
        } else {
            Color::TRANSPARENT
        })
        .role("button")
        .label(label.to_string())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .child(
            text(label.to_string())
                .font(k.ty.ui_compact)
                .color(if active {
                    k.c.text_base
                } else {
                    k.c.text_muted
                })
                .a11y_hidden(),
        )
        .on_press(on_press);
    k.focus_ring(k.interactive(item), 2.0, 1.0)
}

fn working_strip(k: &Kit) -> El {
    row()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .radius(k.radius.sm)
        .fill(k.c.layer_02)
        .child(Spinner::new().size(14.0).color(k.c.text_accent).build(k))
        .child(
            text("Working…")
                .font(k.ty.small_medium)
                .color(k.c.text_muted),
        )
}

fn error_callout(k: &Kit, error: &crate::state::UiError) -> El {
    let description = match &error.action {
        Some(action) => format!("{}\n{}", error.message, action),
        None => error.message.clone(),
    };
    Callout::danger()
        .title("Something went wrong")
        .description(description)
        .action(
            Button::new("Dismiss")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.error = None)
                .build(k),
        )
        .build(k)
}

// ---------------------------------------------------------------------------
// Login

fn login_screen(s: &State, k: &Kit, _layer: &mut Vec<El>) -> El {
    let configured = s
        .health
        .as_ref()
        .map(|h| h.github_configured)
        .unwrap_or(true);
    let mut card = col()
        .key("login-card")
        .w(560.0)
        .padding(30.0)
        .gap(18.0)
        .radius(k.radius.xl)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(el().size(46.0, 46.0).radius(14.0).fill(k.c.bg_accent))
        .child(text("Syncraft").font(type_::TITLE).color(k.c.text_base))
        .child(
            text("Minecraft worlds with friends, without port forwarding.")
                .font(k.ty.body)
                .color(k.c.text_muted)
                .wrap(),
        );
    if let Some(error) = &s.error {
        card = card.child(error_callout(k, error));
    }
    if !configured {
        card = card.child(
            Callout::warning()
                .title("Sign-in unavailable in this build")
                .description("This build does not include Syncraft's public GitHub App ID. Official releases include it; users never enter it themselves.")
                .build(k),
        );
    }
    if let Some(code) = &s.login.device_code {
        card = card.child(
            Callout::info()
                .title("Enter this code on GitHub")
                .description("Open github.com/login/device, sign in, and enter the code below. Syncraft will continue automatically.")
                .build(k),
        );
        card = card.child(
            row()
                .w_full()
                .gap(10.0)
                .center_y()
                .child(
                    text(code.user_code.clone())
                        .font(k.ty.mono.lh(28.0))
                        .color(k.c.text_base)
                        .padding(12.0)
                        .radius(k.radius.sm)
                        .fill(k.c.layer_02)
                        .grow(1.0),
                )
                .child(
                    Button::new("Copy code")
                        .on_press_tx(|s: &mut State, tx: &mut Tx| {
                            if let Some(code) = &s.login.device_code {
                                tx.copy(&code.user_code);
                            }
                        })
                        .build(k),
                ),
        );
        card = card.child(
            row()
                .gap(10.0)
                .child(
                    Button::new("Open GitHub again")
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut State| {
                            if let Some(code) = &s.login.device_code {
                                let url = code.verification_uri.clone();
                                s.open_browser(url);
                            }
                        })
                        .build(k),
                )
                .child(if s.demo {
                    el().size(16.0, 16.0).radius(8.0).fill(k.c.text_accent)
                } else {
                    Spinner::new().size(16.0).color(k.c.text_accent).build(k)
                })
                .child(
                    text("Waiting for authorization…")
                        .font(k.ty.caption())
                        .color(k.c.text_muted),
                ),
        );
    } else {
        card = card.child(
            Button::new(if s.login.starting {
                "Opening GitHub…"
            } else if configured {
                "Continue with GitHub"
            } else {
                "Continue with GitHub (unavailable)"
            })
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Large)
            .expanded(false)
            .disabled(s.login.starting || !configured)
            .on_press(|s: &mut State| s.start_login())
            .build(k),
        );
        card = card.child(
            text("Syncraft opens GitHub in your browser, shows a short code, and waits for you to authorize it. It never asks for your GitHub password.")
                .font(k.ty.caption()).color(k.c.text_faint),
        );
    }
    card = card.child(
        row().gap(8.0).child(
            Button::new("Continue offline")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .on_press(|s: &mut State| s.screen = Screen::Home)
                .build(k),
        ),
    );
    el().w_full()
        .h_full()
        .center()
        .fill(k.c.bg_base)
        .child(card)
}

// ---------------------------------------------------------------------------
// Home

fn home_screen(s: &State, k: &Kit, _layer: &mut Vec<El>) -> El {
    let mut page = col().w_full().gap(16.0);
    let mut actions = row().gap(8.0);
    actions = actions.child(
        Button::new("Invitations")
            .variant(ButtonVariant::Outline)
            .on_press(|s: &mut State| {
                s.screen = Screen::Invitations;
                s.refresh_invitations();
            })
            .build(k),
    );
    actions = actions.child(
        Button::new("New world")
            .variant(ButtonVariant::Contrast)
            .on_press(|s: &mut State| {
                s.screen = Screen::NewWorld;
                if s.versions.is_empty() {
                    s.load_versions(s.versions_include_snapshots);
                }
            })
            .build(k),
    );
    page = page.child(page_header(
        k,
        "Worlds",
        "Pick up a world, or start a new one.",
        actions,
    ));
    if s.worlds.is_empty() {
        page = page.child(empty_state(k, "No worlds yet", "Create a world to get a private GitHub repo, a matching Java runtime, and a vanilla server.", "Create your first world", |s| {
            s.screen = Screen::NewWorld;
            if s.versions.is_empty() {
                s.load_versions(s.versions_include_snapshots);
            }
        }));
    } else {
        let mut list = col().gap(10.0).w_full();
        for card in &s.worlds {
            list = list.child(world_card(s, k, card));
        }
        page = page.child(list);
    }
    page
}

fn world_card(s: &State, k: &Kit, card: &WorldCard) -> El {
    let lock = card.lock.as_ref();
    let mine = lock.map(|lock| s.lock_is_mine(lock)).unwrap_or(false);
    let (status, variant) = if card.server.phase == ServerPhase::Running && mine {
        ("Hosting by you", BadgeVariant::Success)
    } else if mine {
        ("You hold the host lock", BadgeVariant::Warning)
    } else if let Some(lock) = lock {
        (
            if lock.is_stale(12) {
                "Lock maybe stale"
            } else {
                "Hosted by a friend"
            },
            if lock.is_stale(12) {
                BadgeVariant::Warning
            } else {
                BadgeVariant::Accent
            },
        )
    } else {
        ("Idle", BadgeVariant::Neutral)
    };
    let id = card.record.repo_name.clone();
    let members = card.config.as_ref().map(|c| c.members.len()).unwrap_or(0);
    let lock_line = lock
        .map(|l| {
            format!(
                "{} · {} · {} · {}",
                l.holder,
                l.device,
                if l.iroh_id.is_empty() {
                    "no bridge id"
                } else {
                    "bridge ready"
                },
                syncraft_core::sync::lock::human_age(l)
            )
        })
        .unwrap_or_else(|| "Nobody is hosting".to_string());
    let body = col()
        .w_full()
        .padding(18.0)
        .gap(8.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(
            row()
                .w_full()
                .justify_between()
                .gap(12.0)
                .center_y()
                .child(
                    col()
                        .gap(3.0)
                        .grow(1.0)
                        .child(
                            text(card.record.name.clone())
                                .font(k.ty.ui_medium)
                                .color(k.c.text_base),
                        )
                        .child(
                            text(format!(
                                "Minecraft {} · {} members{}",
                                card.record.minecraft_version,
                                members,
                                if card.local_copy {
                                    ""
                                } else {
                                    " · join mode, no download"
                                }
                            ))
                            .font(k.ty.caption())
                            .color(k.c.text_faint),
                        ),
                )
                .child(Badge::new(status).variant(variant).build(k)),
        )
        .child(
            text(lock_line)
                .font(k.ty.caption())
                .color(k.c.text_muted)
                .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    Badge::new(if card.local_copy {
                        "Local copy"
                    } else {
                        "No local copy"
                    })
                    .variant(BadgeVariant::Subtle)
                    .build(k),
                )
                .child(
                    Badge::new(card.record.repo_full_name.clone())
                        .mono()
                        .variant(BadgeVariant::Neutral)
                        .build(k),
                ),
        );
    let body = body
        .role("button")
        .label(format!("Open {}", card.record.name))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| s.open_world(id.clone()));
    k.focus_ring(k.interactive(body), 2.0, 2.0)
}

fn empty_state(
    k: &Kit,
    title: &str,
    body: &str,
    action: &str,
    on_press: impl Fn(&mut State) + 'static,
) -> El {
    col()
        .w_full()
        .center()
        .padding(60.0)
        .gap(12.0)
        .radius(k.radius.xl)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(
            text(title.to_string())
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(body.to_string())
                .font(k.ty.body)
                .color(k.c.text_muted)
                .max_lines(3),
        )
        .child(
            Button::new(action)
                .variant(ButtonVariant::Contrast)
                .on_press(on_press)
                .build(k),
        )
}

// ---------------------------------------------------------------------------
// New world

fn new_world_screen(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut page = col().w_full().gap(16.0);
    page = page.child(page_header(
        k,
        "New world",
        "Syncraft creates a private GitHub repository and downloads the official server runtime.",
        Button::new("Back")
            .variant(ButtonVariant::GhostMuted)
            .on_press(|s: &mut State| s.screen = Screen::Home)
            .build(k),
    ));
    let name_input = TextInput::new(&s.new_name)
        .label("World name")
        .placeholder("Friends SMP")
        .width(None)
        .on_edit(|s: &mut State| &mut s.new_name)
        .build(k);
    let name = Field::new()
        .label("World name")
        .prefix("This becomes a private repo named syncraft-<slug>.")
        .control(name_input)
        .build(k);
    let labels: Vec<String> = s.versions.iter().map(|v| v.id.clone()).collect();
    let select = Select::new("version", &labels)
        .label("Minecraft version")
        .placeholder(if s.versions_loading {
            "Loading versions…"
        } else {
            "Pick a version"
        })
        .current(s.selected_version.as_deref())
        .open(s.open_select.as_deref() == Some("version"))
        .on_toggle(|s: &mut State| {
            s.open_select = if s.open_select.as_deref() == Some("version") {
                None
            } else {
                Some("version".into())
            };
        })
        .on_close(|s: &mut State| s.open_select = None)
        .on_choose(|s: &mut State, value: &str, _: &mut Tx| {
            s.selected_version = Some(value.to_string());
            s.open_select = None;
        })
        .build(k, layer);
    let version = Field::new()
        .label("Minecraft version")
        .prefix("Official Mojang Java Edition versions only.")
        .control(select)
        .build(k);
    let snapshots = Switch::new(s.versions_include_snapshots)
        .label("Include snapshots")
        .description("Snapshots can break worlds. Use a release unless you know why.")
        .on_toggle(|s: &mut State| {
            let next = !s.versions_include_snapshots;
            s.load_versions(next);
        })
        .build(k);
    let ram_input = TextInput::new(&s.new_ram)
        .label("RAM in MB")
        .width(Some(140.0))
        .on_edit(|s: &mut State| &mut s.new_ram)
        .build(k);
    let ram = Field::new()
        .label("RAM (MB)")
        .prefix("4096 is a good start for a few friends.")
        .control(ram_input)
        .build(k);
    let create = Button::new("Create world")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Large)
        .expanded(false)
        .disabled(s.in_flight > 0 || s.versions_loading)
        .on_press(|s: &mut State| s.create_world())
        .build(k);
    let form = col()
        .w_full()
        .padding(20.0)
        .gap(14.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(name)
        .child(version)
        .child(snapshots)
        .child(ram)
        .child(row().w_full().justify_start().child(create));
    page = page.child(form);
    if !s.progress.is_empty() {
        let mut progress = col()
            .w_full()
            .padding(16.0)
            .gap(10.0)
            .radius(k.radius.md)
            .fill(k.c.layer_02);
        for item in &s.progress {
            progress = progress.child(
                Progress::new(item.pct)
                    .label(item.task.clone())
                    .show_value()
                    .build(k),
            );
        }
        page = page.child(progress);
    }
    page = page.child(
        Callout::info()
            .title("Before you host")
            .description("After creating the world, open Members and add your Minecraft username. The whitelist is rebuilt before every start.")
            .build(k),
    );
    page
}

// ---------------------------------------------------------------------------
// World detail

fn world_screen(s: &State, k: &Kit, layer: &mut Vec<El>) -> El {
    let Some(world) = &s.world else {
        return col()
            .w_full()
            .h_full()
            .center()
            .child(Spinner::new().size(24.0).color(k.c.text_accent).build(k));
    };
    let mut page = col().w_full().grow(1.0).min_h(0.0).gap(16.0);
    let status = status_badge_text(s, world);
    let header_actions = row()
        .gap(8.0)
        .child(Badge::new(status.0).variant(status.1).build(k))
        .child(
            Button::new("Back")
                .variant(ButtonVariant::GhostMuted)
                .on_press(|s: &mut State| {
                    s.screen = Screen::Home;
                    s.refresh_worlds();
                })
                .build(k),
        );
    page = page.child(page_header(
        k,
        &world.config.name,
        &format!(
            "Minecraft {} · {}",
            world.config.minecraft_version, world.record.repo_full_name
        ),
        header_actions,
    ));
    let tabs = ["Play", "Console", "Members", "Settings"];
    let selected_tab = match s.tab {
        WorldTab::Play => 0,
        WorldTab::Console => 1,
        WorldTab::Members => 2,
        WorldTab::Settings => 3,
    };
    page = page.child(
        SegmentedControl::new(&tabs, Some(selected_tab))
            .label("World sections")
            .as_tabs()
            .fit()
            .on_pick(|s: &mut State, index: usize, _: &mut Tx| {
                s.tab = match index {
                    1 => WorldTab::Console,
                    2 => WorldTab::Members,
                    3 => WorldTab::Settings,
                    _ => WorldTab::Play,
                };
            })
            .build(k),
    );
    page = page.child(match s.tab {
        WorldTab::Play => play_tab(s, k, world),
        WorldTab::Console => console_tab(s, k, world),
        WorldTab::Members => members_tab(s, k, world, layer),
        WorldTab::Settings => world_settings_tab(s, k, world),
    });
    page
}

fn status_badge_text(s: &State, world: &WorldState) -> (String, BadgeVariant) {
    if s.is_hosting() || (world.server.phase == ServerPhase::Running && s.is_host()) {
        ("Hosting by you".into(), BadgeVariant::Success)
    } else if let Some(lock) = &world.lock {
        if lock.is_stale(s.stale_after_hours()) {
            (
                format!("Stale lock by {}", lock.holder),
                BadgeVariant::Warning,
            )
        } else {
            (format!("Hosted by {}", lock.holder), BadgeVariant::Accent)
        }
    } else {
        ("Idle".into(), BadgeVariant::Neutral)
    }
}

fn play_tab(s: &State, k: &Kit, world: &WorldState) -> El {
    let mut page = col().w_full().gap(14.0);
    let hosting = s.is_hosting();
    let has_lock = world.lock.is_some();
    let mine = s.is_host();
    let stale = s.lock_is_stale();
    let primary = if hosting {
        Button::new("Stop hosting")
            .variant(ButtonVariant::Danger)
            .control_size(ControlSize::Large)
            .on_press(|s: &mut State| s.stop_hosting())
            .build(k)
    } else if mine && has_lock {
        Button::new("Save world & release lock")
            .variant(ButtonVariant::Danger)
            .control_size(ControlSize::Large)
            .on_press(|s: &mut State| s.stop_hosting())
            .build(k)
    } else if has_lock {
        Button::new(if s.bridge_address.is_some() {
            "Stop bridge"
        } else {
            "Join world"
        })
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Large)
        .on_press(|s: &mut State| {
            if s.bridge_address.is_some() {
                s.stop_bridge();
            } else {
                s.join_world();
            }
        })
        .build(k)
    } else {
        Button::new("Start hosting")
            .variant(ButtonVariant::Contrast)
            .control_size(ControlSize::Large)
            .disabled(s.in_flight > 0)
            .on_press(|s: &mut State| s.start_hosting(false))
            .build(k)
    };
    let mut actions = row().gap(10.0).center_y().child(primary);
    if s.bridge_address.is_some() && !has_lock && !hosting {
        actions = actions.child(
            Button::new("Stop bridge")
                .variant(ButtonVariant::Outline)
                .on_press(|s: &mut State| s.stop_bridge())
                .build(k),
        );
    }
    if stale && !hosting {
        actions = actions.child(
            Button::new(if s.confirm_force { "Confirm force takeover" } else { "Force take over" })
                .variant(ButtonVariant::Danger)
                .on_press(|s: &mut State| {
                    if s.confirm_force {
                        s.start_hosting(true);
                    } else {
                        s.confirm_force = true;
                        s.set_notice("Force takeover can lose the stale host's unpushed progress. Press Confirm force takeover to proceed.");
                    }
                })
                .build(k),
        );
    }
    let summary = if hosting {
        "The server is running on this device. Friends join over iroh at their own localhost bridge."
            .to_string()
    } else if mine && has_lock {
        "You hold the host lock, but the server is not running. Save the world and release the lock so a friend can host."
            .to_string()
    } else if let Some(lock) = &world.lock {
        format!(
            "{} ({}) has held the lock for {}. Join instead of starting a second host.",
            lock.holder,
            lock.device,
            syncraft_core::sync::lock::human_age(lock)
        )
    } else {
        "Nobody is hosting. Start the server, and Syncraft will take the host lock and push it before launching.".into()
    };
    let hero = col()
        .w_full()
        .padding(22.0)
        .gap(12.0)
        .radius(k.radius.xl)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(
            text(if hosting {
                "Your server is live"
            } else if has_lock {
                "A friend is hosting"
            } else {
                "Ready when you are"
            })
            .font(k.ty.ui_medium)
            .color(k.c.text_base),
        )
        .child(
            text(summary)
                .font(k.ty.body)
                .color(k.c.text_muted)
                .max_lines(3),
        )
        .child(actions);
    page = page.child(hero);
    if s.needs_eula {
        page = page.child(
            Callout::warning()
                .title("Minecraft EULA")
                .description("Minecraft requires accepting the EULA before the server can start. Syncraft only writes eula.txt after you accept.")
                .action(
                    row().gap(8.0)
                        .child(Button::new("Accept EULA").variant(ButtonVariant::Contrast).on_press(|s: &mut State| s.accept_eula()).build(k))
                        .child(Button::new("Read EULA").variant(ButtonVariant::Outline).on_press(|s: &mut State| s.open_browser(syncraft_core::server::eula::EULA_URL.to_string())).build(k)),
                )
                .build(k),
        );
    }
    if s.bridge_address.is_some() || has_lock || hosting {
        let address = if hosting {
            format!("localhost:{}", s.server_port.text.trim())
        } else {
            s.bridge_address
                .clone()
                .or_else(|| world.bridge_location.clone())
                .unwrap_or_else(|| "localhost:25565".into())
        };
        let mut address_card = col()
            .w_full()
            .padding(18.0)
            .gap(8.0)
            .radius(k.radius.lg)
            .fill(k.c.layer_02)
            .child(
                text("Minecraft server address")
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted),
            )
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .child(
                        text(address.clone())
                            .font(k.ty.mono.lh(24.0))
                            .color(k.c.text_base)
                            .grow(1.0),
                    )
                    .child(
                        Button::new("Copy")
                            .variant(ButtonVariant::Outline)
                            .control_size(ControlSize::Small)
                            .on_press_tx(move |_: &mut State, tx: &mut Tx| tx.copy(&address))
                            .build(k),
                    ),
            );
        if let Some(error) = &s.bridge_error {
            address_card = address_card.child(
                text(error.clone())
                    .font(k.ty.caption())
                    .color(k.c.danger.fg),
            );
        }
        page = page.child(address_card);
    }
    page = page.child(sync_card(k, world));
    page
}

fn sync_card(k: &Kit, world: &WorldState) -> El {
    let sync = &world.sync;
    let status = if !sync.has_clone {
        "Join mode: no clone on this device"
    } else if sync.clean {
        "No uncommitted changes"
    } else {
        "Local changes are not committed"
    };
    let diff = format!("↑{} unpushed · ↓{} behind", sync.ahead, sync.behind);
    col()
        .w_full()
        .padding(18.0)
        .gap(7.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(
            text("Sync status")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(status.to_string())
                .font(k.ty.body)
                .color(k.c.text_muted),
        )
        .child(text(diff).font(k.ty.caption()).color(k.c.text_faint))
        .child(
            text(
                sync.last_commit
                    .clone()
                    .unwrap_or_else(|| "No commit information".into()),
            )
            .font(k.ty.mono)
            .color(k.c.text_faint),
        )
}

fn console_tab(s: &State, k: &Kit, world: &WorldState) -> El {
    let hosting = s.is_hosting();
    let lines = s
        .selected
        .as_ref()
        .and_then(|id| s.console_by_world.get(id))
        .cloned()
        .unwrap_or_default();
    let mut log = col()
        .key("console-log")
        .w_full()
        .padding(12.0)
        .gap(2.0)
        .radius(k.radius.md)
        .fill(k.c.bg_deep);
    log = log.child(
        text(if hosting {
            "Server console"
        } else {
            "The server is not running on this device"
        })
        .font(k.ty.small_medium)
        .color(k.c.text_muted),
    );
    for line in lines.iter().rev().take(400).rev() {
        log = log.child(
            text(line.clone())
                .font(k.ty.mono)
                .color(if line.starts_with("[MC!]") {
                    k.c.warning.fg
                } else {
                    k.c.text_muted
                })
                .w_full()
                .wrap(),
        );
    }
    let input = TextInput::new(&s.console_input)
        .label("Server command")
        .placeholder(if hosting {
            "say hello, whitelist add Name, stop…"
        } else {
            "Start hosting to use the console"
        })
        .width(None)
        .disabled(!hosting)
        .on_edit(|s: &mut State| &mut s.console_input)
        .on_submit(|s: &mut State, _: &mut Tx| s.send_console())
        .build(k)
        .grow(1.0);
    let send = Button::new("Send")
        .variant(ButtonVariant::Contrast)
        .disabled(!hosting)
        .on_press(|s: &mut State| s.send_console())
        .build(k);
    let _ = world;
    col()
        .w_full()
        .gap(10.0)
        .child(log)
        .child(row().w_full().gap(8.0).center_y().child(input).child(send))
}

fn members_tab(s: &State, k: &Kit, world: &WorldState, _layer: &mut Vec<El>) -> El {
    let owner = world.config.owner().github.clone();
    let user = s.user.as_ref().map(|u| u.login.clone()).unwrap_or_default();
    let is_owner = user.eq_ignore_ascii_case(&owner);
    let mut page = col().w_full().gap(14.0);
    let mut list = col().w_full().gap(8.0);
    for member in &world.config.members {
        let mut row_el = row()
            .w_full()
            .padding(14.0)
            .gap(12.0)
            .center_y()
            .radius(k.radius.md)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_base)
            .child(
                el().size(32.0, 32.0)
                    .radius(16.0)
                    .center()
                    .fill(k.c.layer_03)
                    .child(
                        text(
                            member
                                .github
                                .chars()
                                .next()
                                .unwrap_or('?')
                                .to_uppercase()
                                .to_string(),
                        )
                        .font(k.ty.small_medium)
                        .color(k.c.text_base),
                    ),
            )
            .child(
                col()
                    .gap(2.0)
                    .grow(1.0)
                    .child(
                        text(format!("@{}", member.github))
                            .font(k.ty.ui_compact)
                            .color(k.c.text_base),
                    )
                    .child(
                        text(if member.minecraft.is_empty() {
                            "Minecraft name not set".to_string()
                        } else {
                            member.minecraft.clone()
                        })
                        .font(k.ty.caption())
                        .color(if member.minecraft.is_empty() {
                            k.c.warning.fg
                        } else {
                            k.c.text_muted
                        }),
                    ),
            )
            .child(
                Badge::new(if member.iroh_id.is_empty() {
                    "Bridge not linked"
                } else {
                    "Bridge linked"
                })
                .variant(if member.iroh_id.is_empty() {
                    BadgeVariant::Warning
                } else {
                    BadgeVariant::Success
                })
                .build(k),
            );
        if is_owner
            && !member.github.eq_ignore_ascii_case(&owner)
            && !member.github.eq_ignore_ascii_case(&user)
        {
            let github = member.github.clone();
            row_el = row_el.child(
                Button::new("Remove")
                    .variant(ButtonVariant::GhostMuted)
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut State| s.remove_member(github.clone()))
                    .build(k),
            );
        }
        list = list.child(row_el);
    }
    page = page.child(
        col().w_full().gap(10.0).padding(18.0).radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_base)
            .child(text("Members").font(k.ty.ui_medium).color(k.c.text_base))
            .child(text("Every member gets push access to this private repo and a whitelist entry. Minecraft names are resolved to UUIDs before each start.").font(k.ty.caption()).color(k.c.text_muted).wrap())
            .child(list),
    );
    if world.config.member(&user).is_some() {
        let input = TextInput::new(&s.my_minecraft)
            .label("Your Minecraft username")
            .width(Some(220.0))
            .on_edit(|s: &mut State| &mut s.my_minecraft)
            .build(k);
        page = page.child(
            col().w_full().gap(10.0).padding(18.0).radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_base)
                .child(text("Your Minecraft name").font(k.ty.small_medium).color(k.c.text_base))
                .child(row().gap(8.0).center_y().child(labeled(k, "Your Minecraft username", 240.0, input)).child(Button::new("Save name").variant(ButtonVariant::Contrast).expanded(false).on_press(|s: &mut State| s.save_my_name()).build(k)))
                .child(text("This also publishes your device's iroh id, so friends can let you through the bridge.").font(k.ty.caption()).color(k.c.text_faint).wrap()),
        );
    }
    if is_owner {
        let gh = TextInput::new(&s.invite_github)
            .label("GitHub username")
            .placeholder("bob")
            .width(Some(200.0))
            .on_edit(|s: &mut State| &mut s.invite_github)
            .build(k);
        let mc = TextInput::new(&s.invite_minecraft)
            .label("Minecraft username")
            .placeholder("BobMC")
            .width(Some(200.0))
            .on_edit(|s: &mut State| &mut s.invite_minecraft)
            .build(k);
        page = page.child(
            col().w_full().gap(10.0).padding(18.0).radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_base)
                .child(text("Invite a friend").font(k.ty.ui_medium).color(k.c.text_base))
                .child(text("They need a GitHub account. Syncraft creates a collaborator invitation and adds their Minecraft name.").font(k.ty.caption()).color(k.c.text_muted).wrap())
                .child(row().gap(8.0).center_y().child(labeled(k, "GitHub username", 220.0, gh)).child(labeled(k, "Minecraft username", 220.0, mc)).child(Button::new("Send invite").variant(ButtonVariant::Contrast).expanded(false).on_press(|s: &mut State| s.invite_member()).build(k))),
        );
    }
    page
}

fn world_settings_tab(s: &State, k: &Kit, world: &WorldState) -> El {
    let port = TextInput::new(&s.server_port)
        .label("Server port")
        .width(Some(140.0))
        .on_edit(|s: &mut State| &mut s.server_port)
        .build(k);
    let ram = TextInput::new(&s.world_ram)
        .label("RAM in MB")
        .width(Some(140.0))
        .on_edit(|s: &mut State| &mut s.world_ram)
        .build(k);
    let motd = TextInput::new(&s.motd)
        .label("MOTD")
        .width(None)
        .on_edit(|s: &mut State| &mut s.motd)
        .build(k);
    let motd = Field::new().label("MOTD").control(motd).build(k);
    let mut page = col().w_full().gap(14.0);
    page = page.child(
        col()
            .w_full()
            .gap(12.0)
            .padding(18.0)
            .radius(k.radius.lg)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_base)
            .child(
                text("This device's server settings")
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base),
            )
            .child(
                row()
                    .gap(12.0)
                    .child(labeled(k, "Server port", 160.0, port))
                    .child(labeled(k, "RAM (MB)", 160.0, ram)),
            )
            .child(motd)
            .child(
                Button::new("Save settings")
                    .variant(ButtonVariant::Contrast)
                    .expanded(false)
                    .on_press(|s: &mut State| s.save_world_settings())
                    .build(k),
            ),
    );
    page = page.child(
        Callout::warning()
            .title("Delete local copy")
            .description("Removes the cloned world folder from this device. The private GitHub world and its history are untouched; Syncraft will clone it again when you host.")
            .action(
                Button::new(if s.confirm_delete { "Confirm delete" } else { "Delete local copy" })
                    .variant(ButtonVariant::Danger)
                    .on_press(|s: &mut State| s.delete_local_copy())
                    .build(k),
            )
            .build(k),
    );
    page = page.child(
        col()
            .w_full()
            .gap(5.0)
            .padding(18.0)
            .radius(k.radius.lg)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_base)
            .child(
                text("World files")
                    .font(k.ty.small_medium)
                    .color(k.c.text_base),
            )
            .child(
                text(format!("Repository: {}", world.record.repo_full_name))
                    .font(k.ty.mono)
                    .color(k.c.text_muted),
            )
            .child(
                text(format!("Version: {}", world.config.minecraft_version))
                    .font(k.ty.mono)
                    .color(k.c.text_muted),
            ),
    );
    page
}

// ---------------------------------------------------------------------------
// Invitations

fn invitations_screen(s: &State, k: &Kit, _layer: &mut Vec<El>) -> El {
    let mut page = col().w_full().gap(16.0);
    page = page.child(page_header(
        k,
        "Invitations",
        "Private world invitations from your friends. Your Minecraft username is published in syncraft.toml when you accept.",
        Button::new("Refresh")
            .variant(ButtonVariant::Outline)
            .on_press(|s: &mut State| s.refresh_invitations())
            .build(k),
    ));
    let name = TextInput::new(&s.invite_name)
        .label("Your Minecraft username")
        .placeholder("YourMCName")
        .width(Some(260.0))
        .on_edit(|s: &mut State| &mut s.invite_name)
        .build(k);
    page = page.child(
        row()
            .w_full()
            .padding(16.0)
            .gap(12.0)
            .center_y()
            .radius(k.radius.lg)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_base)
            .child(
                text("Minecraft name")
                    .font(k.ty.small_medium)
                    .color(k.c.text_base),
            )
            .child(name),
    );
    if let Some(url) = &s.browser_url {
        page = page.child(
            Callout::warning()
                .title("GitHub needs you to accept in a browser")
                .description(format!(
                    "Open {url}, click Accept, then come back and press I accepted."
                ))
                .action(
                    row()
                        .gap(8.0)
                        .child(
                            Button::new("Open invitation")
                                .variant(ButtonVariant::Outline)
                                .on_press({
                                    let url = url.clone();
                                    move |s: &mut State| s.open_browser(url.clone())
                                })
                                .build(k),
                        )
                        .child(
                            Button::new("I accepted")
                                .variant(ButtonVariant::Contrast)
                                .on_press(|s: &mut State| s.import_invited())
                                .build(k),
                        ),
                )
                .build(k),
        );
    }
    if s.invitations.is_empty() {
        page = page.child(empty_state(
            k,
            "No pending invitations",
            "When a friend invites your GitHub username, it appears here.",
            "Refresh",
            |s| s.refresh_invitations(),
        ));
    } else {
        let mut list = col().w_full().gap(8.0);
        for invite in &s.invitations {
            let inv = invite.clone();
            let invite_id = invite.id;
            let mut item = row()
                .w_full()
                .padding(16.0)
                .gap(12.0)
                .center_y()
                .radius(k.radius.md)
                .fill(k.c.layer_01)
                .border(1.0, k.c.border_base)
                .child(
                    col()
                        .gap(3.0)
                        .grow(1.0)
                        .child(
                            text(invite.repo_full_name.clone())
                                .font(k.ty.ui_compact)
                                .color(k.c.text_base),
                        )
                        .child(
                            text(format!(
                                "Invited by {}",
                                if invite.inviter.is_empty() {
                                    &invite.owner
                                } else {
                                    &invite.inviter
                                }
                            ))
                            .font(k.ty.caption())
                            .color(k.c.text_muted),
                        ),
                )
                .child(
                    Button::new("Decline")
                        .variant(ButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut State| s.decline_invite(invite_id))
                        .build(k),
                )
                .child(
                    Button::new("Accept")
                        .variant(ButtonVariant::Contrast)
                        .control_size(ControlSize::Small)
                        .on_press(move |s: &mut State| s.accept_invite(inv.clone()))
                        .build(k),
                );
            item = item.key(format!("invite-{}", invite.id));
            list = list.child(item);
        }
        page = page.child(list);
    }
    page
}

// ---------------------------------------------------------------------------
// Global settings

fn global_settings_screen(s: &State, k: &Kit, _layer: &mut Vec<El>) -> El {
    let mut page = col().w_full().gap(16.0);
    page = page.child(page_header(
        k,
        "Global settings",
        "Per-device settings. Nothing here is pushed to GitHub.",
        Button::new("Refresh")
            .variant(ButtonVariant::Outline)
            .on_press(|s: &mut State| s.refresh_health_and_jres())
            .build(k),
    ));
    let account = match &s.user {
        Some(user) => format!("Signed in as @{}", user.login),
        None => "Not signed in".to_string(),
    };
    let mut account_card = col()
        .w_full()
        .gap(8.0)
        .padding(18.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(text("Account").font(k.ty.ui_medium).color(k.c.text_base))
        .child(text(account).font(k.ty.body).color(k.c.text_muted));
    if s.user.is_some() {
        account_card = account_card.child(
            row().child(
                Button::new("Sign out")
                    .variant(ButtonVariant::Danger)
                    .expanded(false)
                    .on_press(|s: &mut State| s.logout())
                    .build(k),
            ),
        );
    } else {
        account_card = account_card.child(
            Button::new("Sign in")
                .variant(ButtonVariant::Contrast)
                .expanded(false)
                .on_press(|s: &mut State| s.screen = Screen::Login)
                .build(k),
        );
    }
    account_card = account_card.child(
        text(
            if s.health
                .as_ref()
                .map(|h| h.github_configured)
                .unwrap_or(false)
            {
                "GitHub App configured"
            } else {
                "GitHub App not configured: set SYNCRAFT_GITHUB_CLIENT_ID"
            },
        )
        .font(k.ty.caption())
        .color(k.c.text_faint),
    );
    page = page.child(account_card);

    let theme_index = match s.theme {
        ThemeMode::System => 0,
        ThemeMode::Light => 1,
        ThemeMode::Dark => 2,
    };
    page = page.child(
        col()
            .w_full()
            .gap(10.0)
            .padding(18.0)
            .radius(k.radius.lg)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_base)
            .child(text("Appearance").font(k.ty.ui_medium).color(k.c.text_base))
            .child(
                text("System follows your OS. Light and Dark apply immediately across Syncraft.")
                    .font(k.ty.caption())
                    .color(k.c.text_muted)
                    .wrap(),
            )
            .child(
                SegmentedControl::new(&["System", "Light", "Dark"], Some(theme_index))
                    .label("Appearance")
                    .fit()
                    .on_pick(|s: &mut State, index: usize, tx: &mut Tx| {
                        s.set_theme(
                            match index {
                                1 => ThemeMode::Light,
                                2 => ThemeMode::Dark,
                                _ => ThemeMode::System,
                            },
                            tx,
                        );
                    })
                    .build(k),
            ),
    );

    let device = TextInput::new(&s.device_name)
        .label("Device name")
        .width(Some(240.0))
        .on_edit(|s: &mut State| &mut s.device_name)
        .build(k);
    let hours = TextInput::new(&s.force_hours)
        .label("Force takeover after hours")
        .width(Some(100.0))
        .on_edit(|s: &mut State| &mut s.force_hours)
        .build(k);
    page = page.child(
        col().w_full().gap(12.0).padding(18.0).radius(k.radius.lg).fill(k.c.layer_01).border(1.0, k.c.border_base)
            .child(text("This device").font(k.ty.ui_medium).color(k.c.text_base))
            .child(row().gap(12.0).center_y().child(labeled(k, "Device name", 260.0, device)).child(labeled(k, "Force takeover after hours", 180.0, hours)))
            .child(text("Force takeover is offered only after this many hours. The stale host's unpushed progress may be lost, so the dialog says so.").font(k.ty.caption()).color(k.c.text_faint).wrap())
            .child(Button::new("Save device settings").variant(ButtonVariant::Contrast).expanded(false).on_press(|s: &mut State| s.save_global_settings()).build(k)),
    );
    let mut data_card = col()
        .w_full()
        .gap(7.0)
        .padding(18.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(
            text("Data folder")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        )
        .child(
            text(if s.demo {
                "/home/alice/.local/share/syncraft".to_string()
            } else {
                s.core.data_dir().display().to_string()
            })
            .font(k.ty.mono)
            .color(k.c.text_muted)
            .truncate(),
        )
        .child(
            Button::new("Open folder")
                .variant(ButtonVariant::Outline)
                .expanded(false)
                .on_press(|s: &mut State| {
                    let core = s.core.clone();
                    crate::state::spawn_result(
                        s,
                        async move { core.open_data_folder().await },
                        |s, result, _| {
                            if let Err(err) = result {
                                s.set_error(err);
                            }
                        },
                    );
                })
                .build(k),
        );
    if let Some(health) = &s.health {
        data_card = data_card.child(
            text(format!(
                "Git: {}",
                health
                    .git_version
                    .as_deref()
                    .or(health.git_error.as_deref())
                    .unwrap_or("not checked")
            ))
            .font(k.ty.caption())
            .color(k.c.text_faint),
        );
        let id = if s.demo {
            Some("demo-device-iroh-public-key".to_string())
        } else {
            health.iroh_id.clone()
        };
        if let Some(id) = id {
            data_card = data_card.child(
                text(format!("iroh id: {id}"))
                    .font(k.ty.mono)
                    .color(k.c.text_faint)
                    .truncate(),
            );
        }
    }
    page = page.child(data_card);

    let mut jres = col()
        .w_full()
        .gap(6.0)
        .padding(18.0)
        .radius(k.radius.lg)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_base)
        .child(
            text("Installed Java runtimes")
                .font(k.ty.ui_medium)
                .color(k.c.text_base),
        );
    if s.jres.is_empty() {
        jres = jres.child(
            text(if s.health_loaded {
                "No JREs downloaded yet. One is installed when you create your first world."
            } else {
                "Press Refresh to check."
            })
            .font(k.ty.caption())
            .color(k.c.text_muted),
        );
    } else {
        for java in &s.jres {
            jres = jres.child(
                row()
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .child(
                        Badge::new(format!("Java {}", java.major))
                            .variant(BadgeVariant::Accent)
                            .build(k),
                    )
                    .child(
                        text(java.version.clone())
                            .font(k.ty.mono)
                            .color(k.c.text_muted)
                            .grow(1.0)
                            .truncate(),
                    ),
            );
        }
    }
    page = page.child(jres);
    page = page.child(
        text(format!(
            "Syncraft {} · no telemetry · tokens stay in your OS keychain",
            env!("CARGO_PKG_VERSION")
        ))
        .font(k.ty.caption())
        .color(k.c.text_faint),
    );
    page
}

// ---------------------------------------------------------------------------
// Shared bits and deterministic demo state for headless snapshots

fn labeled(k: &Kit, label: &str, width: f32, control: El) -> El {
    col()
        .w(width)
        .gap(5.0)
        .child(
            text(label.to_string())
                .font(k.ty.small_medium)
                .color(k.c.text_base),
        )
        .child(control)
}

fn page_header(k: &Kit, title: &str, subtitle: &str, actions: El) -> El {
    row()
        .w_full()
        .justify_between()
        .gap(16.0)
        .center_y()
        .child(
            col()
                .gap(3.0)
                .grow(1.0)
                .child(
                    text(title.to_string())
                        .font(type_::TITLE)
                        .color(k.c.text_base),
                )
                .child(
                    text(subtitle.to_string())
                        .font(k.ty.caption())
                        .color(k.c.text_muted)
                        .max_lines(2),
                ),
        )
        .child(actions)
}

pub fn demo_world_card(hosted: bool) -> (WorldCard, WorldState) {
    let mut config = WorldConfig::new_owned("Friends SMP", "1.21.4", "alice");
    config.members[0].minecraft = "AliceMC".into();
    config.members[0].iroh_id = "a1b2c3".into();
    config.members.push(syncraft_core::models::Member {
        github: "bob".into(),
        minecraft: "BobMC".into(),
        iroh_id: "d4e5f6".into(),
    });
    let lock = if hosted {
        Some(LockFile {
            started_at: chrono::Utc::now() - chrono::Duration::minutes(24),
            ..LockFile::new("alice", "Alice-PC", "a1b2c3")
        })
    } else {
        None
    };
    let record = WorldRecord {
        repo_name: "syncraft-friends-smp".into(),
        repo_full_name: "alice/syncraft-friends-smp".into(),
        owner: "alice".into(),
        name: "Friends SMP".into(),
        minecraft_version: "1.21.4".into(),
        added_at: chrono::Utc::now(),
    };
    let card = WorldCard {
        record: record.clone(),
        config: Some(config.clone()),
        lock: lock.clone(),
        local_copy: true,
        server: ServerStatus {
            phase: if hosted {
                ServerPhase::Running
            } else {
                ServerPhase::Stopped
            },
            detail: None,
            exit_code: None,
        },
    };
    let state = WorldState {
        record,
        config,
        lock,
        server: card.server.clone(),
        sync: SyncStatus {
            has_clone: true,
            clean: true,
            ahead: 0,
            behind: 0,
            branch: Some("main".into()),
            last_commit: Some("1a2b3c4 syncraft: save world and release host lock".into()),
            detail: None,
        },
        bridge_location: Some("localhost:25565".into()),
        local_copy: true,
    };
    (card, state)
}

fn demo_state(s: &mut State) {
    s.demo = true;
    s.dark = Some(true);
    s.takeover_hours = 12;
    s.theme = ThemeMode::Dark;
    s.force_hours = TextEdit::new("12");
    s.device_name = TextEdit::new("Alice-PC");
    if let Some(health) = &mut s.health {
        health.device_name = "Alice-PC".into();
        health.github_configured = true;
        health.git_version = Some("git version 2.45.2".into());
        health.git_error = None;
    }
    s.user = Some(syncraft_core::github::auth::GithubUser {
        login: "alice".into(),
        id: 1,
        name: Some("Alice".into()),
        avatar_url: None,
        html_url: None,
    });
    s.error = None;
    s.notice = None;
    s.progress.clear();
    let (card, _state) = demo_world_card(false);
    let (hosted_card, hosted_state) = demo_world_card(true);
    let mut second = card.clone();
    second.record.repo_name = "syncraft-builders-united".into();
    second.record.repo_full_name = "alice/syncraft-builders-united".into();
    second.record.name = "Builders United".into();
    second.record.minecraft_version = "1.20.6".into();
    if let Some(config) = &mut second.config {
        config.name = "Builders United".into();
        config.minecraft_version = "1.20.6".into();
    }
    s.worlds = vec![hosted_card, second];
    s.selected = Some(hosted_state.record.repo_name.clone());
    s.lock = hosted_state.lock.clone();
    s.bridge_address = Some("localhost:25565".into());
    s.world = Some(hosted_state);
    s.my_minecraft = TextEdit::new("AliceMC");
    s.server_port = TextEdit::new("25565");
    s.world_ram = TextEdit::new("4096");
    s.motd = TextEdit::new("Friends only");
    s.versions = vec![
        syncraft_core::VersionEntry {
            id: "1.21.4".into(),
            kind: "release".into(),
            release_time: "2024-12-03T10:00:00Z".into(),
            url: String::new(),
        },
        syncraft_core::VersionEntry {
            id: "1.21.1".into(),
            kind: "release".into(),
            release_time: "2024-08-08T10:00:00Z".into(),
            url: String::new(),
        },
        syncraft_core::VersionEntry {
            id: "1.20.6".into(),
            kind: "release".into(),
            release_time: "2024-04-29T10:00:00Z".into(),
            url: String::new(),
        },
    ];
    s.selected_version = Some("1.21.4".into());
    s.invitations = vec![syncraft_core::PendingInvite {
        id: 7,
        repo_full_name: "bob/syncraft-bobs-world".into(),
        owner: "bob".into(),
        inviter: "bob".into(),
        html_url: String::new(),
        created_at: None,
    }];
    s.invite_name = TextEdit::new("AliceMC");
    s.console_by_world.insert(
        "syncraft-friends-smp".into(),
        vec![
            "[12:00:01] [Server thread/INFO]: Starting minecraft server version 1.21.4".into(),
            "[12:00:03] [Server thread/INFO]: Preparing level \"world\"".into(),
            "[12:00:04] [Server thread/INFO]: Done (2.841s)! For help, type \"help\"".into(),
            "[12:00:18] [Server thread/INFO]: AliceMC joined the game".into(),
            "[12:01:02] [Server thread/INFO]: BobMC joined the game".into(),
        ],
    );
    s.jres = vec![syncraft_core::InstalledJre {
        major: 21,
        version: "openjdk version \"21.0.5\" 2024-10-15 LTS".into(),
        path: std::path::PathBuf::from("/data/cache/jre/21"),
    }];
    s.health_loaded = true;
}

pub fn scene_login(s: &mut State) {
    demo_state(s);
    if let Some(health) = &mut s.health {
        health.github_configured = true;
    }
    s.user = None;
    s.screen = Screen::Login;
    s.login.starting = false;
    s.login.waiting = false;
    s.login.device_code = None;
}

pub fn scene_login_code(s: &mut State) {
    scene_login(s);
    s.login.waiting = true;
    s.login.device_code = Some(syncraft_core::github::auth::DeviceCode {
        device_code: syncraft_core::secret::SecretString::new("hidden"),
        user_code: "WDJB-MJHT".into(),
        verification_uri: "https://github.com/login/device".into(),
        expires_in: 900,
        interval: 5,
    });
}

pub fn scene_home(s: &mut State) {
    demo_state(s);
    s.screen = Screen::Home;
}

pub fn scene_home_light(s: &mut State) {
    demo_state(s);
    s.screen = Screen::Home;
    s.dark = Some(false);
    s.theme = ThemeMode::Light;
}

pub fn scene_new_world(s: &mut State) {
    demo_state(s);
    s.screen = Screen::NewWorld;
    s.new_name = TextEdit::new("Weekend Realm");
    s.versions_loading = false;
    s.progress = vec![
        crate::state::ProgressItem {
            task: "Downloading Minecraft server jar".into(),
            pct: Some(0.64),
        },
        crate::state::ProgressItem {
            task: "Downloading Java 21+ (Temurin JRE)".into(),
            pct: Some(0.18),
        },
    ];
}

pub fn scene_world_play(s: &mut State) {
    demo_state(s);
    s.screen = Screen::World;
    s.tab = WorldTab::Play;
    let (_, mut state) = demo_world_card(false);
    state.bridge_location = Some("localhost:25565".into());
    s.lock = None;
    s.world = Some(state);
    s.needs_eula = true;
    s.bridge_address = None;
}

pub fn scene_world_console(s: &mut State) {
    demo_state(s);
    s.screen = Screen::World;
    s.tab = WorldTab::Console;
}

pub fn scene_world_members(s: &mut State) {
    demo_state(s);
    s.screen = Screen::World;
    s.tab = WorldTab::Members;
    s.invite_github = TextEdit::new("charlie");
    s.invite_minecraft = TextEdit::new("CharlieMC");
}

pub fn scene_world_settings(s: &mut State) {
    demo_state(s);
    s.screen = Screen::World;
    s.tab = WorldTab::Settings;
}

pub fn scene_invitations(s: &mut State) {
    demo_state(s);
    s.screen = Screen::Invitations;
}

pub fn scene_settings(s: &mut State) {
    demo_state(s);
    s.screen = Screen::Settings;
    if let Some(health) = &mut s.health {
        health.git_version = Some("git version 2.45.2".into());
        health.github_configured = true;
    }
}

pub fn scene_offline(s: &mut State) {
    demo_state(s);
    s.user = None;
    s.screen = Screen::Login;
    s.login.device_code = None;
    s.login.starting = false;
    s.login.waiting = false;
    if let Some(health) = &mut s.health {
        health.github_configured = false;
    }
}

pub fn scene_error(s: &mut State) {
    demo_state(s);
    s.screen = Screen::World;
    s.tab = WorldTab::Play;
    s.error = Some(crate::state::UiError {
        message: "GitHub rejected the push because the remote world changed. Syncraft never force-pushes.".into(),
        action: Some("Keep your local copy, let the other host finish, then try again.".into()),
    });
}

#[cfg(test)]
mod scroll_tests {
    use rune::{Cx, El, Env, Runtime, ScrollSpec, col, el};

    struct S;

    fn scroll_view(_: &S, _: &mut Cx<S>) -> El {
        col().w_full().h_full().child(
            col()
                .key("scroller")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .gap(10.0)
                        .child(el().key("first").w_full().h(50.0))
                        .child(el().key("second").w_full().h(50.0)),
                ),
        )
    }

    #[test]
    fn scroll_content_starts_at_the_top() {
        let mut rt = Runtime::new(S, scroll_view, (400.0, 300.0), Env::new(true, 2.0));
        rt.frame(0.0);
        let (first, _) = rt.presented("first").unwrap();
        let (second, _) = rt.presented("second").unwrap();
        assert!(first[1] < 10.0, "first row at y={}", first[1]);
        assert!((second[1] - first[1] - 60.0).abs() < 1.0);
    }
}
