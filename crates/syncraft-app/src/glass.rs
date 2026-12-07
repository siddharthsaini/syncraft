//! The glass look: Horizon Offline Launcher's current launcher design (`docs/design-system.md`,
//! "Glass" in the original launcher repository, MIT). Frosted plates, white text at a few
//! opacities, one accent, Geist for the interface and Bricolage Grotesque for the names, the
//! design's sizes and its motion.
//!
//! The reference draws each plate from the pixel sunset behind it, blurred and tinted. Syncraft
//! deliberately has no sunset scene: the page is the flat colour the reference paints before its
//! scene, and a plate is the same tint mixed over it. Every size, colour, radius and animation is
//! the design's.
//!
//! Also here: the hover fades and the switch's slide (the design's `transition-colors` and
//! `duration-200`), inspired by the launcher's `glass_ui.rs` and `motion.rs`.

use gpui::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Div, ElementId, FontWeight, Hsla,
    IntoElement, SharedString, Stateful, Svg, div, linear_color_stop, linear_gradient, prelude::*,
    px, rgb, rgba, svg, transparent_black,
};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The look's defaults, as the design's `horizon_theme::glass`.
pub const ACCENT: u32 = 0x6b4bff;
pub const TINT: f32 = 0.06;
pub const BLUR: f32 = 24.;
/// The page before the (absent) scene.
pub const PAGE: u32 = 0x0a0919;
/// The light look's page: the dawn the reference washes with white, without its scene.
pub const LIGHT_PAGE: u32 = 0xf2f1f7;
/// The dark text on a light accent, and on the white buttons.
pub const ON_LIGHT: u32 = 0x100a1f;
/// A running game or server, and a ready instance.
pub const LIVE: u32 = 0x4ade80;
/// Busy (pulsing) and partly-working states.
pub const WARN: u32 = 0xf2c46b;
/// Destructive menu rows.
pub const DANGER: u32 = 0xff8a8a;
pub const DANGER_HOVER: u32 = 0xff6b6b;

/// Text families: Geist for everything, Bricolage for page, world and dialog names.
pub const FONT: &str = "Geist";
pub const DISPLAY_FONT: &str = "Bricolage Grotesque Display";
pub const HEADING_FONT: &str = "Bricolage Grotesque Heading";
pub const MONO: &str = "Geist Mono";

/// Corners, in px. No step anywhere: everything is round.
pub mod radius {
    /// Dialogs.
    pub const MODAL: f32 = 28.;
    /// Panels (the sidebar, cards, the tabbed panel).
    pub const PANEL: f32 = 20.;
    /// Menus and popovers; choice cards in dialogs.
    pub const POPOVER: f32 = 16.;
    /// The Play group, the big icon buttons, the top bar's tab strip.
    pub const LARGE: f32 = 14.;
    /// Rows, chips, fields in dialogs.
    pub const ROW: f32 = 12.;
    /// Buttons, tabs, small fields, menu rows.
    pub const CONTROL: f32 = 10.;
}

/// How opaque white text is in each role (the design's `text-white/NN`).
pub mod ink {
    pub const FULL: f32 = 1.;
    pub const STRONG: f32 = 0.8;
    pub const SOFT: f32 = 0.75;
    pub const BODY: f32 = 0.7;
    pub const MUTED: f32 = 0.65;
    pub const NOTE: f32 = 0.6;
    pub const QUIET: f32 = 0.55;
    pub const FAINT: f32 = 0.5;
    pub const DIM: f32 = 0.45;
    pub const PLACEHOLDER: f32 = 0.4;
}

/// How opaque white fills are (`bg-white/[0.NN]`): rows hovered, selected, buttons, fields.
pub mod fill {
    pub const HOVER: f32 = 0.05;
    pub const ROW_HOVER: f32 = 0.06;
    pub const FIELD: f32 = 0.07;
    pub const BUTTON: f32 = 0.08;
    pub const SELECTED: f32 = 0.1;
    pub const FIELD_FOCUS: f32 = 0.11;
    pub const ACTIVE: f32 = 0.12;
    pub const BUTTON_HOVER: f32 = 0.14;
}

/// The look's colours for one accent and glass setting; the design's `Glass`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    pub accent: u32,
    /// The accent mixed half with white: progress bars, ticks, the focus ring, links.
    pub accent_soft: u32,
    /// A dark violet from the accent: what the plates are tinted with.
    pub base: u32,
    /// Text on the accent: white, or [`ON_LIGHT`] on a light accent.
    pub on_accent: u32,
    /// A plate's fill and its opacity.
    pub plate: u32,
    pub plate_alpha: f32,
    pub tint: f32,
    pub blur: f32,
}

impl Glass {
    /// The design's sums: `color-mix(in oklab, accent 52%, white)`,
    /// `color-mix(in oklab, accent 10%, #14111d)` and the plate's white over the base.
    pub fn new(accent: u32, tint: f32, blur: f32) -> Glass {
        let base = mix_oklab(accent, 0x14111d, 0.10);
        let base_alpha = 0.22;
        let alpha = tint + (1. - tint) * base_alpha;
        let plate = channels(|s| {
            let premul = tint + (1. - tint) * base_alpha * (((base >> s) & 255) as f32 / 255.);
            premul / alpha
        });
        Glass {
            accent,
            accent_soft: mix_oklab(accent, 0xffffff, 0.52),
            base,
            on_accent: if luminance(accent) > 0.4 {
                ON_LIGHT
            } else {
                0xffffff
            },
            plate,
            plate_alpha: alpha,
            tint,
            blur,
        }
    }

    pub fn default_look() -> Glass {
        Glass::new(ACCENT, TINT, BLUR)
    }
}

/// The syncraft accent choices as the design's glass swatches.
pub fn accent_rgb(accent: syncraft_core::config::Accent) -> u32 {
    use syncraft_core::config::Accent;
    match accent {
        Accent::Purple => ACCENT,
        Accent::Blue => 0x2563eb,
        Accent::Teal => 0x0f766e,
        Accent::Orange => 0xc2410c,
        Accent::Rose => 0xbe185d,
    }
}

thread_local! {
    /// The look's colours for the player's accent.
    static LOOK: std::cell::Cell<Glass> = std::cell::Cell::new(Glass::default_look());
    /// The light appearance: the glass look's white ink and fills turn to [`ON_LIGHT`].
    static LIGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The opt-in frosted presentation, its panel milkiness, and how transparent the app
    /// window is.
    static FROSTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FROST: std::cell::Cell<f32> = const { std::cell::Cell::new(0.3) };
    static TRANSPARENCY: std::cell::Cell<f32> = const { std::cell::Cell::new(0.5) };
}

/// Set as each frame's pages start being built: the colours for the player's accent.
pub fn set_look(look: Glass) {
    LOOK.set(look);
}

/// Set as each frame's pages start being built: whether the appearance is light.
pub fn set_light(light: bool) {
    LIGHT.set(light);
}

/// Set as each frame's pages start being built: the opt-in frosted presentation, how milky its
/// panels are, and how transparent the app window is.
pub fn set_frosted(on: bool, frost: f32, transparency: f32) {
    FROSTED.set(on);
    FROST.set(frost.clamp(0., 1.));
    TRANSPARENCY.set(transparency.clamp(0., 1.));
}

/// Whether the frosted presentation is on.
pub fn frosted() -> bool {
    FROSTED.get()
}

/// How milky the panels are, 0 (clear) to 1 (milky).
fn frost() -> f32 {
    FROST.get().clamp(0., 1.)
}

/// How transparent the app window is, 0 (opaque) to 1 (fully transparent).
fn transparency() -> f32 {
    TRANSPARENCY.get().clamp(0., 1.)
}

/// The look's colours.
pub fn look() -> Glass {
    LOOK.get()
}

/// Whether the light appearance is drawn.
pub fn light() -> bool {
    LIGHT.get()
}

/// A colour of the look (`0xrrggbb`).
pub fn color(c: u32) -> Hsla {
    rgb(c).into()
}

/// A colour with alpha (`0xrrggbbaa`).
pub fn alpha(c: u32, a: f32) -> Hsla {
    rgba((c << 8) | ((a.clamp(0., 1.) * 255.).round() as u32)).into()
}

/// The page behind everything.
pub fn page() -> Hsla {
    color(if light() { LIGHT_PAGE } else { PAGE })
}

/// The window's backdrop: the flat page when the plain look is on; under the frosted look, a
/// translucent accent-tinted page that lets the windows behind Syncraft show through. Deliberately
/// no sunset: the hues come from the player's accent and the look's cool base.
pub fn app_background() -> Div {
    let base = div().absolute().top_0().left_0().size_full();
    if !frosted() {
        return base.bg(page());
    }
    // Transparency is the window's alpha: 0 leaves the page opaque, 100 removes it entirely so the
    // windows behind show through. Blur does not change this value; it only softens that backdrop.
    let veil = 1. - transparency();
    if veil <= 0. {
        return base;
    }
    let accent = color(look().accent);
    let (top, bottom, cool) = if light() {
        (0xf7f6fc, 0xe8e5f2, 0xffffff)
    } else {
        (0x0a0919, 0x14102b, 0x2a1b66)
    };
    base.bg(color(top).opacity(veil))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(linear_gradient(
                    150.,
                    linear_color_stop(color(top).opacity(veil), 0.),
                    linear_color_stop(color(bottom).opacity(veil * 0.75), 1.),
                )),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(linear_gradient(
                    25.,
                    linear_color_stop(accent.opacity(veil * if light() { 0.14 } else { 0.26 }), 0.),
                    linear_color_stop(transparent_black(), 0.62),
                )),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(linear_gradient(
                    225.,
                    linear_color_stop(
                        color(cool).opacity(veil * if light() { 0.55 } else { 0.42 }),
                        0.,
                    ),
                    linear_color_stop(transparent_black(), 0.72),
                )),
        )
}

/// The look's green (`--live`): darker in light, to read on white plates.
pub fn live() -> Hsla {
    color(if light() { 0x15803d } else { LIVE })
}

/// The look's amber (`--warn`).
pub fn warn() -> Hsla {
    color(if light() { 0xb45309 } else { WARN })
}

/// The look's red (`--danger`).
pub fn danger() -> Hsla {
    color(if light() { 0xdc2626 } else { DANGER })
}

/// A solid control's fill (the frost slider's knob): white, or the ink in light.
pub fn paper() -> Hsla {
    if light() {
        color(ON_LIGHT)
    } else {
        gpui::white()
    }
}

/// White at `a`: the dark look's ink and fills. In light, the ink at `a`, so every part keeps
/// its weight on the light plates.
pub fn white(a: f32) -> Hsla {
    if light() {
        color(ON_LIGHT).opacity(a)
    } else {
        gpui::white().opacity(a)
    }
}

/// The accent's soft shade as text, links, ticks and the focus ring.
pub fn accent_soft() -> Hsla {
    color(look().accent_soft)
}

/// Builds a colour from a function of each channel's shift (16, 8, 0) giving 0..=1.
fn channels(f: impl Fn(u32) -> f32) -> u32 {
    [16, 8, 0].iter().fold(0, |out, &s| {
        out | ((f(s).clamp(0., 1.) * 255.).round() as u32) << s
    })
}

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn from_linear(c: f32) -> f32 {
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1. / 2.4) - 0.055
    }
}

/// sRGB to OKLab (Björn Ottosson's matrices, as CSS Color 4 uses).
// The matrices as CSS Color 4 publishes them, digit for digit.
#[allow(clippy::excessive_precision)]
pub fn oklab(c: u32) -> [f32; 3] {
    let [r, g, b] = [16, 8, 0].map(|s| to_linear(((c >> s) & 255) as f32 / 255.));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// OKLab back to sRGB, clamped to the gamut.
// The matrices as CSS Color 4 publishes them, digit for digit.
#[allow(clippy::excessive_precision)]
pub fn from_oklab([l, a, b]: [f32; 3]) -> u32 {
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    let rgb = [
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    ];
    channels(|s| from_linear(rgb[(2 - s / 8) as usize]))
}

/// CSS `color-mix(in oklab, a p, b)`: `p` of `a`, the rest `b`.
pub fn mix_oklab(a: u32, b: u32, p: f32) -> u32 {
    let (x, y) = (oklab(a), oklab(b));
    from_oklab([0, 1, 2].map(|i| x[i] * p + y[i] * (1. - p)))
}

/// WCAG relative luminance, as the design picks the label colour on the accent.
pub fn luminance(c: u32) -> f32 {
    let [r, g, b] = [16, 8, 0].map(|s| {
        let v = ((c >> s) & 255) as f32 / 255.;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn composite(over: u32, opacity: f32, under: u32) -> u32 {
    channels(|s| {
        let a = ((over >> s) & 255) as f32 / 255.;
        let b = ((under >> s) & 255) as f32 / 255.;
        a * opacity + b * (1. - opacity)
    })
}

fn shade(c: u32, factor: f32) -> u32 {
    channels(|s| (((c >> s) & 255) as f32 / 255.) * factor)
}

/// A plate's fill over the page: the design's blur-and-tint on the flat page, or the frosted
/// look's milky, more transparent fill over the gradient.
fn plate_color() -> Hsla {
    if light() {
        if frosted() {
            alpha(0xffffff, 0.26 + 0.58 * frost())
        } else {
            alpha(0xffffff, 0.84)
        }
    } else if frosted() {
        let f = frost();
        let tint = mix_oklab(0xffffff, look().plate, 0.03 + 0.13 * f);
        alpha(tint, 0.10 + 0.34 * f)
    } else {
        alpha(look().plate, look().plate_alpha)
    }
}

/// Menus and dialogs: the design's `hzl-float` (its scene darkened to 62 %), but opaque, so
/// what sits under them never reads through the text. In light, white.
pub fn surface() -> Hsla {
    if light() {
        color(0xffffff)
    } else {
        let under = shade(PAGE, 0.62);
        color(composite(look().plate, look().plate_alpha, under))
    }
}

/// A plate: the design's `.hzl-glass`, round at `radius`. Its content goes after it as
/// children. The frosted look adds a milky edge and a soft top sheen.
pub fn plate(radius: f32) -> Div {
    let d = div()
        .relative()
        .rounded(px(radius))
        .overflow_hidden()
        .bg(plate_color());
    if frosted() {
        let f = frost();
        d.border_1().border_color(white(0.07 + 0.08 * f)).child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(gpui::white().opacity(0.04 + 0.07 * f), 0.),
                    linear_color_stop(transparent_black(), 0.6),
                )),
        )
    } else {
        d
    }
}

/// A menu or popover: the darker float surface, with the design's shadow.
pub fn float(radius: f32) -> Div {
    let d = div()
        .relative()
        .rounded(px(radius))
        .overflow_hidden()
        .bg(surface())
        .shadow_lg();
    if frosted() {
        d.border_1().border_color(white(0.12))
    } else {
        d
    }
}

/// A dialog: the float surface at `radius`; put it over [`scrim_layer`].
pub fn dialog_plate(radius: f32) -> Div {
    float(radius)
}

/// Text at `size` px in Geist, white at `a`, at `weight`.
pub fn text(size: f32, weight: FontWeight, a: f32) -> Div {
    div()
        .font_family(FONT)
        .text_size(px(size))
        .line_height(px((size * 1.4).round()))
        .font_weight(weight)
        .text_color(white(a))
}

/// One of the design's Hugeicons, stroked in `color`.
pub fn icon(name: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(format!("icons/glass/{name}.svg"))
        .flex_none()
        .size(px(size))
        .text_color(color)
}

/// The design's quick curve (`cubic-bezier(0.4, 0, 0.2, 1)`, 150 ms).
pub const QUICK: Motion = Motion {
    ms: 150,
    curve: [0.4, 0., 0.2, 1.],
};
/// `hzl-pop`: `0.2s cubic-bezier(0.2, 0.7, 0.2, 1)`, a fade and a 6 px rise.
pub const POP: Motion = Motion {
    ms: 200,
    curve: [0.2, 0.7, 0.2, 1.],
};
pub const POP_RISE: f32 = 6.;
/// A switch's knob (`transition-[translate] duration-200`).
const SLIDE: Motion = Motion {
    ms: 200,
    curve: [0.4, 0., 0.2, 1.],
};

/// A CSS-style motion: its length and its cubic-bezier curve.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub ms: u64,
    pub curve: [f32; 4],
}

impl Motion {
    pub fn duration(self) -> Duration {
        Duration::from_millis(self.ms)
    }

    /// CSS `cubic-bezier`: input time to progress.
    pub fn ease(self, t: f32) -> f32 {
        cubic_bezier(t.clamp(0., 1.), self.curve)
    }
}

/// `motion` as GPUI plays it. GPUI Fast snaps one-shot animations to their end state under
/// reduced motion, so nothing moves then.
pub fn eased(motion: Motion) -> Animation {
    Animation::new(motion.duration()).with_easing(move |t| motion.ease(t))
}

/// Solve a CSS cubic-bezier at input `x` (Newton, then bisection if it stalls).
fn cubic_bezier(x: f32, [x1, y1, x2, y2]: [f32; 4]) -> f32 {
    fn at(u: f32, a: f32, b: f32) -> f32 {
        3. * (1. - u) * (1. - u) * u * a + 3. * (1. - u) * u * u * b + u * u * u
    }
    fn slope(u: f32, a: f32, b: f32) -> f32 {
        3. * (1. - u) * (1. - u) * a + 6. * (1. - u) * u * (b - a) + 3. * u * u * (1. - b)
    }
    let mut u = x;
    for _ in 0..8 {
        let dx = at(u, x1, x2) - x;
        if dx.abs() < 1e-5 {
            return at(u, y1, y2);
        }
        let d = slope(u, x1, x2);
        if d.abs() < 1e-6 {
            break;
        }
        u = (u - dx / d).clamp(0., 1.);
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.;
        if at(mid, x1, x2) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    at((lo + hi) / 2., y1, y2)
}

/// The element under the pointer and the one it just left, with when that happened. Hover
/// backgrounds ease in and out from these rather than snapping.
struct HoverState {
    on: Option<(SharedString, Instant)>,
    off: Option<(SharedString, Instant)>,
}

static HOVER: Mutex<HoverState> = Mutex::new(HoverState {
    on: None,
    off: None,
});

pub fn track_hover(el: Stateful<Div>, id: SharedString) -> Stateful<Div> {
    el.on_hover(move |hovered, window, _| note_hover(&id, *hovered, window))
}

/// Whether `id` is the element [`hover_fade`] shows hovered now.
pub fn hover_is(id: &SharedString) -> bool {
    HOVER
        .lock()
        .unwrap()
        .on
        .as_ref()
        .is_some_and(|(h, _)| h == id)
}

/// Records that `id` is now hovered or not, for [`hover_fade`].
pub fn note_hover(id: &SharedString, hovered: bool, window: &mut gpui::Window) {
    let mut state = HOVER.lock().unwrap();
    let is_on = state.on.as_ref().is_some_and(|(h, _)| h == id);
    if hovered && !is_on {
        state.off = state.on.take();
        state.on = Some((id.clone(), Instant::now()));
    } else if !hovered && is_on {
        state.off = Some((id.clone(), Instant::now()));
        state.on = None;
    }
    window.refresh();
}

/// A layer filling its parent, round at `r`, for hover fills.
pub fn layer(r: f32) -> impl Fn() -> Div {
    move || div().absolute().top_0().left_0().size_full().rounded(px(r))
}

/// The `layer` made while the element `id` (see [`track_hover`]) is hovered, eased in and out:
/// `paint` draws it at a strength from 0 (not shown) to 1.
pub fn hover_fade(
    id: &SharedString,
    layer: impl FnOnce() -> Div,
    paint: impl Fn(Div, f32) -> Div + 'static,
) -> AnyElement {
    let state = HOVER.lock().unwrap();
    static START: OnceLock<Instant> = OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    let key = |dir: &str, at: Instant| {
        ElementId::named_usize(format!("{id}-{dir}"), (at - start).as_micros() as usize)
    };
    let ease = || eased(QUICK);
    if let Some((_, at)) = state.on.as_ref().filter(|(h, _)| h == id) {
        return layer()
            .with_animation(key("in", *at), ease(), paint)
            .into_any_element();
    }
    if let Some((_, at)) = state
        .off
        .as_ref()
        .filter(|(h, at)| h == id && at.elapsed() < QUICK.duration())
    {
        return layer()
            .with_animation(key("out", *at), ease(), move |d, t| paint(d, 1. - t))
            .into_any_element();
    }
    div().absolute().into_any_element()
}

/// A fill easing between `from` and `to` while hovered.
fn hover_fill(id: &SharedString, r: f32, from: f32, to: f32) -> AnyElement {
    hover_fade(id, layer(r), move |d, t| d.bg(white((to - from) * t)))
}

/// Makes a control reachable with Tab, pressed with Enter or Space, with a ring when the
/// keyboard put it in focus.
pub fn keyboard(el: Stateful<Div>) -> Stateful<Div> {
    let ring = look().accent_soft;
    let gap = if light() { LIGHT_PAGE } else { PAGE };
    let shadow = |color, spread: f32| BoxShadow {
        color,
        offset: gpui::point(px(0.), px(0.)),
        blur_radius: px(0.5),
        spread_radius: px(spread),
        inset: false,
    };
    el.tab_index(0)
        .focus_visible(move |s| s.shadow(vec![shadow(color(ring), 4.), shadow(color(gap), 1.5)]))
}

/// The state dot before a row's second line: live green, amber for busy and warnings, the
/// accent's soft shade for an update, white at 35 % for nothing yet.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Live,
    Busy,
    Warn,
    Accent(u32),
    Off,
}

pub fn dot(tone: Tone) -> Div {
    let c = match tone {
        Tone::Live => live(),
        Tone::Busy | Tone::Warn => warn(),
        Tone::Accent(soft) => color(soft),
        Tone::Off => white(0.35),
    };
    div().flex_none().size(px(7.)).rounded_full().bg(c)
}

/// The progress bar: 4 px, white at 12 %, filled in the accent's soft shade.
pub fn bar(value: f32, accent_soft: u32) -> Div {
    div()
        .h(px(4.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(white(fill::ACTIVE))
        .child(
            div()
                .h_full()
                .rounded_full()
                .w(gpui::relative(value.clamp(0., 1.)))
                .bg(color(accent_soft)),
        )
}

/// A small rotating loader for a button that is working. Repeating animations draw at their
/// start under reduced motion, which leaves a still loading glyph.
pub fn spinner(id: impl Into<SharedString>, size: f32, color: Hsla) -> impl IntoElement {
    icon("refresh", size, color).with_animation(
        ElementId::Name(id.into()),
        Animation::new(Duration::from_millis(900)).repeat_synced(),
        |d, p| {
            d.with_transformation(gpui::Transformation::rotate(gpui::radians(
                std::f32::consts::TAU * p,
            )))
        },
    )
}

/// A sidebar row: `rounded-[12px] p-2`, white at 10 % when it is the one shown, 5 % under the
/// pointer. Its icon and lines go in as children.
pub fn row(id: impl Into<SharedString>, current: bool, pr: f32) -> Stateful<Div> {
    let id = id.into();
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .gap(px(12.))
        .w_full()
        .p(px(8.))
        .pr(px(pr))
        .rounded(px(radius::ROW))
        .cursor_pointer();
    let d = if current {
        d.bg(white(fill::SELECTED))
    } else {
        d.child(hover_fill(&id, radius::ROW, 0., fill::HOVER))
    };
    keyboard(track_hover(d, id))
}

/// A row's two lines: the name (14 px semibold) and its state after a dot (12.5 px, 65 %).
pub fn row_text(name: impl Into<SharedString>, state: (Tone, String)) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(
            text(14., FontWeight::SEMIBOLD, ink::FULL)
                .line_height(px(21.))
                .truncate()
                .child(name.into()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_w_0()
                .child(dot(state.0))
                .child(
                    text(12.5, FontWeight::NORMAL, ink::MUTED)
                        .line_height(px(18.75))
                        .truncate()
                        .child(state.1),
                ),
        )
}

/// A square button with one icon: 65 % white, with an 8 % fill under the pointer and 12 % while
/// `active`.
pub fn icon_button(
    id: impl Into<SharedString>,
    name: &'static str,
    size: f32,
    icon_size: f32,
    r: f32,
    active: bool,
) -> Stateful<Div> {
    let id = id.into();
    let group = SharedString::from(format!("{id}-group"));
    let d = div()
        .id(id.clone())
        .group(group.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(r))
        .cursor_pointer();
    let d = if active {
        d.bg(white(fill::ACTIVE))
    } else {
        d.child(hover_fill(&id, r, 0., fill::BUTTON))
    };
    let glyph = icon(
        name,
        icon_size,
        white(if active { ink::FULL } else { ink::MUTED }),
    )
    .relative()
    .group_hover(group, |s| s.text_color(white(ink::FULL)));
    keyboard(track_hover(d.child(glyph), id))
}

/// One tab of a tab strip: 36 px tall, 15 px; the open one white on 12 %, medium.
pub fn tab(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    open: bool,
) -> Stateful<Div> {
    let id = id.into();
    let d = div()
        .id(id.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(radius::CONTROL))
        .cursor_pointer()
        .font_family(FONT)
        .text_size(px(15.))
        .line_height(px(20.));
    let d = if open {
        d.bg(white(fill::ACTIVE))
            .font_weight(FontWeight::MEDIUM)
            .text_color(white(ink::FULL))
    } else {
        d.text_color(white(ink::BODY))
            .hover(|s| s.text_color(white(ink::FULL)))
    };
    let label: SharedString = label.into();
    let d = d.when(!label.is_empty(), |d| d.child(label));
    keyboard(track_hover(d, id))
}

/// A tab with an icon and a count: as [`tab`], the icon 16 px before the label, the count after
/// it in white at 45 %.
pub fn count_tab(
    id: impl Into<SharedString>,
    icon_name: Option<&'static str>,
    label: impl Into<SharedString>,
    count: Option<usize>,
    open: bool,
) -> Stateful<Div> {
    let colour = white(if open { ink::FULL } else { ink::BODY });
    tab(id, "", open)
        .children(icon_name.map(|n| icon(n, 16., colour)))
        .child(label.into())
        .children(count.map(|n| div().text_color(white(ink::DIM)).child(n.to_string())))
}

/// A popover's row: 40 px, 14 px text after a 17 px icon at 60 %, white at 7 % under the pointer.
pub fn menu_row(
    id: impl Into<SharedString>,
    name: &'static str,
    label: impl Into<SharedString>,
    danger: bool,
) -> Stateful<Div> {
    let id = id.into();
    let (fg, icon_color) = if danger {
        let c = self::danger();
        (c, c)
    } else {
        (white(ink::FULL), white(ink::NOTE))
    };
    let hover_color = if danger {
        alpha(DANGER_HOVER, 0.12)
    } else {
        white(0.07)
    };
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .gap(px(12.))
        .h(px(40.))
        .w_full()
        .px(px(12.))
        .rounded(px(radius::CONTROL))
        .cursor_pointer()
        .child(hover_fade(&id, layer(radius::CONTROL), move |d, a| {
            d.bg(hover_color.opacity(hover_color.a * a))
        }))
        .child(icon(name, 17., icon_color).relative())
        .child(
            text(14., FontWeight::NORMAL, 1.)
                .relative()
                .min_w_0()
                .truncate()
                .text_color(fg)
                .child(label.into()),
        );
    keyboard(track_hover(d, id))
}

/// A popover: the float surface, round at 16 with 6 px around its rows.
pub fn popover(width: f32) -> Div {
    float(radius::POPOVER)
        .w(px(width))
        .p(px(6.))
        .flex()
        .flex_col()
}

/// A button: `Primary` is the accent, `Secondary` white at 8 %, `Ghost` only its text.
pub fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    kind: Kind,
) -> Stateful<Div> {
    let look = look();
    let id: SharedString = id.into();
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(36.))
        .px(px(14.))
        .rounded(px(radius::CONTROL))
        .cursor_pointer()
        .font_family(FONT)
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM);
    let d = match kind {
        Kind::Primary => d
            .bg(color(look.accent))
            .text_color(color(look.on_accent))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(|s| s.opacity(0.92)),
        Kind::Secondary => d
            .bg(white(fill::BUTTON))
            .text_color(white(ink::FULL))
            .hover(|s| s.bg(white(fill::BUTTON_HOVER))),
        Kind::Ghost => d
            .text_color(white(ink::BODY))
            .hover(|s| s.bg(white(0.06)).text_color(white(ink::FULL))),
    };
    keyboard(track_hover(d.child(label.into()), id))
}

/// The button kinds the design's `Kind`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    Secondary,
    Ghost,
}

/// A quiet button: white at 8 %, 14 % under the pointer, 14 px medium, `h` tall.
pub fn quiet(id: impl Into<SharedString>, label: impl Into<SharedString>, h: f32) -> Stateful<Div> {
    quiet_icon(id, None, label, h)
}

/// [`quiet`] with a 16 px icon before its label.
pub fn quiet_icon(
    id: impl Into<SharedString>,
    name: Option<&'static str>,
    label: impl Into<SharedString>,
    h: f32,
) -> Stateful<Div> {
    keyboard(
        div()
            .id(id.into())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .h(px(h))
            .px(px(14.))
            .rounded(px(radius::CONTROL))
            .bg(white(fill::BUTTON))
            .hover(|s| s.bg(white(0.14)))
            .cursor_pointer()
            .font_family(FONT)
            .text_size(px(14.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(white(ink::FULL))
            .children(name.map(|n| icon(n, 16., white(ink::FULL))))
            .child(label.into()),
    )
}

/// A list row: `rounded-[12px] px-3 py-2.5`, white at 6 % under the pointer.
pub fn list_row(id: impl Into<SharedString>, held: bool) -> Stateful<Div> {
    let id = id.into();
    let fill = if held && !hover_is(&id) {
        layer(radius::ROW)()
            .bg(white(fill::ROW_HOVER))
            .into_any_element()
    } else {
        hover_fill(&id, radius::ROW, 0., fill::ROW_HOVER)
    };
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .gap(px(12.))
        .w_full()
        .px(px(12.))
        .py(px(10.))
        .rounded(px(radius::ROW))
        .child(fill);
    keyboard(track_hover(d, id))
}

/// A list row's two lines: the name (14 px medium) and a note (13 px, white at 55 %).
pub fn list_text(name: impl Into<SharedString>, note: impl Into<SharedString>) -> Div {
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(
            text(14., FontWeight::MEDIUM, ink::FULL)
                .line_height(px(21.))
                .truncate()
                .child(name.into()),
        )
        .child(
            text(13., FontWeight::NORMAL, ink::QUIET)
                .line_height(px(19.5))
                .truncate()
                .child(note.into()),
        )
}

/// A field's shell: 44 px, round at 12, white at 7 % (11 % with the focus), 14 px. Red at 12 %
/// while what it holds is refused.
pub fn field(focused: bool, invalid: bool) -> Div {
    let bg: Hsla = if invalid {
        alpha(DANGER_HOVER, 0.12)
    } else {
        white(if focused {
            fill::FIELD_FOCUS
        } else {
            fill::FIELD
        })
    };
    div()
        .relative()
        .flex()
        .items_center()
        .h(px(44.))
        .px(px(16.))
        .overflow_hidden()
        .rounded(px(radius::ROW))
        .bg(bg)
        .font_family(FONT)
        .text_size(px(14.))
}

/// The design's focus ring (`.hzl :focus-visible`: 2 px of the accent's soft shade) over a
/// focused field, inside its edge with the field's corners.
pub fn focus_ring(radius: f32) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded(px(radius))
        .border_2()
        .border_color(accent_soft())
}

/// A switch: 40×24, round; the accent with an `on_accent` knob on the right while on, white at
/// 14 % with a white knob at 70 % on the left while off.
pub fn switch(id: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let id = id.into();
    let look = look();
    let knob = div()
        .absolute()
        .top(px(4.))
        .size(px(16.))
        .rounded_full()
        .bg(if on {
            color(look.on_accent)
        } else {
            white(0.7)
        });
    let knob = knob_slide(&id, on, knob, 4., 16.);
    keyboard(
        div()
            .id(id)
            .relative()
            .flex_none()
            .w(px(40.))
            .h(px(24.))
            .rounded_full()
            .bg(if on {
                color(look.accent)
            } else {
                white(fill::BUTTON_HOVER)
            })
            .cursor_pointer()
            .child(knob),
    )
}

thread_local! {
    /// Each switch's last state, and when it last changed.
    static SWITCHES: std::cell::RefCell<std::collections::HashMap<String, (bool, Option<Instant>)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// When switch `id`'s knob started sliding towards `on`, while it still slides.
fn slide(id: &str, on: bool, now: Instant) -> Option<Instant> {
    SWITCHES.with_borrow_mut(|switches| {
        let seen = switches.entry(id.to_string()).or_insert((on, None));
        if seen.0 != on {
            *seen = (on, Some(now));
        }
        seen.1
            .filter(|since| now.duration_since(*since) < SLIDE.duration())
    })
}

/// A switch's knob at `left` px when off and `left + travel` when on, sliding there when the
/// switch `id` changed in the last 200 ms.
fn knob_slide(id: &str, on: bool, knob: Div, left: f32, travel: f32) -> AnyElement {
    let at = move |p: f32| left + travel * if on { p } else { 1. - p };
    match slide(id, on, Instant::now()) {
        Some(since) => {
            static START: OnceLock<Instant> = OnceLock::new();
            let start = *START.get_or_init(Instant::now);
            let key = since.saturating_duration_since(start).as_micros() as usize;
            knob.with_animation(
                ElementId::named_usize(format!("{id}-knob"), key),
                eased(SLIDE),
                move |d, p| d.left(px(at(p))),
            )
            .into_any_element()
        }
        None => knob.left(px(at(1.))).into_any_element(),
    }
}

/// A segmented control: white at 4 % round at 14, 4 px around 32 px options round at 10; the
/// chosen one white at 14 %, medium.
pub fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    current: T,
    on_pick: impl Fn(T, &mut gpui::Window, &mut App) + Clone + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .gap(px(4.))
        .p(px(4.))
        .rounded(px(radius::LARGE))
        .bg(white(0.04))
        .children(options.iter().map(|&(value, label)| {
            let active = current == value;
            let pick = on_pick.clone();
            let d = div()
                .id(SharedString::from(format!("{id}-{label}")))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(px(32.))
                .px(px(12.))
                .rounded(px(radius::CONTROL))
                .cursor_pointer()
                .font_family(FONT)
                .text_size(px(14.))
                .line_height(px(20.))
                .when(active, |d| {
                    d.bg(white(fill::BUTTON_HOVER))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(white(ink::FULL))
                })
                .when(!active, |d| {
                    d.text_color(white(ink::MUTED))
                        .hover(|s| s.text_color(white(ink::FULL)))
                })
                .child(label)
                .on_click(move |_: &gpui::ClickEvent, window, cx| pick(value, window, cx));
            keyboard(d)
        }))
}

/// A Settings row: the name in 15 px semibold, its note in 13 px on 1.5 at 60 %, the control on
/// the right, 40 px away; 16 px around, no fill.
pub fn setting_row(
    title: impl IntoElement,
    note: Option<AnyElement>,
    control: Option<AnyElement>,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(40.))
        .gap_y(px(12.))
        .px(px(16.))
        .py(px(16.))
        .rounded(px(radius::LARGE))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(240.))
                .gap(px(4.))
                .child(
                    text(15., FontWeight::SEMIBOLD, ink::FULL)
                        .line_height(px(21.))
                        .child(title),
                )
                .children(note.map(|n| {
                    text(13., FontWeight::NORMAL, 0.6)
                        .line_height(px(19.5))
                        .max_w(px(560.))
                        .child(n)
                })),
        )
        .children(control.map(|c| div().flex().flex_none().items_center().gap(px(8.)).child(c)))
}

/// A stacked Settings row: the name and note, the control under them at full width.
pub fn setting_row_stacked(
    title: impl IntoElement,
    note: Option<AnyElement>,
    control: AnyElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .px(px(16.))
        .py(px(16.))
        .rounded(px(radius::LARGE))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    text(15., FontWeight::SEMIBOLD, ink::FULL)
                        .line_height(px(21.))
                        .child(title),
                )
                .children(note.map(|n| {
                    text(13., FontWeight::NORMAL, 0.6)
                        .line_height(px(19.5))
                        .max_w(px(580.))
                        .child(n)
                })),
        )
        .child(div().w_full().child(control))
}

/// A page's head: its title in Bricolage, 46 px at this width, its note under it at 15 px on
/// 1.55, white at 70 %, at most 62 characters wide; 40 px above, 28 below.
pub fn page_head(title: impl Into<SharedString>, note: impl Into<SharedString>) -> Div {
    let note: SharedString = note.into();
    div()
        .flex()
        .flex_col()
        .pt(px(28. - crate::frame::CONTENT_INSET))
        .mb(px(28.))
        .child(
            div()
                .font_family(DISPLAY_FONT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(46.))
                .line_height(px(46.))
                .text_color(white(ink::FULL))
                .child(title.into()),
        )
        .when(!note.is_empty(), |d| {
            d.child(
                text(15., FontWeight::NORMAL, ink::BODY)
                    .mt(px(12.))
                    .max_w(px(615.))
                    .line_height(px(23.25))
                    .child(note),
            )
        })
}

/// A small heading in a card (`h3`): 13 px, medium, white at 70 %.
pub fn card_heading(label: impl Into<SharedString>) -> Div {
    text(13., FontWeight::MEDIUM, ink::BODY)
        .line_height(px(19.5))
        .child(label.into())
}

/// A card's note: 13 px on 1.5, white at 55 %.
pub fn card_note(label: impl Into<SharedString>) -> Div {
    text(13., FontWeight::NORMAL, ink::QUIET)
        .line_height(px(19.5))
        .child(label.into())
}
