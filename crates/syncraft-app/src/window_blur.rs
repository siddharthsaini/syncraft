//! macOS backdrop blur strength. GPUI Fast exposes only an on/off native blur, so this module
//! adjusts the gaussian radius on the effect view it installs.

#[cfg(target_os = "macos")]
pub use macos::set_backdrop_blur_radius;

/// On platforms without a configurable native backdrop, the Blur slider still switches GPUI's
/// blurred window background on and off; there is simply no radius to tune.
#[cfg(not(target_os = "macos"))]
pub fn set_backdrop_blur_radius(_window: &gpui::Window, _blur: u8) -> bool {
    true
}

/// Retries the native apply after each frame until the effect view's backdrop layer exists.
/// `remaining` bounds the wait so a window that never exposes the layer (for example while macOS
/// Reduce Transparency is on) cannot keep scheduling frames forever.
pub fn retry_backdrop_blur_radius(window: &mut gpui::Window, blur: u8, remaining: u8) {
    if remaining == 0 || set_backdrop_blur_radius(window, blur) {
        return;
    }
    window.on_next_frame(move |window, _| {
        retry_backdrop_blur_radius(window, blur, remaining - 1);
    });
}

#[cfg(target_os = "macos")]
mod macos {
    #![allow(unsafe_code)]

    use std::ffi::{CStr, c_char};

    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    /// macOS's stock backdrop is a 30-point gaussian; strength 100 doubles it, so the slider runs
    /// from a sharp window to a clearly heavier blur without turning into an opaque wash.
    const MAX_RADIUS: f64 = 60.;

    /// Sets the gaussian radius of GPUI Fast's blurred window backdrop. `blur` is 0 to 100.
    ///
    /// Returns whether the backdrop layer was found. The visual effect view builds its layer tree
    /// lazily, so the first frames of a window can miss it; callers retry until this returns true.
    pub fn set_backdrop_blur_radius(window: &gpui::Window, blur: u8) -> bool {
        // `gpui::Window::window_handle` returns GPUI's own handle, so ask the trait for the raw one.
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return false;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return false;
        };
        let view = handle.ns_view.as_ptr().cast::<AnyObject>();
        let radius = f64::from(blur.min(100)) / 100. * MAX_RADIUS;
        tracing::debug!(blur, radius, "setting native backdrop blur radius");
        // SAFETY: `ns_view` is GPUI's live NSView for this window, and rendering runs on the main
        // thread. Everything below only reads that window's view tree and writes one number to the
        // backdrop layer GPUI installed for `WindowBackgroundAppearance::Blurred`.
        unsafe { apply(view, radius) }
    }

    unsafe fn apply(view: *mut AnyObject, radius: f64) -> bool {
        unsafe {
            let window: *mut AnyObject = msg_send![view, window];
            if window.is_null() {
                return false;
            }
            let content: *mut AnyObject = msg_send![window, contentView];
            if content.is_null() {
                return false;
            }
            backdrop_in(content).is_some_and(|backdrop| set_radius(backdrop, radius))
        }
    }

    /// The blurred window backdrop is an `NSVisualEffectView` whose private `CABackdropLayer`
    /// carries a `gaussianBlur` filter.
    unsafe fn backdrop_in(view: *mut AnyObject) -> Option<*mut AnyObject> {
        unsafe {
            if is_visual_effect_view(view) {
                let layer: *mut AnyObject = msg_send![view, layer];
                if !layer.is_null()
                    && let Some(backdrop) = backdrop_in_layer(layer)
                {
                    return Some(backdrop);
                }
            }
            let subviews: *mut AnyObject = msg_send![view, subviews];
            if subviews.is_null() {
                return None;
            }
            let count: usize = msg_send![subviews, count];
            for index in 0..count {
                let subview: *mut AnyObject = msg_send![subviews, objectAtIndex: index];
                if subview.is_null() {
                    continue;
                }
                if let Some(backdrop) = backdrop_in(subview) {
                    return Some(backdrop);
                }
            }
            None
        }
    }

    unsafe fn is_visual_effect_view(view: *mut AnyObject) -> bool {
        // SAFETY: the caller passes an object from the window's view tree.
        let mut class = Some(unsafe { (&*view).class() });
        while let Some(current) = class {
            if current.name() == c"NSVisualEffectView" {
                return true;
            }
            class = current.superclass();
        }
        false
    }

    unsafe fn backdrop_in_layer(layer: *mut AnyObject) -> Option<*mut AnyObject> {
        unsafe {
            if has_gaussian_blur(layer) {
                return Some(layer);
            }
            let sublayers: *mut AnyObject = msg_send![layer, sublayers];
            if sublayers.is_null() {
                return None;
            }
            let count: usize = msg_send![sublayers, count];
            for index in 0..count {
                let sublayer: *mut AnyObject = msg_send![sublayers, objectAtIndex: index];
                if sublayer.is_null() {
                    continue;
                }
                if let Some(backdrop) = backdrop_in_layer(sublayer) {
                    return Some(backdrop);
                }
            }
            None
        }
    }

    unsafe fn has_gaussian_blur(layer: *mut AnyObject) -> bool {
        unsafe {
            let filters: *mut AnyObject = msg_send![layer, filters];
            if filters.is_null() {
                return false;
            }
            let count: usize = msg_send![filters, count];
            for index in 0..count {
                let filter: *mut AnyObject = msg_send![filters, objectAtIndex: index];
                if filter.is_null() {
                    continue;
                }
                let name: *mut AnyObject = msg_send![filter, name];
                if name.is_null() {
                    continue;
                }
                let utf8: *const c_char = msg_send![name, UTF8String];
                if !utf8.is_null() && CStr::from_ptr(utf8) == c"gaussianBlur" {
                    return true;
                }
            }
            false
        }
    }

    unsafe fn set_radius(backdrop: *mut AnyObject, radius: f64) -> bool {
        unsafe {
            // CALayer resolves `filters.<name>.<key>` against the named filter in its filters
            // array; this is the same key path AppKit's own `NSVisualEffectView` exposes.
            let Some(number_class) = AnyClass::get(c"NSNumber") else {
                return false;
            };
            let value: *mut AnyObject = msg_send![number_class, numberWithDouble: radius];
            let Some(string_class) = AnyClass::get(c"NSString") else {
                return false;
            };
            let key: *mut AnyObject = msg_send![
                string_class,
                stringWithUTF8String: c"filters.gaussianBlur.inputRadius".as_ptr()
            ];
            if value.is_null() || key.is_null() {
                return false;
            }
            let _: () = msg_send![backdrop, setValue: value, forKeyPath: key];
            let read_back: *mut AnyObject = msg_send![backdrop, valueForKeyPath: key];
            let actual: f64 = if read_back.is_null() {
                f64::NAN
            } else {
                msg_send![read_back, doubleValue]
            };
            let applied = actual.is_finite() && (actual - radius).abs() < 0.5;
            tracing::debug!(radius, actual, applied, "native backdrop blur radius set");
            applied
        }
    }
}
