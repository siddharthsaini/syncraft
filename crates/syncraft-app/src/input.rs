use gpui::{Context, FocusHandle, KeyDownEvent, Render, SharedString, Window, div, prelude::*, px};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

use crate::theme::Theme;

pub struct TextInput {
    id: usize,
    focus: FocusHandle,
    value: String,
    caret: usize,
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
    }

    fn byte(&self, at: usize) -> usize {
        self.value
            .char_indices()
            .nth(at)
            .map(|(i, _)| i)
            .unwrap_or(self.value.len())
    }

    fn insert(&mut self, text: &str) {
        let room = self.max.saturating_sub(self.value.chars().count());
        let text: String = text
            .chars()
            .filter(|c| !c.is_control())
            .take(room)
            .collect();
        let at = self.byte(self.caret);
        self.value.insert_str(at, &text);
        self.caret += text.chars().count();
    }

    fn backspace(&mut self) {
        if self.caret == 0 {
            return;
        }
        let at = self.byte(self.caret - 1);
        self.value.remove(at);
        self.caret -= 1;
    }

    fn delete(&mut self) {
        let at = self.byte(self.caret);
        if at < self.value.len() {
            self.value.remove(at);
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.global::<Theme>();
        let before: String = self.value.chars().take(self.caret).collect();
        let after: String = self.value.chars().skip(self.caret).collect();
        let empty = self.value.is_empty();
        let focused = self.focus.is_focused(_window);
        let text = if empty {
            div()
                .text_color(theme.faint)
                .child(self.placeholder.clone())
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .text_color(theme.ink)
                .child(before)
                .when(focused, |d| {
                    d.child(div().w(px(1.0)).h(px(16.0)).bg(theme.accent))
                })
                .child(after)
                .into_any_element()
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
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                let command = k.modifiers.control || k.modifiers.platform;
                if command && k.key == "v" {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        this.insert(&text);
                        cx.notify();
                    }
                    return;
                }
                if command && k.key == "a" {
                    return;
                }
                match k.key.as_str() {
                    "backspace" => this.backspace(),
                    "delete" => this.delete(),
                    "left" => this.caret = this.caret.saturating_sub(1),
                    "right" => this.caret = (this.caret + 1).min(this.value.chars().count()),
                    "home" => this.caret = 0,
                    "end" => this.caret = this.value.chars().count(),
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
            .child(text)
    }
}
