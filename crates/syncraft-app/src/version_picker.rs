//! The Minecraft version section shared by New world and a world's Settings tab.
//!
//! One component renders the snapshot switch, the quick-pick release chips and the exact-version
//! field, and owns the picked value. The parent still owns the release list: it loads versions
//! through `Core`, passes them in with [`VersionPicker::set_options`], and is told when the
//! snapshot switch changes so it can reload the list.

use std::rc::Rc;

use gpui::{
    App, Context, Div, Entity, FontWeight, IntoElement, Render, SharedString, Stateful, Window,
    div, prelude::*, px,
};
use syncraft_core::models::VersionEntry;

use crate::glass::{self as g, fill, ink, radius};
use crate::input::TextInput;

/// Called when the snapshot switch changes; the app reloads the release list.
type SnapshotsCallback = Rc<dyn Fn(bool, &mut Window, &mut App)>;

pub struct VersionPicker {
    /// Namespaces the chip and switch element ids when both forms exist in the app.
    id: &'static str,
    versions: Vec<VersionEntry>,
    include_snapshots: bool,
    /// The chip the user picked, or the current version a parent prefilled. `input` wins while it
    /// has text, which is what lets "type an exact version" override the chips.
    selected: Option<String>,
    input: Entity<TextInput>,
    on_snapshots: SnapshotsCallback,
}

impl VersionPicker {
    pub fn new(
        cx: &mut Context<Self>,
        id: &'static str,
        placeholder: &'static str,
        include_snapshots: bool,
        on_snapshots: SnapshotsCallback,
    ) -> Self {
        Self {
            id,
            versions: Vec::new(),
            include_snapshots,
            selected: None,
            input: cx.new(|cx| TextInput::new(cx, placeholder, "")),
            on_snapshots,
        }
    }

    /// Replace the release list and the switch state. A picker that has never been given a value
    /// starts on the first release, so New world opens with a usable choice.
    pub fn set_options(
        &mut self,
        versions: Vec<VersionEntry>,
        include_snapshots: bool,
        cx: &mut Context<Self>,
    ) {
        if self.selected.is_none() {
            self.selected = versions
                .iter()
                .find(|version| !version.is_snapshot())
                .or_else(|| versions.first())
                .map(|version| version.id.clone());
        }
        self.versions = versions;
        self.include_snapshots = include_snapshots;
        cx.notify();
    }

    /// Show `version` as the current choice and leave the exact-version field free for typing.
    pub fn select(&mut self, version: impl Into<String>, cx: &mut Context<Self>) {
        self.pick(version.into(), cx);
    }

    /// Forget an exact version the user typed, falling back to the selected chip.
    pub fn clear_typed(&mut self, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_value("");
            cx.notify();
        });
        cx.notify();
    }

    /// The version a form should submit: an exact version the user typed, otherwise the chip.
    pub fn value(&self, cx: &App) -> String {
        let typed = self.input.read(cx).value().trim().to_string();
        if typed.is_empty() {
            self.selected.clone().unwrap_or_default()
        } else {
            typed
        }
    }

    fn pick(&mut self, version: String, cx: &mut Context<Self>) {
        self.selected = Some(version);
        self.clear_typed(cx);
    }
}

impl Render for VersionPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.input.read(cx).value().trim().to_string();
        let active = if typed.is_empty() {
            self.selected.clone().unwrap_or_default()
        } else {
            typed
        };

        let mut chips = div().flex().flex_wrap().gap(px(8.));
        for (index, version) in self.versions.iter().take(12).enumerate() {
            let id = version.id.clone();
            chips = chips.child(version_chip(
                (self.id, index),
                version.id.clone(),
                version.id == active,
                cx.listener(move |this, _, _, cx| this.pick(id.clone(), cx)),
            ));
        }

        let on_snapshots = self.on_snapshots.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        g::switch(format!("{}-snapshots", self.id), self.include_snapshots)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.include_snapshots = !this.include_snapshots;
                                on_snapshots(this.include_snapshots, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(g::text(14., FontWeight::NORMAL, ink::BODY).child("Include snapshots")),
            )
            .when(!self.versions.is_empty(), |d| d.child(chips))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .child(div().w(px(180.)).child(self.input.clone()))
                    .child(
                        g::text(13., FontWeight::NORMAL, ink::QUIET)
                            .child("Or type an exact version."),
                    ),
            )
    }
}

/// A quick-pick Minecraft version chip. The selected chip takes the design's 14 % fill and
/// medium type; the others stay quiet.
fn version_chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    g::keyboard(
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(32.))
            .px(px(12.))
            .rounded(px(radius::CONTROL))
            .cursor_pointer()
            .font_family(g::FONT)
            .text_size(px(14.))
            .line_height(px(20.))
            .when(active, |d| {
                d.bg(g::white(fill::BUTTON_HOVER))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(g::white(ink::FULL))
            })
            .when(!active, |d| {
                d.text_color(g::white(ink::MUTED))
                    .hover(|s| s.bg(g::white(0.08)).text_color(g::white(ink::FULL)))
            })
            .on_click(on_click)
            .child(label.into()),
    )
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{Modifiers, Render, TestAppContext, div, point, px};

    use super::*;

    struct Harness {
        picker: Entity<VersionPicker>,
    }

    impl Render for Harness {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.picker.clone())
        }
    }

    fn version(id: &str) -> VersionEntry {
        VersionEntry {
            id: id.into(),
            kind: "release".into(),
            release_time: String::new(),
            url: String::new(),
        }
    }

    /// One component serves both forms: it defaults to the latest release, accepts a programmatic
    /// current version, and reports the snapshot switch to the parent that reloads the list.
    #[gpui::test]
    async fn the_shared_section_owns_the_selection_and_reports_snapshots(cx: &mut TestAppContext) {
        let snapshots = Rc::new(Cell::new(0u32));
        let count = snapshots.clone();
        let picker = cx.new(|cx| {
            VersionPicker::new(
                cx,
                "test-version",
                "e.g. 1.16.5",
                false,
                Rc::new(move |_include, _window, _cx| count.set(count.get() + 1)),
            )
        });
        picker.update(cx, |picker, cx| {
            picker.set_options(vec![version("26.4"), version("26.3")], false, cx)
        });
        assert_eq!(cx.update(|app| picker.read(app).value(app)), "26.4");
        picker.update(cx, |picker, cx| picker.select("26.3", cx));
        assert_eq!(cx.update(|app| picker.read(app).value(app)), "26.3");

        let (_, cx) = cx.add_window_view({
            let picker = picker.clone();
            move |_, _| Harness { picker }
        });
        let size = cx.update(|window, _| window.viewport_size());
        assert!(f32::from(size.width) > 0.);

        // The snapshot switch is the first control in the section, at its top-left.
        cx.simulate_click(point(px(20.), px(12.)), Modifiers::none());
        assert_eq!(
            snapshots.get(),
            1,
            "the snapshot switch must ask the parent to reload"
        );
    }
}
