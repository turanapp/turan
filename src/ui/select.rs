//! A compact glass-themed select with a single, readable popup surface.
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
    selected: Option<String>,
    scroll: gpui::ScrollHandle,
    _change: Subscription,
}
impl EventEmitter<Pick> for Menu {}
impl Menu {
    fn new(choices: Vec<SelectOption>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search options…"));
        let change = cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.highlighted = this.initial_highlight(cx);
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
        });
        Self {
            choices,
            input,
            highlighted: 0,
            selected: None,
            scroll: Default::default(),
            _change: change,
        }
    }
    fn initial_highlight(&self, cx: &gpui::App) -> usize {
        if self.input.read(cx).value().is_empty() {
            self.matches(cx)
                .iter()
                .position(|index| Some(&self.choices[*index].value) == self.selected.as_ref())
                .unwrap_or(0)
        } else {
            0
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
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(230.))
            .p(px(5.))
            .rounded(px(12.))
            .border_1()
            .border_color(gpui::Hsla::from(rgb(palette.selection_border)).opacity(0.22))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::Hsla::from(rgb(palette.border)).opacity(0.24),
                offset: gpui::point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(-4.),
            }])
            .flex()
            .flex_col()
            .bg(rgb(palette.sidebar))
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
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(9.))
                    .py(px(5.))
                    .mb(px(4.))
                    .border_b_1()
                    .border_color(palette.divider())
                    .child(
                        Icon::empty()
                            .path(Symbol::FileSearch.path())
                            .size(px(14.))
                            .text_color(rgb(palette.muted)),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&self.input)
                                .appearance(false)
                                .small()
                                .text_size(px(12.)),
                        ),
                    ),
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
                        let selected = self.selected.as_deref() == Some(choice.value.as_str());
                        div()
                            .id(("plugin-select-option", index))
                            .rounded(px(8.))
                            .min_h(px(32.))
                            .px(px(10.))
                            .py(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .when(position == self.highlighted, |row| {
                                row.bg(palette.surface(palette.selected))
                            })
                            .hover(|row| row.bg(palette.surface(palette.hover)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(choice.label.clone()),
                            )
                            .child(div().w(px(12.)).flex_none().flex().justify_center().when(
                                selected,
                                |indicator| {
                                    indicator.child(
                                        div().size(px(5.)).rounded_full().bg(rgb(palette.accent)),
                                    )
                                },
                            ))
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(Pick(Some(value.clone())));
                            }))
                    })),
            )
    }
}

pub struct GlassSelect {
    choices: Vec<SelectOption>,
    value: String,
    open: bool,
    trigger_label: Option<String>,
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
                if this.trigger_label.is_some() || this.value != *value {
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
            trigger_label: None,
            focus: cx.focus_handle(),
            menu,
            _pick: pick,
        }
    }
    pub fn action_menu(mut self, label: impl Into<String>) -> Self {
        self.trigger_label = Some(label.into());
        self
    }
    pub fn open_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = !self.open;
        if self.open {
            self.menu.update(cx, |menu, cx| {
                menu.selected = if self.trigger_label.is_none() {
                    Some(self.value.clone())
                } else {
                    None
                };
                menu.input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                    input.focus(window, cx);
                });
                menu.highlighted = menu.initial_highlight(cx);
                menu.scroll.scroll_to_item(menu.highlighted);
            });
        }
        cx.notify();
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
        let label = self.trigger_label.clone().unwrap_or_else(|| {
            self.choices
                .iter()
                .find(|c| c.value == self.value)
                .map(|c| c.label.clone())
                .unwrap_or_else(|| "Select an option".into())
        });
        let focus = self.menu.read(cx).input.read(cx).focus_handle(cx);
        div().w_full().track_focus(&self.focus).child(
            Popover::new("plugin-select-menu")
                .appearance(false)
                .open(self.open)
                .track_focus(&focus)
                .on_open_change(cx.listener(|this, open: &bool, window, cx| {
                    this.open = *open;
                    if *open {
                        this.menu.update(cx, |menu, cx| {
                            menu.selected = if this.trigger_label.is_none() {
                                Some(this.value.clone())
                            } else {
                                None
                            };
                            menu.input.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                                input.focus(window, cx);
                            });
                            menu.highlighted = menu.initial_highlight(cx);
                            menu.scroll.scroll_to_item(menu.highlighted);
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
                        .rounded(px(8.))
                        .border_1()
                        .border_color(palette.divider())
                        .bg(palette.surface(if self.open {
                            palette.selected
                        } else {
                            palette.card
                        }))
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
                                    Icon::empty()
                                        .path(Symbol::ChevronDown.path())
                                        .size(px(12.))
                                        .text_color(rgb(palette.muted)),
                                ),
                        ),
                )
                .content(move |_, _, _| menu.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn action_trigger_opens_menu_without_executing_and_enter_picks(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let mut select = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let entity = cx.new(|cx| {
                GlassSelect::new(
                    vec![SelectOption {
                        label: "Copy Password".into(),
                        value: "0".into(),
                    }],
                    String::new(),
                    window,
                    cx,
                )
                .action_menu("Actions ⌘K")
            });
            select = Some(entity.clone());
            gpui_component::Root::new(entity, window, cx)
        });
        let select = select.unwrap();
        cx.simulate_click(gpui::point(px(20.), px(15.)), Default::default());
        cx.update(|_, cx| {
            assert!(select.read(cx).is_open());
            assert_eq!(select.read(cx).value(), "");
        });
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| {
            assert!(!select.read(cx).is_open());
            assert_eq!(select.read(cx).value(), "0");
        });
        select.update_in(cx, |select, window, cx| select.open_menu(window, cx));
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(!select.read(cx).is_open()));
    }
    #[gpui::test]
    fn reopening_select_highlights_its_current_value(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let mut select = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let entity = cx.new(|cx| {
                GlassSelect::new(
                    vec![
                        SelectOption {
                            label: "All Logins".into(),
                            value: "all".into(),
                        },
                        SelectOption {
                            label: "Favorites".into(),
                            value: "favorites".into(),
                        },
                    ],
                    "favorites".into(),
                    window,
                    cx,
                )
            });
            select = Some(entity.clone());
            gpui_component::Root::new(entity, window, cx)
        });
        let select = select.unwrap();
        cx.simulate_click(gpui::point(px(20.), px(15.)), Default::default());
        cx.update(|_, cx| assert_eq!(select.read(cx).menu.read(cx).highlighted, 1));
        cx.simulate_keystrokes("enter");
        cx.update(|_, cx| assert_eq!(select.read(cx).value(), "favorites"));
    }
}
