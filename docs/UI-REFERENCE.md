# UI reference

Syncraft's GPUI shell is inspired by **Horizon Offline Launcher's Glass look**, the design the
launcher has drawn since 1.4.x. The original launcher design is external and intentionally
untracked:

```text
the original launcher repository
```

It is pinned at `280c0ed` from
<https://github.com/the original launcher repository> (MIT). The design's own description lives
in that repository at `docs/design-system.md` ("Glass"); the launcher design that inspired this UI
is `launcher/src/glass_ui.rs` (components), `glass.rs` (plates), `motion.rs` (motion),
`frame.rs` (sidebar, top bar, account menu), `glass_home.rs` (the Home head) and
`glass_home_tabs.rs` (the tabbed panel).

`reference/` is in `.gitignore`; it is not part of the Syncraft build.

## The look

- The page is the scene's base colour (`#0a0919` dark, a washed light page for the light
  appearance). **The design's pixel-sunset scene is deliberately not drawn**, as requested.
- The frosted look is the default (Settings → Appearance → **Frosted glass** turns it off). The
  window itself becomes transparent and, when Blur is above 0, takes a native blurred backdrop;
  the page is a translucent accent tint and the plates take a 1 px light edge and a top sheen.
  Three sliders control it:
  **Frost** (0–100 %: how milky the panels are),
  **Transparency** (0–100 %: the app window's alpha; 0 is opaque and 100 shows the windows behind
  it completely) and
  **Blur** (0–100: the gaussian radius applied to the windows behind the transparent app; 0 keeps
  them sharp and 100 doubles macOS's stock backdrop radius). The Blur slider changes the native
  backdrop continuously instead of fading a fixed radius in and out.
  Turning the switch off returns to the plain flat, opaque page and the design's tint-only
  plates. The look is stored per device as `frosted_glass`, `frost`, `transparency` and `blur` in
  `config.toml`; older configs pick up the frosted default once.
- Settings has a **Server port** card. It lists the process listening on 25565; the amber warning
  (freeing the port terminates it) appears in the info tooltip left of **Check again**, and the
  action requires a second **Confirm free port** click. It never offers to kill Syncraft itself,
  and is disabled while Syncraft is hosting or when the listener is Syncraft's own process.
  Starting a world while its port is occupied fails with the port named and points back to this
  card.
- Plates have round corners: panels 20 px, dialogs 28, menus 16, the big action and the tab strip
  14, rows and fields 12, controls 10. The plain look has no borders; the frosted look adds its
  1 px edge.
- Geist sets the interface (11, 12, 12.5, 13, 14, 15 px), Bricolage Grotesque Display sets page
  and world names (46 px), and Geist Mono sets paths, counts and commits.
- White text at the design's opacities (100, 80, 75, 70, 65, 60, 55, 50, 45, 40 %) and white fills
  for hover (5–6 %), fields (7 %), buttons (8 %), selected (10 %) and active (12 %).
- One accent (`#6b4bff` by default) fills the main action; its half-white mix draws progress,
  ticks, links and the focus ring. Syncraft's five accents map onto the design's swatches and
  `Glass::new` runs the design's OKLab colour-mix sums, so a light accent takes dark labels.
- Live `#4ade80`, busy `#f2c46b`, destructive `#ff8a8a` (the light appearance uses the darker
  shades the design's `glass_ui` uses on white).

## Frame

- A 248 px sidebar plate 14 px from the window's edges: the worlds with their state dots, a
  `Sync` section for requests, and the version (plus a GitHub link) at its foot.
- A top bar padded 32 px across and 14 px down: the pages in a 4 px glass tab strip of 36 px tabs,
  the busy line, the 44 px account chip (26 px initial tile, two lines, a chevron that turns when
  the menu is open) and the 40 px Settings icon button.
- The page scrolls under the bar with 32 px gutters; page heads hold 40 px above their title.

## Motion

Exactly the design's, from its `motion.rs` and the design's CSS:

| Motion | Length | Curve | Where |
|---|---|---|---|
| quick | 150 ms | `cubic-bezier(0.4, 0, 0.2, 1)` | hover fills (rows, menu rows, icon buttons, list rows) |
| move | 240 ms | `cubic-bezier(0.23, 1, 0.32, 1)` | progress bars |
| pop | 200 ms | `cubic-bezier(0.2, 0.7, 0.2, 1)` | a new page (fade + 6 px rise), the toast |
| switch | 200 ms | the quick curve | a switch's knob |

GPUI Fast's one-shot animations snap to their end state under the system's reduced-motion
setting, which is how the design's `motion::still` behaves.

## Components and where they live

| Reference | Syncraft |
|---|---|
| `glass.rs` plates, `horizon_theme::glass` tokens | `crates/syncraft-app/src/glass.rs` |
| `glass_ui.rs` (text, icons, buttons, tabs, rows, menus, fields, toggles, segments, page head, settings rows) | `crates/syncraft-app/src/glass.rs` |
| `motion.rs`, hover fades | `crates/syncraft-app/src/glass.rs` |
| `frame.rs` | `crates/syncraft-app/src/frame.rs` |
| `glass_home.rs`, `glass_home_tabs.rs`, `glass_settings.rs` | `crates/syncraft-app/src/ui.rs` |
| Geist and Bricolage display/heading cuts | `crates/syncraft-app/fonts/` |
| Hugeicons glass set (`crates/horizon-theme/icons/glass/`) | `crates/syncraft-app/icons/glass/` |

Syncraft's information architecture is its own (Worlds, New world, Requests, Settings, and the
world's Play/Console/Performance/Members/Settings tabs); the frame, components, sizes, spacing,
type, colours and motion are the design's. The old Night look, its sunset bands, its four
themes and its font choices are gone; `theme_preset` and `font` remain readable in the config file
for older installs but no longer change the look.

## Assets and licences

- Bricolage Grotesque and Geist: SIL Open Font License 1.1. The licence texts are beside the font
  files (`crates/syncraft-app/fonts/`).
- Hugeicons glass SVG set: MIT (`crates/syncraft-app/icons/glass/LICENSE-hugeicons.txt`).
- GitHub and Discord marks: Simple Icons (CC0 1.0,
  `crates/syncraft-app/icons/glass/LICENSE-simple-icons.md`); the marks remain
  trademarks of their owners.
- Horizon Offline Launcher: MIT; the UI code is marked with its source module in each file's
  doc comment.

## Screenshots

`scripts/render-screens.sh` renders every screen headlessly to `docs/screens/`:

```sh
bash scripts/render-screens.sh
```

Each scene is deterministic (the demo data is in `SyncraftApp::demo`), so a diff in a screenshot is
a real visual change. `home` and `home-light` show both appearances; `busy` shows the toast.
