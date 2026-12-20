use crate::appearance::Palette;
use gpui::{
    Context, FocusHandle, IntoElement, Render, Subscription, Window, div, prelude::*, px, rgb,
};

use crate::{
    shortcuts::{LAUNCHER, Shortcuts, recorded_shortcut},
    window_management::WindowManagement,
};

pub struct ShortcutSettings {
    commands: Vec<(String, String)>,
    selected: usize,
    focus: FocusHandle,
    value: String,
    recording: bool,
    message: Option<(String, bool)>,
    _subscriptions: Vec<Subscription>,
}

impl ShortcutSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut commands = vec![(LAUNCHER.into(), "Show Turan".into())];
        commands.extend(WindowManagement::capture(None).shortcut_commands());
        let current = cx.global::<Shortcuts>().text(LAUNCHER).unwrap_or_default();
        let focus = cx.focus_handle();
        let focused = cx.on_focus(&focus, window, |this, window, cx| {
            if !this.recording {
                this.record(window, cx);
            }
        });
        let blur = cx.on_blur(&focus, window, |this, _, cx| {
            this.recording = false;
            cx.global_mut::<Shortcuts>().resume();
            cx.notify();
        });
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() && this.recording {
                this.recording = false;
                cx.global_mut::<Shortcuts>().resume();
                window.blur();
                cx.notify();
            }
        });
        let release = cx.on_release(|_, cx| cx.global_mut::<Shortcuts>().resume());
        Self {
            commands,
            selected: 0,
            focus,
            value: current,
            recording: false,
            message: None,
            _subscriptions: vec![focused, blur, activation, release],
        }
    }

    fn record(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match cx.global_mut::<Shortcuts>().suspend() {
            Ok(()) => {
                self.recording = true;
                self.message = None;
                self.focus.focus(window);
            }
            Err(error) => self.message = Some((error, false)),
        }
        cx.notify();
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        cx.global_mut::<Shortcuts>().resume();
        self.recording = false;
        window.blur();
        self.selected = index;
        self.message = None;
        let text = cx
            .global::<Shortcuts>()
            .text(&self.commands[index].0)
            .unwrap_or_default();
        self.value = text;
        cx.notify();
    }

    fn save(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.recording = false;
        window.blur();
        cx.global_mut::<Shortcuts>().resume();
        let id = &self.commands[self.selected].0;
        let outcome = cx.global_mut::<Shortcuts>().save(id, value);
        self.message = Some(match outcome {
            Ok(()) => {
                let text = cx.global::<Shortcuts>().text(id);
                let message = if text.is_some() {
                    "Shortcut saved"
                } else {
                    "Shortcut removed"
                };
                self.value = text.unwrap_or_default();
                (message.into(), true)
            }
            Err(message) => (message, false),
        });
        cx.notify();
    }
}

impl Render for ShortcutSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let shortcuts = cx.global::<Shortcuts>();
        let title = self.commands[self.selected].1.clone();
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette.muted))
                    .child("Click the shortcut field and press a key combination. Escape cancels recording."),
            )
            .child(
                div()
                    .id("shortcut-commands")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(palette.divider())
                    .bg(palette.surface(palette.card))
                    .rounded(px(12.))
                    .children(
                        self.commands
                            .iter()
                            .enumerate()
                            .map(|(index, (id, title))| {
                                let label = match shortcuts.text(id) {
                                    Some(text) if !shortcuts.active(id) => {
                                        format!("{text} · inactive")
                                    }
                                    Some(text) => text,
                                    None => "Unassigned".into(),
                                };
                                div()
                                    .id(("shortcut-command", index))
                                    .h(px(29.))
                                    .px(px(10.))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .cursor_pointer()
                                    .when(index == self.selected, |row| {
                                        row.bg(palette.surface(palette.selected))
                                    })
                                    .hover(|row| row.bg(palette.surface(palette.hover)))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.select(index, window, cx)
                                    }))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.))
                                            .child(title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(11.))
                                            .text_color(rgb(palette.muted))
                                            .child(label),
                                    )
                            }),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .id("shortcut-recorder")
                            .track_focus(&self.focus)
                            .px(px(10.)).py(px(6.))
                            .border_1().rounded(px(6.))
                            .border_color(if self.recording { rgb(palette.text).into() } else { palette.divider() })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.record(window, cx)))
                            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                                if !this.recording { return; }
                                cx.stop_propagation();
                                window.prevent_default();
                                if event.is_held { return; }
                                if event.keystroke.key == "escape" {
                                    this.value = cx.global::<Shortcuts>().text(&this.commands[this.selected].0).unwrap_or_default();
                                    this.message = None;
                                    this.recording = false;
                                    cx.global_mut::<Shortcuts>().resume();
                                    window.blur();
                                } else {
                                    match recorded_shortcut(&event.keystroke) {
                                        Ok(value) => {
                                            this.value = value;
                                            this.message = Some(("Shortcut captured. Click Save to apply.".into(), true));
                                        }
                                        Err(error) => this.message = Some((error, false)),
                                    }
                                }
                                cx.notify();
                            }))
                            .child(if self.recording {
                                "Press shortcut…".to_owned()
                            } else if self.value.is_empty() {
                                "Click to record shortcut".to_owned()
                            } else {
                                self.value.clone()
                            })
                            .when(self.recording && !self.value.is_empty(), |field| field.child(format!(" · {}", self.value))),
                    )
                    .child(
                        button(palette, "save-shortcut", "Save").on_click(cx.listener(
                            |this, _, window, cx| {
                                let value = this.value.clone();
                                this.save(value.as_str(), window, cx);
                            },
                        )),
                    )
                    .child(
                        button(
                            palette,
                            "clear-shortcut",
                            if self.selected == 0 {
                                "Reset"
                            } else {
                                "Remove"
                            },
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.save("", window, cx))),
                    ),
            )
            .when_some(self.message.clone(), |panel, (message, success)| {
                panel.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(if success {
                            palette.success
                        } else {
                            palette.error
                        }))
                        .child(message),
                )
            })
    }
}

fn button(palette: Palette, id: &'static str, title: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(11.))
        .py(px(4.))
        .text_size(px(11.))
        .rounded_full()
        .bg(palette.surface(palette.button))
        .cursor_pointer()
        .hover(|button| button.bg(palette.surface(palette.button_hover)))
        .child(title)
}
