//! An opaque, searchable dropdown for glass windows. Component Select uses the
//! transparent root background for its popup, so it cannot cover underlying text.
use crate::{appearance::Palette, command_icons::Symbol};

#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectOption {
    pub label: String,
    pub value: String,
}
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, Subscription,
    Window, div, prelude::*, px, rgb,
};
use gpui_component::{
    Icon, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    popover::Popover,
};

pub struct Changed;
struct Pick(Option<String>);
struct Menu {
    choices: Vec<SelectOption>,
    input: Entity<InputState>,
    highlighted: usize,
    scroll: gpui::ScrollHandle,
    _change: Subscription,
}
impl EventEmitter<Pick> for Menu {}
impl Menu {
    fn new(choices: Vec<SelectOption>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search options…"));
        let change = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.highlighted = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
        });
        Self {
            choices,
            input,
            highlighted: 0,
            scroll: Default::default(),
            _change: change,
        }
    }
    fn matches(&self, cx: &gpui::App) -> Vec<usize> {
        let query = self.input.read(cx).value().trim().to_lowercase();
        self.choices
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.label.to_lowercase().contains(&query) || c.value.to_lowercase().contains(&query)
            })
            .map(|(i, _)| i)
            .collect()
    }
}
impl Render for Menu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let matches = self.matches(cx);
        div()
            .w(px(230.))
            .p(px(4.))
            .rounded_lg()
            .flex()
            .flex_col()
            .bg(rgb(palette.card))
            .text_color(rgb(palette.text))
            .text_size(px(12.))
            .line_height(px(18.))
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let matches = this.matches(cx);
                match event.keystroke.key.as_str() {
                    "escape" => cx.emit(Pick(None)),
                    "up" => {
                        this.highlighted = this.highlighted.saturating_sub(1);
                        this.scroll.scroll_to_item(this.highlighted);
                    }
                    "down" => {
                        this.highlighted =
                            (this.highlighted + 1).min(matches.len().saturating_sub(1));
                        this.scroll.scroll_to_item(this.highlighted);
                    }
                    "enter" => {
                        if let Some(index) = matches.get(this.highlighted) {
                            cx.emit(Pick(Some(this.choices[*index].value.clone())));
                        }
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .p(px(6.))
                    .border_b_1()
                    .border_color(palette.divider())
                    .child(Input::new(&self.input).small().text_size(px(12.))),
            )
            .child(
                div()
                    .id("plugin-select-options")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(matches.is_empty(), |menu| {
                        menu.child(div().p(px(10.)).child("No options found"))
                    })
                    .children(matches.into_iter().enumerate().map(|(position, index)| {
                        let choice = &self.choices[index];
                        let value = choice.value.clone();
                        div()
                            .id(("plugin-select-option", index))
                            .rounded_md()
                            .px(px(10.))
                            .py(px(7.))
                            .cursor_pointer()
                            .bg(rgb(if position == self.highlighted {
                                palette.selected
                            } else {
                                palette.card
                            }))
                            .hover(|row| row.bg(rgb(palette.hover)))
                            .child(choice.label.clone())
                            .on_click(
                                cx.listener(move |_, _, _, cx| cx.emit(Pick(Some(value.clone())))),
                            )
                    })),
            )
    }
}

pub struct GlassSelect {
    choices: Vec<SelectOption>,
    value: String,
    open: bool,
    focus: FocusHandle,
    menu: Entity<Menu>,
    _pick: Subscription,
}
impl EventEmitter<Changed> for GlassSelect {}
impl GlassSelect {
    pub fn new(
        choices: Vec<SelectOption>,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let menu = cx.new(|cx| Menu::new(choices.clone(), window, cx));
        let pick = cx.subscribe_in(&menu, window, |this, _, event: &Pick, window, cx| {
            this.open = false;
            this.focus.focus(window);
            if let Some(value) = &event.0 {
                if this.value != *value {
                    this.value = value.clone();
                    cx.emit(Changed);
                }
            }
            cx.notify();
        });
        Self {
            choices,
            value,
            open: false,
            focus: cx.focus_handle(),
            menu,
            _pick: pick,
        }
    }
    pub fn value(&self) -> &str {
        &self.value
    }
    pub fn is_open(&self) -> bool {
        self.open
    }
}
impl Render for GlassSelect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let menu = self.menu.clone();
        let label = self
            .choices
            .iter()
            .find(|c| c.value == self.value)
            .map(|c| c.label.clone())
            .unwrap_or_else(|| "Select an option".into());
        let focus = self.menu.read(cx).input.read(cx).focus_handle(cx);
        div().w_full().track_focus(&self.focus).child(
            Popover::new("plugin-select-menu")
                .open(self.open)
                .track_focus(&focus)
                .bg(rgb(palette.card))
                .border_color(palette.divider())
                .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                    this.open = *open;
                    if *open {
                        this.menu.update(cx, |menu, cx| {
                            menu.highlighted = 0;
                            menu.input
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        });
                    }
                    cx.notify();
                }))
                .trigger(
                    Button::new("plugin-select-trigger")
                        .small()
                        .ghost()
                        .compact()
                        .h(px(30.))
                        .px(px(10.))
                        .rounded_md()
                        .border_1()
                        .border_color(palette.divider())
                        .bg(palette.surface(palette.inset))
                        .text_size(px(11.))
                        .w_full()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(div().flex_1().min_w_0().truncate().child(label))
                                .child(
                                    Icon::empty().path(Symbol::ChevronDown.path()).size(px(12.)),
                                ),
                        ),
                )
                .content(move |_, _, _| menu.clone()),
        )
    }
}
