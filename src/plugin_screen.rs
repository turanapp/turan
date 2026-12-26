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
    item_actions: Vec<Vec<SearchResult>>,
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
    result_scroll: gpui::ScrollHandle,
    pages: Vec<Page>,
    task: Option<Task<()>>,
    cancel: Option<Cancellation>,
    loading: bool,
    message: Option<String>,
    revealed: Option<crate::plugin_security::GrantedSecret>,
    reveal_timer: Option<Task<()>>,
    expiry_timer: Option<Task<()>>,
    security_epoch: u64,
    sensitive: bool,
    root_query: PluginQuery,
    action_menu: Option<Entity<crate::ui::select::GlassSelect>>,
    menu_for: Option<usize>,
    _menu_events: Option<Subscription>,
    auth_id: Option<u64>,
    auth_input: Option<Entity<InputState>>,
    auth_events: Option<Subscription>,
    auth_poll: Option<Task<()>>,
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
        let sensitive = query.is_sensitive();
        let root_query = query.clone();
        let mut screen = Self {
            focus: cx.focus_handle(),
            input,
            _input_events: input_events,
            synced_query: None,
            pending: None,
            chat_scroll: gpui::ScrollHandle::default(),
            result_scroll: gpui::ScrollHandle::default(),
            pages: Vec::new(),
            task: None,
            cancel: None,
            loading: false,
            message: None,
            revealed: None,
            reveal_timer: None,
            expiry_timer: None,
            security_epoch: crate::plugin_security::epoch(),
            sensitive,
            root_query,
            action_menu: None,
            menu_for: None,
            _menu_events: None,
            auth_id: None,
            auth_input: None,
            auth_events: None,
            auth_poll: None,
        };
        if sensitive {
            screen.auth_poll = Some(cx.spawn(async move |this, cx| {
                loop {
                    gpui::Timer::after(std::time::Duration::from_millis(100)).await;
                    if this
                        .update(cx, |this, cx| {
                            if this.auth_id != this.root_query.auth_info().map(|info| info.id) {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        screen.focus.focus(window);
        screen.load(query, None, window, cx);
        screen
    }
    fn submit_auth(&mut self, cx: &mut Context<Self>) {
        if !self.security_valid() {
            return;
        }
        let (Some(id), Some(input)) = (self.auth_id, self.auth_input.as_ref()) else {
            return;
        };
        let code = input.read(cx).value().to_string();
        match self.root_query.answer_auth(id, code) {
            Ok(()) => {
                self.auth_input = None;
                self.auth_events = None;
                self.auth_id = None;
                self.message = Some("Verifying…".into());
            }
            Err(error) => self.message = Some(error),
        }
        cx.notify();
    }
    fn security_valid(&self) -> bool {
        !self.sensitive
            || (self.security_epoch == crate::plugin_security::epoch()
                && !crate::plugin_security::locked())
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
        if self.loading || !self.security_valid() {
            cx.notify();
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
        if self.loading || !self.security_valid() {
            cx.notify();
            return;
        }
        let Some(page) = self.pages.last() else {
            return;
        };
        let Screen::Search { action_id, .. } = &page.screen else {
            return;
        };
        let text = self.input.read(cx).value().to_string();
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
        if query.locks_session() && self.sensitive {
            query.invalidate_session();
            crate::clipboard::clear_secret();
            self.cancel.take();
            self.task.take();
            self.pending = None;
            self.pages.clear();
            self.loading = false;
        }
        if self.pages.len() >= 32 {
            self.message = Some("Go back before opening more plugin pages.".into());
            cx.notify();
            return;
        }
        self.revealed = None;
        self.reveal_timer = None;
        self.action_menu = None;
        self.menu_for = None;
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
        let epoch = self.security_epoch;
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
                if this.sensitive
                    && (epoch != crate::plugin_security::epoch()
                        || crate::plugin_security::locked())
                {
                    cx.notify();
                    return;
                }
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
        self.revealed = None;
        self.reveal_timer = None;
        self.menu_for = None;
        self.action_menu = None;
        if let Some(form) = self.pages.last().and_then(|page| page.form.clone()) {
            form.update(cx, |form, cx| form.clear_secret_inputs(window, cx));
        }
        if self.loading {
            if self.sensitive {
                self.root_query.invalidate_session();
            }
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
        self.activate_result(index, false, window, cx);
    }
    fn activate_result(
        &mut self,
        index: usize,
        secondary: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.security_valid() {
            cx.notify();
            return;
        }
        let Some(result) = self.pages.last().and_then(|p| {
            if secondary {
                p.item_actions
                    .get(p.selected)
                    .and_then(|actions| actions.get(index))
            } else {
                p.results.get(index)
            }
        }) else {
            return;
        };
        if self.loading
            && !matches!(&result.action, ResultAction::OpenPluginView(query) if query.locks_session())
        {
            return;
        }
        match &result.action {
            ResultAction::SecureCopy(action) | ResultAction::RevealSecret(action) => {
                let reveal = matches!(result.action, ResultAction::RevealSecret(_));
                let epoch = self.security_epoch;
                let action = action.clone();
                self.loading = true;
                let background = cx.background_spawn(async move { action() });
                self.task = Some(cx.spawn(async move |this, cx| {
                    let result = background.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.sensitive
                            && (epoch != crate::plugin_security::epoch()
                                || crate::plugin_security::locked())
                        {
                            cx.notify();
                            return;
                        }
                        this.loading = false;
                        this.message = Some(match result {
                            Ok(text) if text.valid() => {
                                if reveal {
                                    let duration =
                                        text.remaining(std::time::Duration::from_secs(15));
                                    this.revealed = Some(text);
                                    this.reveal_timer = Some(cx.spawn(async move |this, cx| {
                                        gpui::Timer::after(duration).await;
                                        let _ = this.update(cx, |this, cx| {
                                            this.revealed = None;
                                            cx.notify();
                                        });
                                    }));
                                    "Password hidden again after 15 seconds".into()
                                } else {
                                    match crate::clipboard::write_secret(&text, cx) {
                                        Ok(()) => "Copied · clears within 30 seconds".into(),
                                        Err(_) => {
                                            "Protected clipboard unavailable. Nothing was copied."
                                                .into()
                                        }
                                    }
                                }
                            }
                            Ok(_) | Err(_) => {
                                this.revealed = None;
                                crate::clipboard::clear_secret();
                                "Unable to copy. Unlock the vault and try again.".into()
                            }
                        });
                        cx.notify();
                    });
                }));
            }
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
                let epoch = self.security_epoch;
                let action = action.clone();
                self.loading = true;
                let background = cx.background_spawn(async move { action() });
                self.task = Some(cx.spawn(async move |this, cx| {
                    let result = background.await;
                    let _ = this.update(cx, |this, cx| {
                        if this.sensitive
                            && (epoch != crate::plugin_security::epoch()
                                || crate::plugin_security::locked())
                        {
                            cx.notify();
                            return;
                        }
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
        if self.sensitive && self.security_epoch != crate::plugin_security::epoch() {
            self.security_epoch = crate::plugin_security::epoch();
            self.cancel.take();
            self.task.take();
            self.pending = None;
            self.pages.clear();
            self.revealed = None;
            self.reveal_timer = None;
            self.expiry_timer = None;
            self.action_menu = None;
            self.menu_for = None;
            self.loading = false;
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.message = Some("Vault locked by a system security event.".into());
            if !crate::plugin_security::locked() {
                self.load(self.root_query.clone(), None, window, cx);
            }
        }
        if let Some((mut query, screen)) = self.pending.take() {
            self.message = None;
            self.result_scroll.set_offset(gpui::point(px(0.), px(0.)));
            self.expiry_timer = None;
            if let Some((at, route)) = screen.expiration() {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let duration = std::time::Duration::from_secs(
                    at.saturating_sub(now)
                        .min(crate::plugin_security::MAX_SESSION_SECONDS),
                );
                let expired_query = query.clone().with_view_id(route.to_owned());
                self.expiry_timer = Some(cx.spawn(async move |this, cx| {
                    gpui::Timer::after(duration).await;
                    let _ = this.update(cx, |this, cx| {
                        expired_query.invalidate_session();
                        crate::clipboard::clear_secret();
                        this.cancel.take();
                        this.task.take();
                        this.pending = None;
                        this.pages.clear();
                        this.revealed = None;
                        this.reveal_timer = None;
                        this.action_menu = None;
                        this.menu_for = None;
                        this.message = None;
                        let cancellation = Cancellation::default();
                        let token = cancellation.token();
                        this.cancel = Some(cancellation);
                        this.loading = true;
                        this.load_in(expired_query, None, token, cx);
                    });
                }));
            }
            if matches!(
                screen,
                Screen::Search {
                    reset_navigation: true,
                    ..
                } | Screen::Form {
                    reset_navigation: true,
                    ..
                } | Screen::Detail {
                    reset_navigation: true,
                    ..
                }
            ) {
                self.pages.clear();
            }
            if let Screen::Chat {
                view_id: Some(id), ..
            } = &screen
            {
                query = query.with_view_id(id.clone());
            }
            let item_actions = query.item_actions(&screen);
            self.menu_for = None;
            self.action_menu = None;
            let results = match &screen {
                Screen::List { items, .. }
                | Screen::Detail { actions: items, .. }
                | Screen::Chat { actions: items, .. }
                | Screen::Search { items, .. } => query.results(items.clone()).unwrap_or_default(),
                _ => Vec::new(),
            };
            let search = matches!(screen, Screen::Search { .. });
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
                    Some({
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
                    })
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
                            let values = event.0.clone();
                            if let Some(form) = page.form.clone() {
                                form.update(cx, |form, cx| form.clear_secret_inputs(window, cx));
                            }
                            this.load(query, Some((id, values)), window, cx);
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
                item_actions,
                form,
                selected: 0,
                _submit: subscription,
                _edit: edit,
                composer,
                _composer_events: composer_events,
            });
            self.focus_page(window, cx);
        }
        if let Some(page) = self.pages.last() {
            if self.menu_for != Some(page.selected) {
                self.menu_for = Some(page.selected);
                self.action_menu = None;
                if let Some(actions) = page
                    .item_actions
                    .get(page.selected)
                    .filter(|a| !a.is_empty())
                {
                    let choices = actions
                        .iter()
                        .enumerate()
                        .map(|(index, action)| crate::ui::select::SelectOption {
                            label: action.title.clone(),
                            value: index.to_string(),
                        })
                        .collect();
                    let menu = cx.new(|cx| {
                        crate::ui::select::GlassSelect::new(choices, String::new(), window, cx)
                            .action_menu("Actions ⌘K")
                    });
                    self._menu_events = Some(cx.subscribe_in(
                        &menu,
                        window,
                        |this, menu, _: &crate::ui::select::Changed, window, cx| {
                            let index = menu.read(cx).value().parse::<usize>().ok();
                            if let Some(index) = index {
                                this.activate_result(index, true, window, cx);
                            }
                            this.menu_for = None;
                            cx.notify();
                        },
                    ));
                    self.action_menu = Some(menu);
                }
            }
        }
        let auth_info = self.root_query.auth_info();
        if self.auth_id != auth_info.map(|info| info.id) {
            self.auth_id = auth_info.map(|info| info.id);
            self.auth_input = None;
            self.auth_events = None;
            if auth_info.is_some() {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("Verification code")
                        .masked(true)
                });
                self.auth_events = Some(cx.subscribe(&input, |this, _, event, cx| {
                    if matches!(event, InputEvent::PressEnter { secondary: false }) {
                        this.submit_auth(cx);
                    }
                }));
                input.update(cx, |input, cx| input.focus(window, cx));
                self.auth_input = Some(input);
            }
        }
        let page = self.pages.last();
        let chat = page.is_some_and(|page| matches!(page.screen, Screen::Chat { .. }));
        let search = page.is_some_and(|page| matches!(page.screen, Screen::Search { .. }));
        let title = page
            .map(|page| page.screen.title().to_owned())
            .unwrap_or_else(|| self.root_query.title().to_owned());
        let content = if let (Some(info), Some(input)) = (auth_info, self.auth_input.as_ref()) {
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .px(px(10.))
                .py(px(20.))
                .child(div().text_size(px(14.)).child(match info.kind {
                    crate::plugin_security::AuthKind::TwoFactor => "Enter your two-step login code",
                    crate::plugin_security::AuthKind::DeviceVerification => {
                        "Enter the verification code sent to your Bitwarden email"
                    }
                }))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.muted))
                        .child("Press Enter to verify · Escape cancels sign-in"),
                )
                .child(
                    div()
                        .capture_action(|_: &gpui_component::input::Copy, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .capture_action(|_: &gpui_component::input::Cut, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .child(Input::new(input).small()),
                )
                .into_any_element()
        } else if let Some(page) = page {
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
                    .id("plugin-result-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.result_scroll)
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
                                    "Enter a search and press Enter."
                                } else {
                                    "No results"
                                }),
                        )
                    })
                    .children(page.results.iter().enumerate().map(|(index, result)| {
                        div()
                            .id(("plugin-result", index))
                            .flex_none()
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
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                Icon::empty()
                                    .path(result.symbol.path())
                                    .size(px(20.))
                                    .text_color(rgb(palette.muted)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .line_height(px(20.))
                                            .truncate()
                                            .child(result.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .line_height(px(16.))
                                            .text_color(rgb(palette.muted))
                                            .truncate()
                                            .child(result.subtitle.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.muted))
                                    .child(result.kind),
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
                Screen::Detail {
                    markdown: text,
                    fields,
                    ..
                } => div()
                    .id("plugin-detail-list")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.result_scroll)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .px(px(10.))
                            .py(px(10.))
                            .when(!text.is_empty(), |panel| {
                                panel.child(markdown(
                                    ("plugin-markdown", self.pages.len()),
                                    text.clone(),
                                    window,
                                    cx,
                                ))
                            })
                            .children(fields.iter().map(|field| {
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(18.))
                                    .child(
                                        div()
                                            .w(px(92.))
                                            .flex_none()
                                            .text_size(px(12.))
                                            .text_color(rgb(palette.muted))
                                            .child(field.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_size(px(13.))
                                            .whitespace_normal()
                                            .child(field.value.clone()),
                                    )
                            })),
                    )
                    .children(page.results.iter().enumerate().map(|(index, result)| {
                        div()
                            .id(("plugin-detail-action", index))
                            .flex_none()
                            .min_h(px(44.))
                            .px(px(10.))
                            .py(px(6.))
                            .flex()
                            .items_center()
                            .text_size(px(14.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .when(page.selected == index, |row| {
                                row.bg(palette.surface(palette.selected))
                            })
                            .hover(|row| row.bg(palette.surface(palette.hover)))
                            .child(result.title.clone())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.activate(index, window, cx)
                            }))
                    }))
                    .into_any_element(),
                Screen::Form { message, .. } => div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .when_some(message.clone(), |panel, message| {
                        panel.child(
                            div()
                                .px(px(8.))
                                .py(px(6.))
                                .text_size(px(12.))
                                .text_color(rgb(palette.muted))
                                .child(message),
                        )
                    })
                    .child(page.form.clone().unwrap())
                    .into_any_element(),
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
                if this.sensitive
                    && event.keystroke.key == "l"
                    && event.keystroke.modifiers.platform
                    && event.keystroke.modifiers.shift
                {
                    this.root_query.invalidate_session();
                    crate::clipboard::clear_secret();
                    this.cancel.take();
                    this.task.take();
                    this.pending = None;
                    this.pages.clear();
                    this.loading = false;
                    this.load(this.root_query.clone(), None, window, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                    return;
                }
                if event.keystroke.key == "k" && event.keystroke.modifiers.platform {
                    if let Some(menu) = this.action_menu.clone() {
                        menu.update(cx, |menu, cx| menu.open_menu(window, cx));
                        cx.stop_propagation();
                        window.prevent_default();
                    }
                    return;
                }
                if this
                    .action_menu
                    .as_ref()
                    .is_some_and(|menu| menu.read(cx).is_open())
                {
                    return;
                }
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
                if event.keystroke.key == "c" && event.keystroke.modifiers.platform {
                    let copy = this
                        .pages
                        .last()
                        .filter(|page| {
                            matches!(page.screen, Screen::List { .. } | Screen::Search { .. })
                        })
                        .and_then(|page| page.item_actions.get(page.selected))
                        .and_then(|actions| {
                            actions.iter().position(|action| {
                                matches!(action.action, ResultAction::SecureCopy(_))
                            })
                        });
                    if let Some(index) = copy {
                        this.activate_result(index, true, window, cx);
                        cx.stop_propagation();
                        window.prevent_default();
                        return;
                    }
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
                                cx.stop_propagation();
                                window.prevent_default();
                                return;
                            }
                            _ => return,
                        }
                        let offset = usize::from(matches!(page.screen, Screen::Detail { .. }));
                        this.result_scroll.scroll_to_item(page.selected + offset);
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
                        header
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.input)
                                        .large()
                                        .appearance(false)
                                        .text_size(px(22.))
                                        .line_height(px(30.)),
                                ),
                            )
                            .when_some(
                                self.pages.last().and_then(|page| page.form.clone()),
                                |header, form| header.child(div().flex_none().child(form)),
                            )
                    }),
            )
            .child(
                div()
                    .id("plugin-content")
                    .flex_1()
                    .min_h_0()
                    .px(px(14.))
                    .py(px(8.))
                    .when(
                        !chat
                            && !self.pages.last().is_some_and(|page| {
                                matches!(
                                    page.screen,
                                    Screen::List { .. }
                                        | Screen::Search { .. }
                                        | Screen::Detail { .. }
                                )
                            }),
                        |panel| panel.overflow_y_scroll(),
                    )
                    .when(
                        chat || self.pages.last().is_some_and(|page| {
                            matches!(
                                page.screen,
                                Screen::List { .. } | Screen::Search { .. } | Screen::Detail { .. }
                            )
                        }),
                        |panel| panel.overflow_hidden(),
                    )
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
            .when_some(
                self.revealed
                    .as_ref()
                    .filter(|secret| secret.valid())
                    .map(|secret| secret.text.0.clone()),
                |panel, secret| {
                    panel.child(
                        div()
                            .px(px(22.))
                            .py(px(8.))
                            .text_size(px(13.))
                            .whitespace_normal()
                            .child(secret),
                    )
                },
            )
            .when(!chat || self.loading || self.message.is_some(), |panel| {
                panel.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .min_h(px(42.))
                        .px(px(22.))
                        .gap(px(12.))
                        .border_t_1()
                        .border_color(palette.divider())
                        .text_size(px(11.))
                        .text_color(rgb(palette.muted))
                        .child(div().flex_1().min_w_0().child(if self.loading {
                            if auth_info.is_some() {
                                "Waiting for verification code…".into()
                            } else {
                                "Loading…".into()
                            }
                        } else {
                            self.message.clone().unwrap_or_else(|| {
                                if search {
                                    if self
                                        .pages
                                        .last()
                                        .is_some_and(|page| !page.results.is_empty())
                                    {
                                        "↵ Open · Esc Back".into()
                                    } else {
                                        "↵ Search · Esc Back".into()
                                    }
                                } else {
                                    "Esc Back".into()
                                }
                            })
                        }))
                        .when_some(self.action_menu.clone(), |row, menu| {
                            row.child(div().w(px(112.)).child(menu))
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

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn navigating_and_dropping_a_vault_view_do_not_clear_the_app_clipboard(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.update(gpui_component::init);
        let observation = crate::clipboard::observe_secret_clears();
        let (_directory, query) =
            crate::plugins::tests::fixture("", serde_json::json!({"items":[]}));
        let (_, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx));
            let screen = cx.new(|cx| PluginScreen::new(query, input, window, cx));
            screen.update(cx, |screen, cx| {
                screen.sensitive = true;
                screen.load(screen.root_query.clone(), None, window, cx);
            });
            drop(screen);
            let select = cx.new(|cx| {
                crate::ui::select::GlassSelect::new(Vec::new(), String::new(), window, cx)
            });
            gpui_component::Root::new(select, window, cx)
        });
        cx.update(|_, _| assert_eq!(observation.count(), 0));
        // Confirm the recorder would catch a clear, without touching a real board.
        crate::clipboard::clear_secret();
        assert_eq!(observation.count(), 1);
    }

    #[gpui::test]
    fn arrow_navigation_keeps_plugin_rows_visible(cx: &mut gpui::TestAppContext) {
        cx.update(gpui_component::init);
        let (_directory, query) =
            crate::plugins::tests::fixture("", serde_json::json!({"items":[]}));
        let mut screen = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let input = cx.new(|cx| InputState::new(window, cx));
            let entity = cx.new(|cx| PluginScreen::new(query, input, window, cx));
            entity.update(cx, |screen, _| {
                screen.cancel.take();
                screen.task.take();
                screen.loading = false;
                let items: Vec<_> = (0..40).map(|i| serde_json::json!({"id":i.to_string(),"title":format!("Login {i}"),"action":{"type":"view","view_id":"vault"}})).collect();
                screen.pending = Some((screen.root_query.clone(), serde_json::from_value(serde_json::json!({"type":"list","title":"Vault","items":items})).unwrap()));
            });
            screen = Some(entity.clone());
            gpui_component::Root::new(entity, window, cx)
        });
        let screen = screen.unwrap();
        for _ in 0..30 {
            cx.simulate_keystrokes("down");
        }
        cx.update(|_, cx| {
            assert_eq!(screen.read(cx).pages.last().unwrap().selected, 30);
            assert!(screen.read(cx).result_scroll.offset().y < px(0.));
        });
        for _ in 0..30 {
            cx.simulate_keystrokes("up");
        }
        cx.update(|_, cx| {
            assert_eq!(screen.read(cx).pages.last().unwrap().selected, 0);
            assert_eq!(screen.read(cx).result_scroll.offset().y, px(0.));
        });
        screen.update_in(cx, |screen, _, cx| {
            let actions: Vec<_> = (0..40).map(|i| serde_json::json!({"id":i.to_string(),"title":format!("Action {i}"),"action":{"type":"view","view_id":"vault"}})).collect();
            screen.pending = Some((screen.root_query.clone(), serde_json::from_value(serde_json::json!({"type":"detail","title":"Login","markdown":"","fields":[{"label":"Username","value":"test-user"},{"label":"Password","value":"••••••••"},{"label":"Website","value":"https://example.com"}],"actions":actions})).unwrap()));
            cx.notify();
        });
        for _ in 0..30 {
            cx.simulate_keystrokes("down");
        }
        cx.update(|_, cx| {
            assert_eq!(screen.read(cx).pages.last().unwrap().selected, 30);
            assert!(screen.read(cx).result_scroll.offset().y < px(0.));
        });
    }
}
