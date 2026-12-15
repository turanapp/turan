use crate::appearance::Palette;
use gpui::{Context, Entity, IntoElement, Render, Subscription, Window, div, prelude::*, px, rgb};
use gpui_component::{
    Sizable,
    input::{Input, InputEvent, InputState},
};

use crate::{
    shortcuts::{LAUNCHER, Shortcuts},
    window_management::WindowManagement,
};

pub struct ShortcutSettings {
    commands: Vec<(String, String)>,
    selected: usize,
    input: Entity<InputState>,
    message: Option<(String, bool)>,
    _input_events: Subscription,
}

impl ShortcutSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut commands = vec![(LAUNCHER.into(), "Show Turan".into())];
        commands.extend(WindowManagement::capture(None).shortcut_commands());
        let current = cx.global::<Shortcuts>().text(LAUNCHER).unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let input_events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { secondary: false }) {
                this.save(input.read(cx).value().as_str(), window, cx);
            }
        });
        Self {
            commands,
            selected: 0,
            input,
            message: None,
            _input_events: input_events,
        }
    }

    fn select(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = index;
        self.message = None;
        let text = cx
            .global::<Shortcuts>()
            .text(&self.commands[index].0)
            .unwrap_or_default();
        self.input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn save(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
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
                self.input.update(cx, |input, cx| {
                    input.set_value(text.unwrap_or_default(), window, cx);
                });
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
                    .child("Select a command and enter a shortcut, such as Control+Option+Left."),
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
                            .child(Input::new(&self.input).small().text_size(px(12.))),
                    )
                    .child(
                        button(palette, "save-shortcut", "Save").on_click(cx.listener(
                            |this, _, window, cx| {
                                let value = this.input.read(cx).value();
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
