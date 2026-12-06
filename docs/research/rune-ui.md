# Rune UI APIs for Syncraft

Researched against the Rune checkout at `/tmp/rune-inspect`, rev
`b07a38725d17af9ca1fb7851429f1864c97af91d` (the rev pinned by Syncraft's workspace).
Everything below comes from that source and its examples; no build was attempted.

Primary sources read:

- `crates/rune-kit/src/lib.rs`, `tokens/kit.rs`, `tokens/neutral.rs`, `tokens/palette.rs`
- `crates/rune-kit/src/controls/text_input/{mod,input,area,field}.rs`
- `crates/rune-kit/src/overlays/{select,dialog}.rs`
- `crates/rune-kit/src/{containers/{badge,callout,card}.rs,controls/{actions,switch,segmented}.rs,feedback.rs}`
- `crates/rune-kit/src/shell/tab_strip.rs`, `scroll_bar.rs`
- `crates/rune/src/{el.rs,el/scroll.rs,el/focus.rs,el/input.rs,el/tx/focus.rs,tooling.rs,tooling/flags.rs}`
- `examples/kit-gallery/src/{lib.rs,stories.rs,stories/inputs.rs,stories/display.rs}`
- `examples/settings/src/{main.rs,controls.rs}`, `examples/todo/src/main.rs`
- `crates/rune-kit/README.md`, `crates/rune/README.md`, `examples/README.md`

## Imports and app skeleton

`rune-kit` is imported as `rune_kit` (its `[lib]` name) and Rune as `rune`.
Syncraft already depends on both; `rune-kit` is pinned with `default-features = false`, which
only removes optional `markdown`/`mermaid`/`math`/`syntax` modules — none of the components below.

```rust
use std::sync::OnceLock;

use rune::{AppSpec, Cx, El, ScrollSpec, TextEdit, TextStyle, Tx, col, row, text};
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, Callout, CalloutVariant, Card, ControlSize,
    Dialog, Divider, Field, Kit, PaletteFocus, PaletteSeed, Progress, SegmentedControl, Select,
    SelectAppearance, SelectOption, Spinner, State, Switch, TextArea, TextInput, root,
};

// Build the kit once; components take `&Kit`.
fn kit(dark: bool) -> &'static Kit {
    static DARK: OnceLock<Kit> = OnceLock::new();
    static LIGHT: OnceLock<Kit> = OnceLock::new();
    if dark {
        DARK.get_or_init(|| Kit::neutral(true))
    } else {
        LIGHT.get_or_init(|| Kit::neutral(false))
    }
}

#[derive(Default)]
struct App {
    title: TextEdit,
    notes: TextEdit,
    open: Option<String>,
    dialog_open: bool,
    error: Option<String>,
}

impl App {
    fn save(&mut self) {}
}

fn init() -> App {
    App::default()
}

fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k = kit(cx.system_dark());
    let mut layer = Vec::new(); // overlay content, mounted above the body

    let body = col()
        .w_full()
        .h_full()
        .padding(16.0)
        .gap(12.0)
        // .child(...)
        ;

    root(body, layer) // Vec<El> is IntoIterator<Item = El>
}

fn main() {
    rune::run(AppSpec::<App> {
        scenes: &[
            ("default", |_| {}),
            ("dialog-open", |s| s.dialog_open = true),
            ("filled", |s| {
                s.title = TextEdit::new("Weekly sync");
                s.notes = TextEdit::new("Agenda…");
            }),
        ],
        ..AppSpec::new("Syncraft", (1100.0, 720.0), init, view)
    });
}
```

Snippets below are syntax- and signature-accurate fragments, not one monolithic file: they
assume the state fields/types they name (`fruit`, `selected`, `section`, `sync`, …) exist on
your `App`.

`Kit::neutral` / theming (`crates/rune-kit/src/tokens/neutral.rs:17`,
`tokens/palette.rs:81-123`):

```rust
let k = Kit::neutral(true); // dark; `false` derives the light neutral theme
```

```rust
use rune::color::hex;
use rune_kit::{Kit, PaletteFocus, PaletteSeed};

let seed = PaletteSeed {
    bg: hex("#0a0a0a").unwrap(),
    fg: hex("#ededed").unwrap(),
    accent: hex("#e5484d").unwrap(),
};
let k = Kit::from_palette(seed);                                  // blue focus ring
let k = Kit::from_palette_focus(seed, PaletteFocus::Accent);      // or Ink / Custom(color)
```

`Kit` is plain data (`crates/rune-kit/src/tokens/kit.rs:360`): `dark`, `c: Palette`,
`ty: Type`, `radius: Radius`, `motion: Motion`, `glyph: Glyphs`, `elevation`, `metrics`,
`invalid_text`, `forced`, `blend_over`. Components read only these tokens.

Useful tokens:

- Colours: `k.c.text_base`, `text_muted`, `text_faint`, `text_accent`, `bg_base`, `bg_deep`,
  `layer_01`…`layer_04`, `hover`, `pressed`, `border_base`, `border_strong`, `border_focus`,
  `bg_accent`, `text_contrast`, `surface_base`, and `danger`/`warning`/`success`/`info`
  (`StateColors { bg, fg, border, icon }`).
- Type: `k.ty.ui`, `ui_medium`, `ui_compact`, `small`, `small_medium`, `body`, `body_medium`,
  `text_small`, `text_xsmall`, `mono`, and `k.ty.caption()` (small on a 16 pt line).
- Shape: `k.radius.{xs,sm,md,lg,xl}`.
- Glyphs: `k.glyph.{search,close,clear,copy,check,check_small,chevron_down,chevron_up,circle_x,dash,…}`.
  Syncraft has no `rune-theme-opencode` dependency, so use these kit glyphs (or `rune::Icon`
  constants) rather than `rune_theme_opencode::icons`.

`rune_kit::root` (`crates/rune-kit/src/lib.rs:416`):

```rust
pub fn root(base: El, overlays: impl IntoIterator<Item = El>) -> El
```

It gives `base` the full window, appends each overlay in paint/hit order, and preserves
`hover_motion_within`. Every `layer` produced by `Select`, `Dialog`, menus, popovers, tooltips,
and toasts must be passed here.

## TextInput

Source: `crates/rune-kit/src/controls/text_input/input.rs`. Re-exported as `rune_kit::TextInput`.

```rust
pub struct TextInput { /* … */ }

impl TextInput {
    pub fn new(edit: &TextEdit) -> TextInput;

    // appearance / sizing
    pub fn placeholder(self, p: impl Into<String>) -> Self;
    pub fn large(self) -> Self;
    pub fn text_style(self, style: TextStyle) -> Self;
    pub fn height(self, points: f32) -> Self;
    pub fn width(self, w: Option<f32>) -> Self;      // default Some(280.0); None fills parent
    pub fn plain(self) -> Self;                      // borderless, for headers/composers
    pub fn secure(self) -> Self;

    // accessibility (NOT drawn)
    pub fn label(self, l: impl Into<String>) -> Self;
    pub fn description(self, d: impl Into<String>) -> Self;
    pub fn invalid(self, i: bool) -> Self;
    pub fn read_only(self, on: bool) -> Self;

    // accessories
    pub fn leading_icon(self, i: &'static Icon) -> Self;
    pub fn leading_icon_size(self, points: f32) -> Self;
    pub fn leading(self, e: El) -> Self;
    pub fn trailing(self, e: El) -> Self;
    pub fn copy_button(self) -> Self;
    pub fn clear_button(self) -> Self;
    pub fn clear_button_label(self, label: impl Into<String>) -> Self;

    // model and events
    pub fn on_edit<S: 'static>(self, f: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static) -> Self;
    pub fn on_change<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self;
    pub fn on_submit<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self;
    pub fn on_key<S: 'static>(self, f: impl Fn(&mut S, &rune::KeyEvent, &mut Tx) -> bool + 'static) -> Self;
    pub fn on_blur<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self;      // focus lost / window deactivated
    pub fn on_focus_change<S: 'static>(self, f: impl Fn(&mut S, bool, &mut Tx) + 'static) -> Self;

    pub fn disabled(self, d: bool) -> Self;
    pub fn state(self, s: State) -> Self;
    pub fn build(self, k: &Kit) -> El;
}
```

**`.label` is accessibility-only.** It is not painted; `Field` draws the visible label. The
builder docs state this explicitly (`input.rs:12-20`) and `Field`'s docs repeat it
(`controls/field.rs:14-24`).

### Minimal TextInput with a visible label

```rust
fn title_field(s: &App, k: &Kit) -> El {
    let input = TextInput::new(&s.title)
        .label("Title")                    // screen-reader name for the editor
        .placeholder("Untitled item")
        .description("Shown in the sidebar")
        .width(None)                       // fill the Field; the default is 280 pt
        .clear_button()
        .on_edit(|s: &mut App| &mut s.title)
        .on_change(|s: &mut App, _tx: &mut Tx| s.error = None)
        .on_submit(|s: &mut App, _tx: &mut Tx| s.save())
        .build(k);

    Field::new()
        .label("Title")
        .prefix("A short name.")
        .suffix(s.error.as_deref().unwrap_or(""))
        .control(input)
        .build(k)
}
```

`Field` (`rune_kit::Field`, `controls/field.rs`) is the labelled form wrapper:

```rust
Field::new()
    .label("Host")
    .info()
    .prefix("Hostname or IP.")
    .suffix("Stored in the keychain.")
    .control(/* TextInput / TextArea / Select */)
    .build(k); // -> El, role("group")
```

## TextArea

Source: `crates/rune-kit/src/controls/text_input/area.rs`. Re-exported as `rune_kit::TextArea`.

```rust
impl TextArea {
    pub fn new(edit: &TextEdit) -> TextArea;

    pub fn placeholder(self, p: impl Into<String>) -> Self;
    pub fn label(self, l: impl Into<String>) -> Self;              // accessibility-only
    pub fn description(self, d: impl Into<String>) -> Self;        // accessibility-only
    pub fn width(self, w: Option<f32>) -> Self;                    // default Some(280.0)
    pub fn rows(self, r: usize) -> Self;                           // default 3
    pub fn auto_grow(self, min_rows: usize, max_rows: usize) -> Self;
    pub fn max_height(self, h: f32) -> Self;
    pub fn scroll_bar(self, on: bool) -> Self;
    pub fn scroll_bar_styled(self, style: ScrollBarStyle) -> Self;
    pub fn stick_bottom(self, on: bool) -> Self;
    pub fn plain(self) -> Self;
    pub fn secure(self) -> Self;
    pub fn read_only(self, on: bool) -> Self;
    pub fn invalid(self, i: bool) -> Self;
    pub fn wrap_anywhere(self) -> Self;
    pub fn trailing(self, e: El) -> Self;
    pub fn on_edit<S: 'static>(self, f: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static) -> Self;
    pub fn on_change<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self;
    pub fn on_submit<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self;
    pub fn on_key<S: 'static>(self, f: impl Fn(&mut S, &rune::KeyEvent, &mut Tx) -> bool + 'static) -> Self;
    pub fn on_key_preview<S: 'static>(self, f: impl Fn(&mut S, &rune::KeyEvent, &mut Tx) -> bool + 'static) -> Self;
    pub fn disabled(self, d: bool) -> Self;
    pub fn state(self, s: State) -> Self;
    pub fn build(self, k: &Kit) -> El;
}
```

```rust
fn notes_field(s: &App, k: &Kit) -> El {
    let area = TextArea::new(&s.notes)
        .label("Notes")
        .placeholder("Write a note…")
        .width(None)
        .auto_grow(2, 8)               // grows 2→8 lines, then scrolls
        .scroll_bar(true)
        .on_edit(|s: &mut App| &mut s.notes)
        // Plain Return submits rather than breaking the line; make it insert a newline here.
        .on_submit(|s: &mut App, _tx: &mut Tx| s.notes.insert("\n"))
        .build(k);

    Field::new().label("Notes").control(area).build(k)
}
```

Borderless composer (from `TextArea::plain` docs, `area.rs`):

```rust
col()
    .role("textbox")
    .fill(k.c.layer_01)
    .radius(k.radius.lg)
    .child(
        TextArea::new(&s.notes)
            .plain()
            .auto_grow(1, 8)
            .width(None)
            .trailing(Button::new("Send").on_press(|s: &mut App| s.save()).build(k))
            .build(k),
    )
```

## TextInput/TextArea value handling and resets

The model is an app-owned `rune::TextEdit` (`crates/rune-edit/src/lib.rs:128`), not a `String`:

```rust
pub struct TextEdit {
    pub text: String,
    pub anchor: usize,
    pub focus: usize,
    pub focused: bool,
    // …
}
```

Typical handling:

- `TextInput::new(&s.title)` **clones the current model into the built element**. The element
  shows that value for the current commit.
- `.on_edit(|s: &mut App| &mut s.title)` is what routes runtime edits (typing, deletion, paste,
  IME, caret/selection) back into your state. **A form needs this**; without it the field has no
  writable app model.
- `.on_change(|s, tx| …)` runs after a user/runtime edit and sees the updated model. Use it for
  validation, filtering, enabling buttons, or `tx.live_only()`-style work. It does **not** run for
  an app-side `replace_text`/`.text` assignment, so a programmatic reset should clear its own
  error/derived state.
- `.on_submit(|s, tx| …)` is Return. A single-line `TextInput` submits on Return. In a
  multi-line `TextArea`, plain Return does **not** insert a newline: it calls `on_submit`, or
  presses the default button when there is none (`El::on_submit` docs,
  `crates/rune/src/el/text/selection.rs:472-477`). `Shift+Return`/`Option+Return` insert a
  newline. To make Enter insert a newline in a notes area, attach
  `.on_submit(|s, _| s.notes.insert("\n"))` (or intercept Enter in `.on_key`).
- Caret/selection can be read (`anchor`, `focus`, `selected()`, `range()`) and set
  (`set_caret(byte)`, `set_selection(a, b)`).

**Does resetting the text require a new `.key(..)`? No, not for the text itself.** The view is
rebuilt from the current `TextEdit` every commit; `rune::text_input` explicitly tolerates app-side
assignment (`crates/rune/src/el/input.rs:349-352`: “An app may have assigned `edit.text` directly:
clamp stale marks, blocks and caret to it”). The supported in-place reset is:

```rust
impl App {
    fn reset_form(&mut self) {
        self.title.replace_text(""); // clears history, caret to end, keeps focus
        self.notes.replace_text("");
        self.title.set_caret(0);     // optional: caret at the start
        self.error = None;
    }
}
```

`TextEdit::replace_text` replaces the whole draft, discards undo history, keeps focus/secure mode,
sets `anchor = focus = text.len()`, and resets `is_pristine()` (`crates/rune-edit/src/lib.rs:651-674`).
`TextEdit::clear()` is the same as `replace_text("")` and is documented for clearing a draft after
submission while keeping keyboard focus (`lib.rs:711-714`).
Direct `s.title.text = "new".into()` also renders and Rune clamps stale invariants on the next
build, but it does **not** reset pristine state/history and doesn't zeroize the old buffer; prefer
`replace_text` for app-driven resets.

Give the field a **new key** only when you deliberately want a fresh element identity/remount —
for example, switching to a different record and wanting to drop focus, caret, selection, and
undo history, or when the field sits inside a `memo`/reused subtree that would otherwise not
rebuild. A changing key remounts the control, so the previous element's focus, caret, and
selection are not carried over. If you keep the same key, resetting `TextEdit` is enough.

## Select overlay

Source: `crates/rune-kit/src/overlays/select.rs`. Re-exported as `rune_kit::Select`,
`rune_kit::SelectOption`, `rune_kit::SelectAppearance`.

The **open state is app-owned**. The trigger calls `on_toggle`; outside press/Escape call
`on_close`; choosing calls `on_choose` and closes only if your handler does so.

```rust
impl Select {
    pub fn new<S: AsRef<str>>(key: impl Into<String>, options: &[S]) -> Select;
    pub fn options(key: impl Into<String>, options: impl IntoIterator<Item = impl Into<SelectOption>>) -> Select;
    pub fn grouped(key: impl Into<String>, options: &[(&str, &str)]) -> Select;

    pub fn current(self, c: Option<&str>) -> Self;      // label (new/grouped) or SelectOption id
    pub fn current_label(self, label: Option<impl Into<String>>) -> Self;
    pub fn placeholder(self, p: impl Into<String>) -> Self;
    pub fn label(self, l: impl Into<String>) -> Self;   // accessible name
    pub fn open(self, o: bool) -> Self;
    pub fn on_toggle<S: 'static>(self, f: impl Fn(&mut S) + 'static) -> Self;
    pub fn on_toggle_tx<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self;
    pub fn on_close<S: 'static>(self, f: impl Fn(&mut S) + 'static) -> Self;
    pub fn on_close_tx<S: 'static>(self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self;
    pub fn on_choose<S: 'static>(self, f: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static) -> Self;

    pub fn appearance(self, a: SelectAppearance) -> Self; // Inline (default) | Field
    pub fn fill(self) -> Self;                           // Field trigger fills parent
    pub fn width(self, w: f32) -> Self;                  // Field trigger width, default 280
    pub fn menu_width(self, w: f32) -> Self;
    pub fn match_trigger_width(self) -> Self;
    pub fn icon(self, i: &'static Icon) -> Self;
    pub fn leading(self, e: El) -> Self;
    pub fn trailing(self, e: El) -> Self;
    pub fn invalid(self, i: bool) -> Self;
    pub fn disabled(self, d: bool) -> Self;
    pub fn state(self, s: State) -> Self;

    // mount the trigger in place; push overlay content into `layer`
    pub fn build(self, k: &Kit, layer: &mut Vec<El>) -> El;
    // split form for clipped/memo subtrees: same `key` for both
    pub fn build_trigger(self, k: &Kit) -> El;
    pub fn build_overlay(self, k: &Kit, layer: &mut Vec<El>);
    pub fn trigger(self, k: &Kit) -> El; // field only, app opens its own menu
}
```

Minimal controlled select:

```rust
const FRUITS: [&str; 3] = ["Apple", "Banana", "Cherry"];

fn fruit_select(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    Select::new("fruit", &FRUITS)
        .label("Fruit")
        .placeholder("Pick a fruit")
        .current(s.fruit.as_deref())                 // Option<&str>
        .open(s.open.as_deref() == Some("fruit"))
        .on_toggle(|s: &mut App| {
            s.open = if s.open.as_deref() == Some("fruit") {
                None
            } else {
                Some("fruit".to_owned())
            };
        })
        .on_close(|s: &mut App| {
            if s.open.as_deref() == Some("fruit") {
                s.open = None;
            }
        })
        .on_choose(|s: &mut App, value: &str, _tx: &mut Tx| {
            s.fruit = Some(value.to_owned());
            s.open = None;
        })
        .build(k, layer)
}
```

`on_choose` receives the **label** for `Select::new`/`grouped`, and the **stable id** for
`Select::options`. Use keyed options when labels can repeat:

```rust
let options = [
    SelectOption::new("pool-a", "Fast").detail("Pool A"),
    SelectOption::new("pool-b", "Fast").detail("Pool B"),
];
Select::options("pool", &options)
    .current(s.pool_id.as_deref())
    .on_choose(|s: &mut App, id: &str, _tx| s.pool_id = Some(id.to_owned()))
    .build(k, layer);
```

Field appearance inside `Field`:

```rust
Select::new("theme", &["System", "Light", "Dark"])
    .appearance(SelectAppearance::Field)
    .fill()
    .menu_width(280.0)
    .build(k, layer);
```

Mount: `root(body, layer)`. If the trigger sits inside a clipped or `memo` subtree, build the
trigger with `build_trigger(k)` there and call `build_overlay(k, layer)` at the root with the
same `key` (`select.rs:414-437`).

## Buttons, badges, progress, callouts, cards, dividers, spinner

All are `rune_kit` root re-exports and end in `.build(&Kit) -> El`.

### Button

`crates/rune-kit/src/controls/actions.rs:191-341`.

```rust
Button::new("Save")
    .variant(ButtonVariant::Contrast)     // Neutral, Danger, Warning, Outline, Contrast,
                                          // Submit, Ghost, GhostMuted, GhostFaint, Loading
    .control_size(ControlSize::Regular)   // Mini 16 | Small 20 | Regular 24 | Large 28 | ExtraLarge 36
    .icon(k.glyph.check)
    .shortcut("cmd+s")
    .show_shortcut()
    .disabled(false)
    .on_press(|s: &mut App| s.save())
    .build(k)
```

Other methods: `.help(text)`, `.expanded(bool)`, `.pressed(bool)` (toggle/aria-pressed),
`.rolling(key)` (animated label), `.label_with(|font, ink| El)`, `.leading(El)`, `.trailing(El)`,
`.on_press_tx(|s, tx| …)`, `.state(State::Focus)` for forced story states. To make it the window's
Return target, chain the `El` method after build: `.build(k).default_button()`
(`crates/rune/src/el/focus.rs:595-604`).

### Badge / Divider

`crates/rune-kit/src/containers/badge.rs`.

```rust
Badge::new("3")
    .variant(BadgeVariant::Subtle) // Neutral, Accent, Subtle, Warning, Danger, Success
    .standard()                    // larger 18 pt appearance
    .mono()                        // monospace label
    .icon(k.glyph.check_small)
    .build(k);

Divider::horizontal().build(k);
Divider::vertical().build(k);      // 1 pt, fill k.c.border_base
```

### Progress / Spinner

`crates/rune-kit/src/feedback.rs`.

```rust
Progress::new(Some(0.6)).label("Progress").show_value().build(k); // value is 0.0..=1.0
Progress::new(None).label("Loading").build(k);                    // indeterminate

Spinner::new().size(18.0).color(k.c.icon_muted).build(k);         // 18 pt default
```

`Progress::new` takes `Option<f32>`. `ProgressCircle::new(f32)` exists but is not needed here.

### Callout

`crates/rune-kit/src/containers/callout.rs:42-203`.

```rust
Callout::new()
    .variant(CalloutVariant::Warning) // Info, Warning, Danger, Success, Neutral
    .title("Unsaved changes")
    .description("Save before closing to keep your edits.")
    .action(Button::new("Save").on_press(|s: &mut App| s.save()).build(k))
    .on_close(|s: &mut App| s.error = None)
    .build(k)
```

Shorthands: `Callout::info()`, `warning()`, `danger()`, `success()`, `neutral()`.
`.hide_icon()`, `.icon(&Icon)`, `.leading(El)`, `.trailing(El)`, `.child(El)`,
`.role("alert")`/`.role("status")` for live error/status announcements.

### Card

`crates/rune-kit/src/containers/card.rs`.

```rust
Card::new()
    .accent(k.c.danger.icon)                       // optional left rule / icon tint
    .title("Card title", Some(k.glyph.circle_x))   // None draws a faint dash placeholder
    .description("Small supporting text.")
    .child(text("Custom body").font(k.ty.body).color(k.c.text_muted))
    .action(Button::new("Action").on_press(|s: &mut App| s.save()).build(k))
    .build(k)
```

Key the result (`.build(k).key(id)`) when sibling cards can reorder; the root itself is unkeyed.

### Switch

`crates/rune-kit/src/controls/switch.rs`.

```rust
Switch::new(s.sync)                       // checked state comes from the app
    .label("Sync")                        // visible label
    .description("Sync this workspace across devices")
    .flat()                               // no sheen / knob gradients / shadows
    .control_size(ControlSize::Mini)      // Mini 36×16 (default), Small, Regular, Large, ExtraLarge
    .on_toggle(|s: &mut App| s.sync = !s.sync)
    .build(k)
```

`Switch::new` does not flip itself: `on_toggle` runs your handler (`on_toggle_tx` gets `Tx`).
`.standard()` selects the older, larger look and `.web()` the compact web look (both keep their
own sizes). `.hide_label()` keeps the visible label only for accessibility. `.disabled(true)` or
`.state(State::Disabled)` grays it out.

### Dialog

`crates/rune-kit/src/overlays/dialog.rs:113-470`. `Dialog::build` returns `()` and pushes the
modal into the overlay layer; it must be mounted with `rune_kit::root`.

```rust
impl Dialog {
    pub fn new(key: impl Into<String>, title: impl Into<String>) -> Self;
    pub fn open(self, open: bool) -> Self;
    pub fn modal(self, modal: bool) -> Self;              // default true
    pub fn description(self, d: impl Into<String>) -> Self;
    pub fn child(self, body: El) -> Self;                 // repeatable
    pub fn width(self, width: f32) -> Self;               // default 480
    pub fn height(self, height: f32) -> Self;             // default 368
    pub fn fit(self) -> Self;                             // height fits content
    pub fn header(self, shown: bool) -> Self;
    pub fn click_outside(self, close: bool) -> Self;      // default true for modals
    pub fn close_label(self, label: impl Into<String>) -> Self;
    pub fn close_disabled(self, disabled: bool) -> Self;
    pub fn close_button(self, shown: bool) -> Self;
    pub fn footer(self, footer: El) -> Self;
    pub fn footer_fill(self, fill: Color) -> Self;
    pub fn movable<S: 'static>(self, offset: [f32; 2], on_move: impl Fn(&mut S, [f32; 2]) + 'static) -> Self;
    pub fn resizable<S: 'static>(self, size: [f32; 2], on_resize: impl Fn(&mut S, [f32; 2]) -> [f32; 2] + 'static) -> Self;
    pub fn preserve_focus_on_body_press(self, preserve: bool) -> Self;
    pub fn on_close<S: 'static>(self, f: impl Fn(&mut S) + Clone + 'static) -> Self;
    pub fn build(self, k: &Kit, layer: &mut Vec<El>);
}
```

```rust
fn edit_dialog(s: &App, k: &Kit, layer: &mut Vec<El>) {
    Dialog::new("edit-item", "Edit item")
        .open(s.dialog_open)
        .modal(true)
        .width(460.0)
        .fit()
        .description("Changes apply immediately.")
        .child(text("Dialog body").font(k.ty.body).color(k.c.text_base))
        .footer(
            row()
                .gap(8.0)
                .justify_end()
                .child(Button::new("Cancel").on_press(|s: &mut App| s.dialog_open = false).build(k))
                .child(
                    Button::new("Save")
                        .variant(ButtonVariant::Contrast)
                        .on_press(|s: &mut App| {
                            s.save();
                            s.dialog_open = false;
                        })
                        .build(k),
                ),
        )
        .on_close(|s: &mut App| s.dialog_open = false)
        .build(k, layer);
}
```

Build it while filling `layer`, then `root(body, layer)`. A modal traps focus and focuses its
first text field (or an element marked `.autofocus()`; `TextInput::autofocus()` exists), and
Escape/outside-press call `on_close`. `Dialog::open(false)` does nothing.

## Tabs

### Simplest alternative: SegmentedControl as tabs

`SegmentedControl` (`rune_kit::SegmentedControl`) is the lightest tabs-like control:
`role("tablist")`, keyboard focus group, selection, optional panel association.

```rust
SegmentedControl::new(&["Details", "Activity"], Some(s.section))
    .label("Sections")
    .as_tabs()
    .controls(0, "details-panel")
    .controls(1, "activity-panel")
    .on_pick(|s: &mut App, i: usize, _tx: &mut Tx| s.section = i)
    .build(k)
```

Other methods: `.width(Option<f32>)`, `.fit()`, `.segment_size(w, h)`, `.icon(i, &Icon)`,
`.help(i, text)`, `.segment_state(i, State)`. `on_pick` is `Fn(&mut S, usize, &mut Tx) + Clone`.

### Full TabStrip

`TabStrip` is re-exported at `rune_kit::TabStrip`, but `TabItem`, `TabOrientation`, and
`TabDragState` are only in `rune_kit::shell`:

```rust
use rune_kit::shell::{TabItem, TabOrientation, TabStrip};

let strip = TabStrip::new("tabs", TabOrientation::Horizontal)
    .tabs([
        TabItem::new("one", "One"),
        TabItem::new("two", "Two").closable(false),
    ])
    .active(Some(s.tab.as_str()))
    .viewport_width(Some(600.0))
    .on_select(|s: &mut App, id: &str, _tx: &mut Tx| s.tab = id.to_owned())
    .on_close(|s: &mut App, id: &str, _tx: &mut Tx| s.tabs.retain(|t| t.id() != id))
    .build(k);
```

`TabStrip<'a, S>` needs the app state type inferred from handlers. It is a full browser-style
strip (drag reorder, tear-out, close buttons, overflow scroll); for two or three static sections,
`SegmentedControl::as_tabs` is far less state and code. `TabStrip::build_layered(k, &mut layer)`
is the variant whose torn-out tab floats above the window.

## Rune primitives

### Scrolling

`El::scroll(ScrollSpec)` (`crates/rune/src/el/scroll.rs:6-25`):

```rust
pub fn scroll(self, spec: ScrollSpec) -> Self
pub fn scroll_x(self) -> Self
pub fn scroll_xy(self) -> Self

pub struct ScrollSpec { pub stick_bottom: bool } // Default, ScrollSpec::stick_bottom()
```

A viewport needs a bounded height; every growing ancestor must be allowed to shrink:

```rust
use rune_kit::ScrollBar as _; // brings `El::scroll_bar(&Kit)` into scope

let list = col()
    .key("item-list")
    .w_full()
    .grow(1.0)                 // share the parent's bounded height
    .min_h(0.0)                // critical: let the viewport actually overflow
    .scroll(ScrollSpec::default())
    .scroll_bar(k)             // optional kit-styled scroll thumb
    .children(rows);
```

For a chat/log transcript: `ScrollSpec::stick_bottom()`. For a fixed-height area:
`.h(360.0).scroll(ScrollSpec::default())`. `El::scroll_x()` is a horizontal filmstrip;
`.scroll_xy()` does both.

### Text, colours, fonts

```rust
text("Title").font(k.ty.ui_medium).color(k.c.text_base)
text(format!("{} items", n)).font(k.ty.caption()).color(k.c.text_faint)
text("fn main() {}").font(k.ty.mono).color(k.c.text_muted)
```

`rune::TextStyle` (`crates/rune-core/src/tok.rs:63-137`) has `new(size, weight)`, `.lh(px)`,
`.tracking(px)`, `.mono()`, `.italic()`, `.variations(...)`, `.features(...)`,
`.optical_size(px)`. `TextStyle::new(14.0, 400.0).lh(20.0)` is a valid custom style for
`TextInput::text_style` / a `text()` element.

### Focus, keyboard, and a clickable row

Focus/keyboard primitives:

```rust
el.focusable(true)                                      // Tab stop; pointer can focus
el.press_on_return()                                    // Return activates this control
el.on_key(|s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx| -> bool { /* true = consume */ })
tx.focus("element-key", true);                          // focus after this change (ring on)
tx.focus_when_shown("element-key", true);               // focus when it mounts
tx.blur();
el.default_button();                                    // window/default Return target (needs on_press)
```

Clickable row (kit-styled hover/press/focus ring):

```rust
use rune::{Color, Cursor};

fn item_row(s: &App, k: &Kit, item: &Item) -> El {
    let id = item.id.clone();
    let selected = s.selected.as_deref() == Some(item.id.as_str());

    let row = row()
        .key(format!("item-{}", item.id))
        .role("button")
        .label(item.title.clone())
        .focusable(true)
        .press_on_return()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(k.radius.sm)
        .fill(if selected { k.c.layer_02 } else { Color::TRANSPARENT })
        .cursor(Cursor::Pointer)
        .child(
            text(item.title.clone())
                .font(k.ty.ui_compact)
                .color(k.c.text_base)
                .grow(1.0)
                .shrink()
                .truncate()
                .a11y_hidden(),
        )
        .on_press(move |s: &mut App| s.selected = Some(id.clone()));

    k.focus_ring(k.interactive(row), 2.0, 2.0)
}
```

- `k.interactive(e)` attaches the kit's live hover/press overlays (`c.hover`, `c.pressed`).
- `k.focus_ring(e, 2.0, 2.0)` attaches `c.border_focus` as the keyboard ring.
- `role("button")` + `.label(..)` + `.focusable(true)` gives the row button semantics; the inner
  text is `.a11y_hidden()` because the row already carries the name.
- For Space/Return activation, `press_on_return()` covers Return; Space presses the focused
  control by Rune's default.

## Forms: TextInput with custom state

A complete, minimal form pattern:

```rust
use rune::{El, TextEdit, Tx, col, row};
use rune_kit::{Button, ButtonVariant, Field, Kit, TextInput};

#[derive(Default)]
struct Form {
    title: TextEdit,
    error: Option<String>,
    save_count: u32,
}

impl Form {
    fn validate(&mut self) {
        self.error = self.title.text.trim().is_empty().then(|| "Title is required".to_owned());
    }

    fn save(&mut self) {
        self.validate();
        if self.error.is_none() {
            self.save_count += 1;
        }
    }

    fn reset(&mut self) {
        self.title.replace_text("");
        self.error = None;
    }
}

fn form(s: &Form, k: &Kit) -> El {
    let input = TextInput::new(&s.title)
        .label("Title")
        .placeholder("Untitled item")
        .width(None)
        .invalid(s.error.is_some())
        .on_edit(|s: &mut Form| &mut s.title)
        .on_change(|s: &mut Form, _tx: &mut Tx| s.validate())
        .on_submit(|s: &mut Form, _tx: &mut Tx| s.save())
        .build(k);

    let save = Button::new("Save")
        .variant(ButtonVariant::Contrast)
        .on_press(|s: &mut Form| s.save())
        .build(k)
        .default_button(); // Return from the field activates Save when it has no on_submit

    col()
        .gap(12.0)
        .child(Field::new().label("Title").control(input).suffix(s.error.as_deref().unwrap_or("")).build(k))
        .child(row().gap(8.0).justify_end().child(save))
        .build(k)
}
```

Notes:

- Validation in `.on_change` is immediate and sees the new text; the same frame's rebuild can
  read `s.error`.
- The `default_button` is optional; the field's own `.on_submit` takes Return first.
- Resetting from a separate button is just `s.reset()`; no key change is needed. Replacing the
  model (`s.title = TextEdit::new("")`) also works, but then key the field if you want to force a
  remount (`TextInput::new(&s.title).build(k).key(format!("title-{}", s.generation))`).
- `TextInput` always draws a 280 pt box unless `.width(None)`; inside `Field`, use `.width(None)`.

## Headless snaps and scenes

Scenes are declared on `AppSpec` (`crates/rune/src/tooling.rs:24-26`):

```rust
pub scenes: &'static [(&'static str, fn(&mut S))]
```

Each is a plain `fn(&mut S)` that mutates the initial state before the first frame. `init` seeds
the mock/default state; a scene overrides just what the snapshot needs.

```rust
#[derive(Default)]
struct App { items: Vec<String>, dialog_open: bool, tab: usize }

fn fixture_items() -> Vec<String> {
    // Or load a JSON/TOML fixture from disk here.
    vec!["Design sync".to_owned(), "Ship v0.1".to_owned()]
}

fn scene_populated(s: &mut App) {
    s.items = fixture_items();
}

fn scene_dialog(s: &mut App) {
    s.dialog_open = true;
}

fn main() {
    rune::run(AppSpec::<App> {
        scenes: &[
            ("default", |_| {}),
            ("populated", scene_populated),
            ("dialog-open", scene_dialog),
            ("tab-activity", |s| s.tab = 1),
        ],
        ..AppSpec::new("Syncraft", (1100.0, 720.0), App::default, view)
    });
}
```

Because `scenes` is `&'static [...]`, scene functions cannot capture values. Read environment
variables or fixture files inside the function, or build the fixture in `init`. `AppSpec::setup`
(`fn(&mut S, Waker)`) runs once at startup for async/asset loading.

### CLI (debug builds include tooling; release needs Rune's `tooling` feature)

```sh
# List the scene names (and JSON for tooling):
cargo run --manifest-path crates/syncraft-rune/Cargo.toml -- --list-scenes
cargo run --manifest-path crates/syncraft-rune/Cargo.toml -- --list-scenes --json

# Render a scene offscreen to PNG (no window, deterministic virtual clock):
cargo run --manifest-path crates/syncraft-rune/Cargo.toml -- --snap target/ui-default.png --scene default --size 1100x720 --scale 2
cargo run --manifest-path crates/syncraft-rune/Cargo.toml -- --snap target/ui-filled.png --scene populated --theme dark --settle
cargo run --manifest-path crates/syncraft-rune/Cargo.toml -- --snap target/ui-dialog.png --scene dialog-open --at 0.4

# Inspect the element tree / styles / a11y instead of pixels:
cargo run --manifest-path crates/syncraft-rune/Cargo.toml -- --tree target/ui-tree.json --scene populated --settle

# Replay input against the mock state, then snap a later frame:
cargo run --manifest-path crates/syncraft-rune/Cargo.toml -- --script scripts/form.json --snap target/ui-form.png --at 0.8 --settle
```

Flags from `crates/rune/src/tooling/flags.rs`:

| Flag | Meaning |
|---|---|
| `--snap OUT.png` | Render offscreen (no window) to PNG at `--at` seconds. |
| `--scene NAME` | Start from a named `AppSpec::scenes` entry. |
| `--list-scenes` / `--list-scenes --json` | Print scene names and exit. |
| `--at SECONDS` (or `mark:NAME±S`) | Virtual capture time. |
| `--settle` | Run layout callbacks (`on_layout`, `on_visible`, …) before capture. |
| `--size WxH` | Viewport size in points. |
| `--scale N` | Device scale factor (default 2). |
| `--theme dark\|light` | System appearance (`cx.system_dark()`). |
| `--script FILE.json` | Replay timestamped input events headlessly. |
| `--tree OUT.json` | Write the element tree with layout/drawn rects, styles, and a11y. |
| `--crop KEY` | Crop `--snap`/`--out`/`--strip`/`--video` to an element key or path. |
| `--frames N`, `--out DIR`, `--strip OUT.png`, `--video OUT.mp4`, `--html OUT.html` | Frame dumps, contact sheets, video, static HTML export. |
| `--window KEY`, `--list-windows` | Select a secondary window/overlay in multi-window apps. |
| `--playground` | Open Rune's built-in story browser instead of the app's scenes. |
| `--help` | Print the full tooling flag list. |

Script format (`crates/rune/src/tooling/script.rs`; `--script` events are a JSON array):

```json
[
  { "t": 0.1, "focus_key": "title-input" },
  { "t": 0.2, "type": "type", "text": "Weekly sync" },
  { "t": 0.4, "type": "tap", "key": "save-button" },
  { "t": 0.6, "type": "key", "name": "tab" }
]
```

- `{"focus_key": "..."}` focuses an element by its `.key(..)`.
- `{"type": "tap", "key": "..."}` clicks an element; `"x"`/`"y"` click points.
- `{"type": "type", "text": "..."}` types characters.
- `{"type": "key", "name": "..."}` presses a named key; `{"shortcut": "cmd+s"}` sends a chord.
- `{"paste": "..."}` pastes text; `{"modifier": "...", "down": true}` holds/releases modifiers.

`--script` is headless replay; `--window-script` replays on the wall clock in a real window.
Use `--at` after the last script event plus enough time for the resulting transition, and
`--settle` when a layout callback must have run before the snapshot.

## API differences from the requested list / gotchas

1. **`TextInput::label` and `TextArea::label` do not draw a label.** They are accessibility-only.
   Wrap in `Field::new().label("…")` for a visible label; keep the inner `.label(..)` too so the
   editor itself is named for assistive technology.
2. `TextInput`/`TextArea` take `&TextEdit` in `new`, not a `String` or `&str`, and default to a
   **280 pt** width. `.width(None)` fills the parent (the usual choice inside `Field`).
3. **`TextArea`'s plain Return does not insert a newline.** It submits / presses the default
   button; attach `.on_submit(|s, _| s.notes.insert("\n"))` for a notes editor, or handle Enter
   in `.on_key`.
4. **`Select::build` is `build(k: &Kit, layer: &mut Vec<El>) -> El`**, unlike non-overlay
   components' `.build(&k)`. `Select::on_toggle` does not flip `open` for you; the app owns
   `open`, `on_close`, and closing on choose.
5. `Select::current` takes `Option<&str>`, not `Option<String>`; use `.current(s.value.as_deref())`.
   The kit README's `Some(&s.model)` shorthand does not type-check for a `String` field.
6. **`TabStrip`, `TabItem`, `TabOrientation`: only `TabStrip` is at the crate root.** Import
   `rune_kit::shell::{TabItem, TabOrientation, TabStrip}`. For simple tabs, `SegmentedControl`
   with `.as_tabs()` is much simpler.
7. `Progress::new` takes `Option<f32>` (`None` = indeterminate), not a plain `f32`.
   `Divider` is `Divider::horizontal()` / `Divider::vertical()` (no `Divider::new()`);
   `Card::new()` takes no title (`title(text, Option<&Icon>)`), and `Callout::new()` /
   `Callout::info()` take no variant argument (use `.variant(..)`).
8. `Dialog::build(k, &mut layer)` returns `()`, not the panel. It must be mounted through
   `rune_kit::root`; the same is true for `Select` overlays and all menus/popovers.
9. `Chain`-style shortcuts don't exist here: `.default_button()` is an `El` method, so chain it
   after `.build(k)`, not on the builder.
10. Syncraft's `rune-kit` has `default-features = false`; the optional Markdown/Mermaid/math
    modules are unavailable, but all controls above are core and available. Syncraft has **no
    `rune-theme-opencode` dependency**, so use `Kit::neutral` or `Kit::from_palette`; the
    gallery's `rune_theme_opencode::kit` / `icons` imports are not available in this workspace.
11. Forced visuals (`State::Hover`, `State::Focus`, `State::Disabled`, `State::Pressed`) are for
    galleries/stories; live state comes from the runtime. Use `.disabled(true)` for real disabled
    controls (it also drops handlers).
