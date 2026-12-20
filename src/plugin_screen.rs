use crate::{
    appearance::Palette,
    plugin_form::{PluginForm, Submit},
    plugins::{Cancellation, PluginQuery, Screen},
    search::{ResultAction, SearchResult},
};
use gpui::{
    ClipboardItem, Context, Entity, EventEmitter, FocusHandle, IntoElement, Render, Subscription,
    Task, Window, div, prelude::*, px, rgb,
};
use gpui_component::{
    Disableable, Icon, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    text::{TextView, TextViewStyle},
};

pub struct Back;
struct Page {
    query: PluginQuery,
    screen: Screen,
    results: Vec<SearchResult>,
    form: Option<Entity<PluginForm>>,
    selected: usize,
    _submit: Option<Subscription>,
    _edit: Option<Subscription>,
    composer: Option<Entity<InputState>>,
    _composer_events: Option<Subscription>,
}
pub struct PluginScreen {
    focus: FocusHandle,
    input: Entity<InputState>,
    _input_events: Subscription,
    synced_query: Option<String>,
    pending: Option<(PluginQuery, Screen)>,
    chat_scroll: gpui::ScrollHandle,
    pages: Vec<Page>,
    task: Option<Task<()>>,
    cancel: Option<Cancellation>,
    loading: bool,
    message: Option<String>,
}
impl EventEmitter<Back> for PluginScreen {}
impl PluginScreen {
    pub fn new(
        query: PluginQuery,
        input: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_events = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
            if !this
                .pages
                .last()
                .is_some_and(|p| matches!(p.screen, Screen::Search { .. }))
            {
                return;
            }
            match event {
                InputEvent::Change => {
                    let text = input.read(cx).value().to_string();
                    if this.synced_query.take().as_deref() == Some(text.as_str()) {
                        return;
                    }
                    this.clear_search();
                    if let Some(Page {
                        screen: Screen::Search { query, .. },
                        ..
                    }) = this.pages.last_mut()
                    {
                        *query = text;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { secondary: false } => {
                    if this.pages.last().is_some_and(|p| !p.results.is_empty()) {
                        let index = this.pages.last().unwrap().selected;
                        this.activate(index, window, cx);
                    } else {
                        this.submit_search(window, cx);
                    }
                }
                _ => {}
            }
        });
        let mut screen = Self {
            focus: cx.focus_handle(),
            input,
            _input_events: input_events,
            synced_query: None,
            pending: None,
            chat_scroll: gpui::ScrollHandle::default(),
            pages: Vec::new(),
            task: None,
            cancel: None,
            loading: false,
            message: None,
        };
        screen.focus.focus(window);
        screen.load(query, None, window, cx);
        screen
    }
    fn clear_search(&mut self) {
        self.cancel.take();
        self.task.take();
        self.pending.take();
        self.loading = false;
        self.message = None;
        if let Some(page) = self.pages.last_mut() {
            if let Screen::Search {
                items, markdown, ..
            } = &mut page.screen
            {
                items.clear();
                markdown.clear();
                page.results.clear();
                page.selected = 0;
            }
        }
    }
    fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.pages.last() {
            match &page.screen {
                Screen::Chat { .. } => {
                    if let Some(composer) = &page.composer {
                        composer.update(cx, |input, cx| input.focus(window, cx));
                        return;
                    }
                }
                Screen::Search { .. } => {
                    self.input.update(cx, |input, cx| input.focus(window, cx));
                    return;
                }
                _ => {}
            }
        }
        self.focus.focus(window);
    }
    fn submit_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let Some(page) = self.pages.last() else {
            return;
        };
        let Screen::Chat { action_id, .. } = &page.screen else {
            return;
        };
        let Some(composer) = &page.composer else {
            return;
        };
        let message = composer.read(cx).value().to_string();
        if message.trim().is_empty() {
            return;
        }
        let values = serde_json::from_value(serde_json::json!({"message":message}))
            .expect("chat values are an object");
        let query = page.query.clone();
        let action = action_id.clone();
        self.load(query, Some((action, values)), window, cx);
    }
    fn submit_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let Some(page) = self.pages.last() else {
            return;
        };
        let Screen::Search { action_id, .. } = &page.screen else {
            return;
        };
        let text = self.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.message = Some("Type text in the search bar to translate.".into());
            cx.notify();
            return;
        }
        let mut values = page
            .form
            .as_ref()
            .map(|form| form.read(cx).current_values(cx))
            .unwrap_or_default();
        values.insert("text".into(), serde_json::Value::String(text.clone()));
        let query = page.query.clone().with_query(text);
        let action = action_id.clone();
        self.load(query, Some((action, values)), window, cx);
    }
    fn load(
        &mut self,
        query: PluginQuery,
        submit: Option<(String, serde_json::Map<String, serde_json::Value>)>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pages.len() >= 32 {
            self.message = Some("Go back before opening more plugin pages.".into());
            cx.notify();
            return;
        }
        self.cancel.take();
        self.task.take();
        let cancellation = Cancellation::default();
        let token = cancellation.token();
        self.cancel = Some(cancellation);
        self.loading = true;
        self.message = None;
        self.load_in(query, submit, token, cx);
    }
    fn load_in(
        &mut self,
        query: PluginQuery,
        submit: Option<(String, serde_json::Map<String, serde_json::Value>)>,
        token: std::sync::Arc<std::sync::atomic::AtomicBool>,
        cx: &mut Context<Self>,
    ) {
        let invocation = query.clone();
        let background = cx.background_spawn(async move {
            invocation.screen(
                submit.as_ref().map(|(id, values)| (id.as_str(), values)),
                &token,
            )
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let outcome = background.await;
            let _ = this.update(cx, |this, cx| {
                // Window-dependent page creation is deferred until render.
                this.loading = false;
                match outcome {
                    Ok(screen) => this.pending = Some((query, screen)),
                    Err(error) => this.message = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            self.cancel.take();
            self.task.take();
            self.loading = false;
            if !self.pages.is_empty() {
                cx.notify();
                return;
            }
        }
        if self.pages.len() > 1 {
            let was_chat = self
                .pages
                .last()
                .is_some_and(|p| matches!(p.screen, Screen::Chat { .. }));
            self.pages.pop();
            if was_chat
                && self
                    .pages
                    .last()
                    .is_some_and(|p| matches!(p.screen, Screen::List { .. }))
            {
                let parent = self.pages.pop().unwrap().query;
                self.load(parent, None, window, cx);
                return;
            }
            self.message = None;
            self.focus_page(window, cx);
            cx.notify();
        } else {
            cx.emit(Back);
        }
    }
    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let Some(result) = self.pages.last().and_then(|p| p.results.get(index)) else {
            return;
        };
        match &result.action {
            ResultAction::OpenPluginView(query) => {
                let query = query.clone();
                self.load(query, None, window, cx);
            }
            ResultAction::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                self.message = Some("Copied to clipboard".into());
                cx.notify();
            }
            ResultAction::Run(action) => {
                let action = action.clone();
                self.loading = true;
                let background = cx.background_spawn(async move { action() });
                self.task = Some(cx.spawn(async move |this, cx| {
                    let result = background.await;
                    let _ = this.update(cx, |this, cx| {
                        this.loading = false;
                        this.message = Some(
                            result
                                .map(|_| "Done".into())
                                .unwrap_or_else(|e| e.to_string()),
                        );
                        cx.notify();
                    });
                }));
            }
            _ => {}
        }
    }
}
impl Render for PluginScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        if let Some((mut query, screen)) = self.pending.take() {
            if let Screen::Chat {
                view_id: Some(id), ..
            } = &screen
            {
                query = query.with_view_id(id.clone());
            }
            let results = match &screen {
                Screen::List { items, .. }
                | Screen::Detail { actions: items, .. }
                | Screen::Chat { actions: items, .. }
                | Screen::Search { items, .. } => query.results(items.clone()).unwrap_or_default(),
                _ => Vec::new(),
            };
            let search = matches!(screen, Screen::Search { .. });
            let retained_form = if search
                && self
                    .pages
                    .last()
                    .is_some_and(|p| matches!(p.screen, Screen::Search { .. }))
            {
                self.pages.last().and_then(|p| p.form.clone())
            } else {
                None
            };
            if search
                && self
                    .pages
                    .last()
                    .is_some_and(|p| matches!(p.screen, Screen::Search { .. }))
            {
                self.pages.pop();
            }
            let chat = matches!(screen, Screen::Chat { .. });
            if chat {
                if self
                    .pages
                    .last()
                    .is_some_and(|p| matches!(p.screen, Screen::Chat { .. }))
                {
                    self.pages.pop();
                }
                self.chat_scroll.scroll_to_bottom();
            }
            let form = match &screen {
                Screen::Search {
                    fields,
                    submit_label,
                    query,
                    placeholder,
                    ..
                } => {
                    if self.input.read(cx).value().as_str() != query {
                        self.synced_query = Some(query.clone());
                        self.input
                            .update(cx, |input, cx| input.set_value(query.clone(), window, cx));
                    }
                    self.input.update(cx, |input, cx| {
                        input.set_placeholder(placeholder.clone(), window, cx)
                    });
                    Some(retained_form.unwrap_or_else(|| {
                        cx.new(|cx| {
                            PluginForm::new(
                                fields.clone(),
                                Default::default(),
                                submit_label.clone(),
                                window,
                                cx,
                            )
                            .compact()
                        })
                    }))
                }
                Screen::Form {
                    fields,
                    submit_label,
                    ..
                } => Some(cx.new(|cx| {
                    PluginForm::new(
                        fields.clone(),
                        Default::default(),
                        submit_label.clone(),
                        window,
                        cx,
                    )
                })),
                _ => None,
            };
            let composer = match &screen {
                Screen::Chat { draft, .. } => Some(cx.new(|cx| {
                    InputState::new(window, cx)
                        .default_value(draft.clone())
                        .placeholder("Message…")
                })),
                _ => None,
            };
            let composer_events = composer.as_ref().map(|input| {
                cx.subscribe_in(input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { secondary: false }) {
                        this.submit_chat(window, cx);
                    }
                })
            });
            let subscription = form.as_ref().map(|form| {
                cx.subscribe_in(form, window, |this, _, event: &Submit, window, cx| {
                    if this.loading {
                        return;
                    }
                    if this
                        .pages
                        .last()
                        .is_some_and(|p| matches!(p.screen, Screen::Search { .. }))
                    {
                        this.submit_search(window, cx);
                        return;
                    }
                    if let Some(page) = this.pages.last() {
                        if let Screen::Form { action_id, .. } | Screen::Chat { action_id, .. } =
                            &page.screen
                        {
                            let query = page.query.clone();
                            let id = action_id.clone();
                            this.load(query, Some((id, event.0.clone())), window, cx);
                        }
                    }
                })
            });
            let edit = form.as_ref().map(|form| {
                cx.subscribe_in(
                    form,
                    window,
                    |this, _, _: &crate::plugin_form::Edited, window, cx| {
                        if this
                            .pages
                            .last()
                            .is_some_and(|p| matches!(p.screen, Screen::Search { .. }))
                        {
                            this.clear_search();
                            this.input.update(cx, |input, cx| input.focus(window, cx));
                            cx.notify();
                        }
                    },
                )
            });
            self.pages.push(Page {
                query,
                screen,
                results,
                form,
                selected: 0,
                _submit: subscription,
                _edit: edit,
                composer,
                _composer_events: composer_events,
            });
            self.focus_page(window, cx);
        }
        let page = self.pages.last();
        let chat = page.is_some_and(|page| matches!(page.screen, Screen::Chat { .. }));
        let search = page.is_some_and(|page| matches!(page.screen, Screen::Search { .. }));
        let title = page
            .map(|page| page.screen.title().to_owned())
            .unwrap_or_else(|| "Plugin".into());
        let content = if let Some(page) = page {
            match &page.screen {
                Screen::Chat { messages, .. } => div()
                    .id("plugin-chat-messages")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.chat_scroll)
                    .when(messages.is_empty(), |panel| {
                        panel.child(
                            div()
                                .py(px(28.))
                                .text_size(px(12.))
                                .text_color(rgb(palette.muted))
                                .child("Start a conversation below."),
                        )
                    })
                    .children(messages.iter().enumerate().map(|(index, message)| {
                        let assistant = matches!(message.role, crate::plugins::ChatRole::Assistant);
                        let content = if assistant {
                            markdown(
                                ("chat-message", index),
                                message.content.replace("![", "\\![").replace('<', "&lt;"),
                                window,
                                cx,
                            )
                            .into_any_element()
                        } else {
                            div()
                                .text_size(px(13.))
                                .line_height(px(19.))
                                .whitespace_normal()
                                .child(message.content.clone())
                                .into_any_element()
                        };
                        div()
                            .px(px(8.))
                            .py(px(8.))
                            .mb(px(4.))
                            .rounded(px(7.))
                            .when(!assistant, |message| {
                                message.bg(palette.surface(palette.inset))
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_between()
                                    .items_center()
                                    .min_h(px(20.))
                                    .mb(px(3.))
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(rgb(palette.muted))
                                            .child(if assistant {
                                                page.query.title().to_owned()
                                            } else {
                                                "You".into()
                                            }),
                                    )
                                    .when(assistant, |header| {
                                        let text = message.content.clone();
                                        header.child(
                                            icon_button(
                                                ("copy-chat-reply", index),
                                                crate::command_icons::Symbol::Copy,
                                                "Copy reply",
                                                palette,
                                            )
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(text.clone()),
                                                    );
                                                    this.message =
                                                        Some("Copied to clipboard".into());
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                    }),
                            )
                            .child(content)
                    }))
                    .into_any_element(),
                Screen::List { .. } | Screen::Search { .. } => div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .when(page.results.is_empty(), |panel| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .py(px(18.))
                                .text_size(px(12.))
                                .text_color(rgb(palette.muted))
                                .child(if search {
                                    "Type text above, then press Enter to translate."
                                } else {
                                    "No results"
                                }),
                        )
                    })
                    .children(page.results.iter().enumerate().map(|(index, result)| {
                        div()
                            .id(("plugin-result", index))
                            .min_h(px(44.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(if page.selected == index {
                                gpui::Hsla::from(rgb(palette.selection_border)).opacity(0.2)
                            } else {
                                gpui::transparent_black()
                            })
                            .cursor_pointer()
                            .when(page.selected == index, |row| {
                                row.bg(palette.surface(palette.selected))
                            })
                            .hover(|row| row.bg(palette.surface(palette.hover)))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .child(result.title.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .line_height(px(16.))
                                    .text_color(rgb(palette.muted))
                                    .child(result.subtitle.clone()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate(index, window, cx)
                            }))
                    }))
                    .when_some(
                        match &page.screen {
                            Screen::Search { markdown, .. } if !markdown.is_empty() => {
                                Some(markdown.clone())
                            }
                            _ => None,
                        },
                        |panel, text| {
                            panel.child(markdown("plugin-search-detail", text, window, cx))
                        },
                    )
                    .into_any_element(),
                Screen::Detail { markdown: text, .. } => div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(markdown(
                        ("plugin-markdown", self.pages.len()),
                        text.clone(),
                        window,
                        cx,
                    ))
                    .children(page.results.iter().enumerate().map(|(index, result)| {
                        div()
                            .id(("plugin-detail-action", index))
                            .px(px(8.))
                            .py(px(4.))
                            .text_size(px(11.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .bg(palette.surface(if page.selected == index {
                                palette.selected
                            } else {
                                palette.button
                            }))
                            .child(result.title.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate(index, window, cx)
                            }))
                    }))
                    .into_any_element(),
                Screen::Form { .. } => page.form.clone().unwrap().into_any_element(),
            }
        } else {
            div().into_any_element()
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(palette.surface(palette.background))
            .text_color(rgb(palette.text))
            .text_size(px(13.))
            .line_height(px(19.))
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this
                    .pages
                    .last()
                    .and_then(|page| page.form.as_ref())
                    .is_some_and(|form| form.read(cx).has_open_select(cx))
                {
                    return;
                }
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    window.prevent_default();
                    this.back(window, cx);
                    return;
                }
                if this.loading {
                    return;
                }
                if let Some(page) = this.pages.last_mut() {
                    if matches!(
                        page.screen,
                        Screen::List { .. } | Screen::Detail { .. } | Screen::Search { .. }
                    ) && !page.results.is_empty()
                    {
                        match event.keystroke.key.as_str() {
                            "up" => page.selected = page.selected.saturating_sub(1),
                            "down" => {
                                page.selected = (page.selected + 1).min(page.results.len() - 1)
                            }
                            "enter"
                                if !event.is_held
                                    && !matches!(page.screen, Screen::Search { .. }) =>
                            {
                                let index = page.selected;
                                this.activate(index, window, cx);
                            }
                            _ => return,
                        }
                        cx.stop_propagation();
                        window.prevent_default();
                        cx.notify();
                    }
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .h(px(if search { 62. } else { 46. }))
                    .px(px(18.))
                    .border_b_1()
                    .border_color(palette.divider())
                    .child(
                        icon_button(
                            "plugin-back",
                            crate::command_icons::Symbol::ArrowLeft,
                            "Back · Esc",
                            palette,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.back(window, cx))),
                    )
                    .when(!search, |header| {
                        header.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(title),
                        )
                    })
                    .when(search, |header| {
                        header.child(
                            div().flex_1().min_w_0().child(
                                Input::new(&self.input)
                                    .large()
                                    .appearance(false)
                                    .text_size(px(22.))
                                    .line_height(px(30.)),
                            ),
                        )
                    }),
            )
            .when_some(
                self.pages
                    .last()
                    .filter(|page| matches!(page.screen, Screen::Search { .. }))
                    .and_then(|page| page.form.clone()),
                |panel, form| {
                    panel.child(
                        div()
                            .flex_none()
                            .px(px(24.))
                            .py(px(8.))
                            .border_b_1()
                            .border_color(palette.divider())
                            .child(form),
                    )
                },
            )
            .child(
                div()
                    .id("plugin-content")
                    .flex_1()
                    .min_h_0()
                    .px(px(14.))
                    .py(px(8.))
                    .when(!chat, |panel| panel.overflow_y_scroll())
                    .when(chat, |panel| panel.overflow_hidden())
                    .child(content),
            )
            .when_some(
                self.pages
                    .last()
                    .filter(|page| matches!(page.screen, Screen::Chat { .. })),
                |panel, page| {
                    panel.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .h(px(48.))
                            .px(px(18.))
                            .border_t_1()
                            .border_color(palette.divider())
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(page.composer.as_ref().unwrap())
                                        .small()
                                        .appearance(false)
                                        .text_size(px(14.))
                                        .line_height(px(22.)),
                                ),
                            )
                            .children(
                                page.results
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, result)| {
                                        !matches!(result.action, ResultAction::Copy(_))
                                    })
                                    .map(|(index, result)| {
                                        icon_button(
                                            ("chat-composer-action", index),
                                            crate::command_icons::Symbol::Plus,
                                            result.title.clone(),
                                            palette,
                                        )
                                        .disabled(self.loading)
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.activate(index, window, cx)
                                            }),
                                        )
                                    }),
                            ),
                    )
                },
            )
            .when(!chat || self.loading || self.message.is_some(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(28.))
                        .px(px(22.))
                        .text_size(px(11.))
                        .text_color(rgb(palette.muted))
                        .child(if self.loading {
                            "Loading…".into()
                        } else {
                            self.message.clone().unwrap_or_else(|| {
                                if search {
                                    if self
                                        .pages
                                        .last()
                                        .is_some_and(|page| !page.results.is_empty())
                                    {
                                        "↵ Copy · Esc Back".into()
                                    } else {
                                        "↵ Translate · Esc Back".into()
                                    }
                                } else {
                                    "Esc Back".into()
                                }
                            })
                        }),
                )
            })
    }
}

fn icon_button(
    id: impl Into<gpui::ElementId>,
    symbol: crate::command_icons::Symbol,
    label: impl Into<gpui::SharedString>,
    palette: Palette,
) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .small()
        .w(px(24.))
        .h(px(24.))
        .text_color(rgb(palette.muted))
        .icon(Icon::empty().path(symbol.path()))
        .tooltip(label)
}
fn markdown(
    id: impl Into<gpui::ElementId>,
    text: String,
    window: &mut Window,
    cx: &mut gpui::App,
) -> TextView {
    TextView::markdown(id, text, window, cx)
        .text_size(px(13.))
        .line_height(px(19.))
        .style(
            TextViewStyle::default()
                .paragraph_gap(gpui::rems(0.35))
                .heading_font_size(|level, _| px(if level <= 2 { 15. } else { 13. })),
        )
}
