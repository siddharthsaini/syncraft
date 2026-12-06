use gpui::{
    Animation, AnimationExt, ClipboardItem, Context, FocusHandle, KeyDownEvent, Render,
    SharedString, Window, div, prelude::*, px,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::theme::Theme;

static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

pub struct TextInput {
    id: usize,
    focus: FocusHandle,
    value: String,
    caret: usize,
    anchor: usize,
    placeholder: SharedString,
    max: usize,
}

impl TextInput {
    pub fn new(
        cx: &mut Context<Self>,
        placeholder: impl Into<SharedString>,
        value: impl Into<String>,
    ) -> Self {
        let value = value.into();
        let caret = value.chars().count();
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            focus: cx.focus_handle(),
            value,
            caret,
            anchor: caret,
            placeholder: placeholder.into(),
            max: 512,
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: impl Into<String>) {
        self.value = value.into();
        self.caret = self.value.chars().count();
        self.anchor = self.caret;
    }

    fn len(&self) -> usize {
        self.value.chars().count()
    }

    fn byte(&self, at: usize) -> usize {
        self.value
            .char_indices()
            .nth(at)
            .map(|(i, _)| i)
            .unwrap_or(self.value.len())
    }

    fn range(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    fn selected(&self) -> String {
        let (lo, hi) = self.range();
        self.value.chars().skip(lo).take(hi - lo).collect()
    }

    fn delete_selection(&mut self) -> bool {
        let (lo, hi) = self.range();
        if lo == hi {
            return false;
        }
        self.value.replace_range(self.byte(lo)..self.byte(hi), "");
        self.caret = lo;
        self.anchor = lo;
        true
    }

    fn insert(&mut self, text: &str) {
        self.delete_selection();
        let room = self.max.saturating_sub(self.len());
        let text: String = text
            .chars()
            .filter(|c| !c.is_control())
            .take(room)
            .collect();
        let at = self.byte(self.caret);
        self.value.insert_str(at, &text);
        self.caret += text.chars().count();
        self.anchor = self.caret;
    }

    fn backspace(&mut self) {
        if self.delete_selection() || self.caret == 0 {
            return;
        }
        let at = self.byte(self.caret - 1);
        self.value.remove(at);
        self.caret -= 1;
        self.anchor = self.caret;
    }

    fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        let at = self.byte(self.caret);
        if at < self.value.len() {
            self.value.remove(at);
        }
    }

    fn move_to(&mut self, at: usize, extend: bool) {
        self.caret = at.min(self.len());
        if !extend {
            self.anchor = self.caret;
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let focused = self.focus.is_focused(window);
        let empty = self.value.is_empty();
        let (lo, hi) = self.range();
        let chars: Vec<char> = self.value.chars().collect();
        let before: String = chars[..lo].iter().collect();
        let selected: String = chars[lo..hi].iter().collect();
        let after: String = chars[hi..].iter().collect();

        let caret_at = |at: usize| {
            div()
                .w(px(1.0))
                .h(px(16.0))
                .flex_none()
                .bg(theme.accent)
                .with_animation(
                    gpui::ElementId::Name(format!("caret-{}-{at}", self.id).into()),
                    Animation::new(Duration::from_millis(1000))
                        .repeat_synced()
                        .with_steps(2),
                    |d, t| d.opacity(if t < 0.5 { 1.0 } else { 0.0 }),
                )
        };

        let content: gpui::AnyElement = if empty && !focused {
            div()
                .text_color(theme.faint)
                .child(self.placeholder.clone())
                .into_any_element()
        } else {
            let mut row = div().flex().items_center().text_color(theme.ink);
            if !before.is_empty() {
                row = row.child(before);
            }
            if focused && self.caret == lo {
                row = row.child(caret_at(self.caret));
            }
            if !selected.is_empty() {
                row = row.child(
                    div()
                        .rounded(px(2.0))
                        .bg(theme.accent.opacity(0.28))
                        .text_color(theme.ink)
                        .child(selected),
                );
            }
            if focused && self.caret == hi && self.caret != lo {
                row = row.child(caret_at(self.caret));
            }
            if !after.is_empty() {
                row = row.child(after);
            }
            if empty && focused {
                row = row.child(caret_at(self.caret)).child(
                    div()
                        .text_color(theme.faint)
                        .child(self.placeholder.clone()),
                );
            }
            row.into_any_element()
        };

        div()
            .id(("syncraft-input", self.id))
            .flex()
            .items_center()
            .h(px(40.0))
            .w_full()
            .px(px(13.0))
            .rounded(px(10.0))
            .bg(theme.page_deep)
            .border_1()
            .border_color(if focused {
                theme.accent.opacity(0.8)
            } else {
                theme.border.opacity(0.10)
            })
            .text_size(px(14.0))
            .track_focus(&self.focus)
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                let end = this.len();
                this.move_to(end, false);
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                let command = k.modifiers.control || k.modifiers.platform;
                if command && k.key == "a" {
                    this.anchor = 0;
                    this.caret = this.len();
                    cx.notify();
                    return;
                }
                if command && matches!(k.key.as_str(), "c" | "x") {
                    let selected = this.selected();
                    if !selected.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(selected));
                    }
                    if k.key == "x" {
                        this.delete_selection();
                    }
                    cx.notify();
                    return;
                }
                if command && k.key == "v" {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        this.insert(&text);
                        cx.notify();
                    }
                    return;
                }
                let extend = k.modifiers.shift;
                match k.key.as_str() {
                    "backspace" => this.backspace(),
                    "delete" => this.delete(),
                    "left" => this.move_to(this.caret.saturating_sub(1), extend),
                    "right" => this.move_to((this.caret + 1).min(this.len()), extend),
                    "home" => this.move_to(0, extend),
                    "end" => this.move_to(this.len(), extend),
                    "enter" => {}
                    "tab" | "escape" | "up" | "down" => return,
                    _ => {
                        if let Some(ch) = k.key_char.as_deref()
                            && !ch.is_empty()
                            && !command
                        {
                            this.insert(ch);
                        }
                    }
                }
                cx.notify();
            }))
            .child(content)
    }
}
