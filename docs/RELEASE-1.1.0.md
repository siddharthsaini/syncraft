# Release 1.1.0 — the Syncraft menu bar service

Release date: 2026-12-10

Syncraft 1.1.0 makes the app behave like Discord and Spotify: closing the window no longer ends
Syncraft. The GPUI window and its renderer are destroyed, while the resident background keeps the
core, the Minecraft server, the iroh host/guest bridge and a native menu bar icon alive. The menu
bar is the whole interface in that state: it shows what is hosting, stops and restarts servers,
reopens the app on the servers list or Settings, and quits for real.

A real quit always ends both parts: ⌘Q on macOS, Ctrl+Q on Windows and Linux, the tray's **Quit
Syncraft** item, and a Force Quit all remove the menu bar icon and the process. There is no second
helper process to leave behind.

---

## 1. Closing the window keeps hosting

### Before

The window's close button (traffic light, Alt+F4, the app-drawn Linux title bar) ran the quit flow.
Closing therefore stopped the Minecraft server, pushed the world and ended Syncraft.

### Now

- `crates/syncraft-app/src/quit.rs`
  - `SyncraftApp::close_or_quit` is the single close path. When a tray icon is available it calls
    `MenubarController::window_closed`, removes the window and lets the process continue.
  - The platform close hook (`on_window_should_close`) and the Linux title bar's close control both
    use it. With no tray host (for example a Linux session without a StatusNotifierItem watcher),
    it falls back to the old quit flow, so the process can never become invisible with no way out.
  - `quit::install` is now app-level instead of window-level, because the window can be closed and
    reopened. It binds ⌘Q and Ctrl+Q, keeps the macOS **Quit Syncraft** menu item, and registers a
    last-resort `on_app_quit` shutdown for a platform-initiated quit.
  - The quit confirmation and the 90-second graceful shutdown are unchanged; they now only run on a
    real quit, not on a window close.
- `crates/syncraft-app/src/main.rs`
  - Sets `QuitMode::Explicit`, which stops GPUI from treating "last window closed" as "quit" on
    Windows and Linux (macOS already defaults to explicit quit).
  - The core, runtime and window message channel moved into `menubar::Shared`, which outlives any
    window. The event forwarder and the eight-second world poll keep running with no window; their
    messages are dropped until the next window subscribes.
- macOS: after the window closes the app switches to `ActivationPolicy::Accessory`, so the Dock
  icon and app menu disappear and only the status item remains. Opening the window restores
  `Regular`, activates the app and shows the requested page.

## 2. The menu

On macOS the icon is a monochrome Syncraft mark (`logo/menubar-icon.png`) rendered as a template
image, so the system tints it for light, dark and translucent menu bars. It is sized to the system
16 pt menu bar glyph instead of the full 22 pt bar thickness, so it sits next to Wi-Fi and battery
rather than towering over them. Windows taskbars and Linux panels do not template icons, so they get
the full app mark (white tile, black glyph), which stays legible on both light and dark surfaces.

Menu contents, in order:

```text
Syncraft — hosting Weekend Realm          (disabled status)
  Weekend Realm — Running                 (disabled, one row per hosted world)
  Stop server
  Restart server

Syncraft — idle                           (when nothing is hosting)
  Start hosting Weekend Realm             (one click for one world, a submenu for several)
  Start hosting                           (disabled while signed out or with no local world)

Copy join address                          (only while a guest bridge is running)

Open servers
Open settings
Open data folder

Signed in as @sid                         (disabled)

Quit Syncraft
```

- With more than one hosted world, **Stop server** and **Restart server** become submenus with one
  entry per world, so an action can never target the wrong server.
- **Start hosting** only lists worlds with a local clone, and is disabled while signed out; starting
  without a session would fail after the click otherwise.
- Tray actions have no window for errors. A failed start, stop or restart is shown in the menu
  header (for example `Syncraft — start failed: Port 25565 is already in use…`) until the next
  action replaces it.
- **Open servers** and **Open settings** open the existing window when it is open, navigate it to
  the requested page, and create a new window when the app is in menu-bar-only mode.
- **Copy join address** copies the guest bridge's `localhost:<port>` address while a Join world
  bridge is running. The host's own local address stays in the world screen.
- **Quit Syncraft** behaves exactly like ⌘Q/Ctrl+Q: with a window open it shows the normal quit
  confirmation; with only the menu bar left it saves, stops the servers and bridges, removes the
  icon and exits.

## 3. How the menu bar is implemented

The tray is [`tray-icon`](https://crates.io/crates/tray-icon) 0.26.1, built with
`default-features = false, features = ["ksni"]`:

| Platform | Backend |
|---|---|
| macOS | `NSStatusBar` / `NSStatusItem` (`AppKit`) |
| Windows | `Shell_NotifyIcon` on GPUI's existing message loop |
| Linux | `org.kde.StatusNotifierItem` over D-Bus through `ksni` — no GTK or libappindicator build dependency |

`crates/syncraft-app/src/menubar.rs` owns the tray, the live menu model and the action dispatcher:

- The menu tree is built as a toolkit-independent `Vec<MenuNode>` and rendered into `muda`'s native
  `Menu`. This is what the tests inspect, so they do not need a main thread or a tray host.
- A GPUI task polls the native menu event channel every 120 ms. About every 600 ms it reads
  `Core::list_worlds`, the new `Core::hosted_servers` snapshot and each guest bridge address, and
  rebuilds the menu only when the model changed. This keeps a Linux D-Bus menu snapshot from being
  regenerated every tick.
- Server actions run on the core runtime. The menu header shows the in-flight action
  (`starting …`, `stopping …`, `restarting …`) and then the live `ServerPhase`.
- The tray is created on the main thread inside GPUI's `application().run` callback: AppKit
  requires that for `NSStatusItem`, and the Windows hidden window uses GPUI's existing message
  loop. Linux's ksni backend runs its D-Bus service on a worker thread, so no GTK event loop is
  needed.
- `Core::hosted_servers()` is a small in-memory snapshot: hosted world ids plus the last emitted
  `ServerStatus`. It avoids a remote world read for every menu refresh.
- Linux asks D-Bus for `org.kde.StatusNotifierWatcher` before closing into the tray. A
  StatusNotifierItem can be created successfully while no bar displays it (GNOME without the
  AppIndicator extension); the watcher check makes that case fall back to quitting rather than
  hiding the window with no way back.

## 4. Quit matrix

| Action | Window | Menu bar | Minecraft server | Bridges |
|---|---|---|---|---|
| Close window / ⌘W / Alt+F4 / Linux close | closed | stays | keeps running | keep running |
| Reopen from menu bar | new or revealed | stays | untouched | untouched |
| ⌘Q / Ctrl+Q / menu bar Quit | closes after save | removed | saved and stopped | stopped |
| OS Force Quit | killed | removed | OS kills the process; no graceful save | gone with the process |

The app and the menu bar are one process. That is why Force Quit removes both; it also means Force
Quit cannot run the save-and-push step, exactly like any other forced application exit.

## 5. Tests and verification

Release verification: **131 tests passed, 3 ignored** (the ignored ones need the network or a real
Temurin archive), with formatting and clippy clean:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The menu tests live in `crates/syncraft-app/src/menubar.rs` and cover the failure modes that would
make the background service useless:

- the Quit entry missing, or no way to leave the background process;
- a hosted server losing Stop or Restart;
- two hosted worlds routing Stop/Restart to the wrong world;
- Start hosting being enabled while signed out;
- Start hosting listed for a world with no local clone;
- a running guest bridge with no Copy join address;
- an empty world list losing the disabled Start row or Quit.

A passing run writes one menu tree per case:

```text
target/test-artifacts/menubar-idle.json
target/test-artifacts/menubar-hosted.json
target/test-artifacts/menubar-two-servers.json
target/test-artifacts/menubar-signed-out.json
target/test-artifacts/menubar-guest-bridge.json
target/test-artifacts/menubar-empty.json
```

Manual macOS smoke test performed for this release:

1. Launch a debug build with a temporary `SYNCRAFT_DATA_DIR`.
2. Confirm the status item is created and GPUI's app window is open.
3. Send ⌘W; the window disappears, while the process and the status item remain alive.
4. Confirm the process still polls the core, then stop the smoke-test instance.

The 16 pt icon reduced the measured status item width from 38 to 34 points, the same width as the
system battery item next to it.

Suite breakdown: `syncraft-app` 9 passed (3 existing and 6 new menu tests); `syncraft-core` 76 unit
tests and 46 integration tests passed, with 3 ignored network/archive tests.

## 6. Files touched

### App

- `crates/syncraft-app/src/menubar.rs` — new tray service, menu model, action dispatcher, tests.
- `crates/syncraft-app/logo/menubar-icon.png` — new template tray icon.
- `crates/syncraft-app/src/main.rs` — explicit quit mode, shared background, single window opener.
- `crates/syncraft-app/src/quit.rs` — close-to-menu-bar, app-level quit listeners, shutdown observer.
- `crates/syncraft-app/src/state.rs` — `open_screen`, tray shutdown before `App::quit`.
- `crates/syncraft-app/src/ui.rs` — Linux title bar close uses the new close path.
- `crates/syncraft-app/Cargo.toml` — `tray-icon` (ksni backend), Linux `zbus` watcher check,
  `serde_json` dev-dependency.

### Core

- `crates/syncraft-core/src/facade.rs` — `Core::hosted_servers()`.

### Docs and metadata

- `Cargo.toml` — workspace version 1.1.0.
- `README.md` — menu bar feature, closing vs quitting, Linux tray host requirement, status version.
- `docs/UI-REFERENCE.md` — closing/menu bar behavior and the revised quit rules.
- `NOTICE` — tray-icon and muda attribution.
- `docs/RELEASE-1.1.0.md` — this writeup.

## 7. Limitations

- **Linux needs a StatusNotifierItem watcher.** KDE, Xfce, waybar and most panels provide one;
  GNOME needs the AppIndicator extension. Without a host, the icon is not shown and closing the
  window falls back to the old quit flow (nothing is stranded invisibly).
- **A Force Quit is not graceful.** It removes the app and menu bar immediately, but skips the
  world save and lock release. Use Quit when the world matters.
- **The GPUI framework stays linked in the process.** Only the window, its view and its renderer
  are torn down; the menu bar needs the platform event loop that GPUI already runs. The resident
  work after closing is the core, server/bridge supervision and the tray.
- **One window.** Opening Syncraft from the menu bar reveals the existing window or creates one new
  window; it never creates a second copy of the UI.
- **Menu status is polled.** A server phase or bridge change appears within about 600 ms, not
  instantly.
