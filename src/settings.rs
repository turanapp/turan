use crate::appearance::{Appearance, Palette};
use crate::command_icons::Symbol;
use std::time::Duration;

use futures::{FutureExt, select_biased};
use gpui::{
    Context, Entity, IntoElement, Render, SharedString, Subscription, Task, Window, div,
    prelude::*, px, rgb,
};
use gpui_component::{
    ActiveTheme, Disableable, Icon, IndexPath, Sizable,
    button::{Button, ButtonVariants},
    select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState},
    switch::Switch,
};
use objc2_foundation::{NSLocale, NSString};

use crate::{
    currency::Currency,
    library::Kind,
    library_settings::LibrarySettings,
    location::{Located, LocationRequest, Purpose},
    login_item::{self, Status as LoginStatus},
    search::{ResultAction, SearchProvider, SearchResult, title_score},
    shortcut_settings::ShortcutSettings,
};

#[derive(Clone)]
struct CurrencyOption {
    code: String,
    name: SharedString,
}

impl SelectItem for CurrencyOption {
    type Value = String;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &String {
        &self.code
    }
}

type CurrencyOptions = SearchableVec<CurrencyOption>;

fn options(codes: &[String]) -> CurrencyOptions {
    let locale = NSLocale::currentLocale();
    let items: Vec<_> = codes
        .iter()
        .map(|code| {
            let name = locale
                .localizedStringForCurrencyCode(&NSString::from_str(code))
                .map(|name| format!("{code} · {name}"))
                .unwrap_or_else(|| code.clone());
            CurrencyOption {
                code: code.clone(),
                name: name.into(),
            }
        })
        .collect();
    SearchableVec::new(items)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tab {
    General,
    Shortcuts,
    Plugins,
    Library(Kind),
}

impl Tab {
    fn symbol(self) -> Symbol {
        match self {
            Self::General => Symbol::Settings,
            Self::Shortcuts => Symbol::Keyboard,
            Self::Plugins => Symbol::Terminal,
            Self::Library(Kind::Link) => Symbol::Link,
            Self::Library(Kind::Snippet) => Symbol::Snippet,
            Self::Library(Kind::Command) => Symbol::Terminal,
        }
    }
}

pub struct SettingsSearch;

impl SearchProvider for SettingsSearch {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return;
        }
        for (label, alias, tab) in [
            ("Turan Settings", "settings", Tab::General),
            ("Quick Links", "quicklinks", Tab::Library(Kind::Link)),
            ("Snippets", "snippet settings", Tab::Library(Kind::Snippet)),
            ("Commands", "custom commands", Tab::Library(Kind::Command)),
            ("Currency Settings", "default currency", Tab::General),
            ("Shortcuts", "keyboard shortcuts", Tab::Shortcuts),
            ("Plugins", "extensions", Tab::Plugins),
        ] {
            let score = title_score(&label.to_lowercase(), &query).max(title_score(alias, &query));
            if let Some(score) = score {
                results.push(SearchResult {
                    title: label.into(),
                    subtitle: "Open Turan Settings".into(),
                    icon: None,
                    symbol: if label == "Currency Settings" {
                        Symbol::Currency
                    } else {
                        tab.symbol()
                    },
                    kind: "Settings",
                    score,
                    usage_id: None,
                    usage: Default::default(),
                    action: ResultAction::OpenSettings(tab),
                });
            }
        }
    }
}

pub struct Settings {
    focus: gpui::FocusHandle,
    currency: Entity<Currency>,
    shortcuts: Entity<ShortcutSettings>,
    plugins: Entity<crate::plugin_settings::PluginSettings>,
    tab: Tab,
    links: LibrarySettings,
    snippets: LibrarySettings,
    commands: LibrarySettings,
    select: Entity<SelectState<CurrencyOptions>>,
    codes: Vec<String>,
    currency_message: Option<(String, bool)>,
    location_message: Option<(String, bool)>,
    location_task: Option<Task<()>>,
    login_status: LoginStatus,
    login_error: Option<String>,
    _login_activation: Subscription,
    _select_events: Subscription,
    _currency_updates: Subscription,
}

impl Settings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let currency = Currency::entity(cx);
        let initial = currency.read(cx).default_code();
        let codes = currency.read(cx).available_codes();
        let selected = codes
            .iter()
            .position(|code| code == &initial)
            .map(IndexPath::new);
        let select =
            cx.new(|cx| SelectState::new(options(&codes), selected, window, cx).searchable(true));
        let select_events =
            cx.subscribe(&select, |this, _, _: &SelectEvent<CurrencyOptions>, cx| {
                this.location_task.take();
                this.currency_message = None;
                this.location_message = None;
                cx.notify();
            });
        let currency_updates = cx.observe_in(&currency, window, |this, currency, window, cx| {
            let codes = currency.read(cx).available_codes();
            if this.codes == codes {
                return;
            }
            let default_code = currency.read(cx).default_code();
            this.select.update(cx, |select, cx| {
                let selection = select
                    .selected_value()
                    .filter(|code| codes.contains(code))
                    .cloned()
                    .unwrap_or(default_code);
                select.set_items(options(&codes), window, cx);
                select.set_selected_value(&selection, window, cx);
            });
            this.codes = codes;
            cx.notify();
        });
        let shortcuts = cx.new(|cx| ShortcutSettings::new(window, cx));
        let login_activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_login_status(cx);
            }
        });
        Self {
            focus,
            currency,
            shortcuts,
            plugins: cx.new(|cx| crate::plugin_settings::PluginSettings::new(window, cx)),
            tab: Tab::General,
            links: LibrarySettings::new(Kind::Link, window, cx),
            snippets: LibrarySettings::new(Kind::Snippet, window, cx),
            commands: LibrarySettings::new(Kind::Command, window, cx),
            select,
            codes,
            currency_message: None,
            location_message: None,
            location_task: None,
            login_status: login_item::status(),
            login_error: None,
            _login_activation: login_activation,
            _select_events: select_events,
            _currency_updates: currency_updates,
        }
    }

    fn refresh_login_status(&mut self, cx: &mut Context<Self>) {
        let status = login_item::status();
        if status != self.login_status {
            self.login_status = status;
            self.login_error = None;
            cx.notify();
        }
    }

    fn set_launch_at_login(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.login_error = login_item::set_enabled(enabled).err();
        self.login_status = login_item::status();
        if matches!(self.login_status, LoginStatus::NeedsApproval) && enabled {
            self.login_error = None;
        }
        cx.notify();
    }

    pub(crate) fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    pub(crate) fn library_editor(&mut self, kind: Kind) -> &mut LibrarySettings {
        match kind {
            Kind::Link => &mut self.links,
            Kind::Snippet => &mut self.snippets,
            Kind::Command => &mut self.commands,
        }
    }

    fn locate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.location_task.is_some() {
            return;
        }
        let (request, receiver) = match LocationRequest::start(Purpose::Currency, true) {
            Ok(request) => request,
            Err(message) => {
                self.location_message = Some((message.into(), false));
                cx.notify();
                return;
            }
        };
        self.location_message = None;
        self.location_task = Some(cx.spawn_in(window, async move |this, cx| {
            let timer = cx.background_executor().timer(Duration::from_secs(60)).fuse();
            let receiver = receiver.fuse();
            futures::pin_mut!(timer, receiver);
            let result = select_biased! {
                result = receiver => result.unwrap_or(Err("The location request ended.")),
                _ = timer => Err("Location request timed out. Try again or choose a currency manually."),
            };
            drop(request);
            let _ = this.update_in(cx, |this, window, cx| {
                this.location_task.take();
                this.location_message = Some(match result {
                    Ok(Located::Currency(code)) if this.codes.contains(&code) => {
                        this.select.update(cx, |select, cx| select.set_selected_value(&code, window, cx));
                        (format!("Suggested · {code}. Save under Default currency to apply."), true)
                    }
                    Ok(Located::Currency(code)) => (format!("The local currency, {code}, isn't in the available list."), false),
                    Ok(Located::Weather { .. }) => ("Couldn’t identify a currency.".into(), false),
                    Err(message) => (message.into(), false),
                });
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(code) = self.select.read(cx).selected_value().cloned() else {
            return;
        };
        self.location_task.take();
        let result = self.currency.update(cx, |currency, cx| {
            let result = currency.save_default(&code);
            if result.is_ok() {
                cx.notify();
            }
            result
        });
        self.currency_message = Some(match result {
            Ok(code) => (format!("Saved · {code}"), true),
            Err(error) => (error, false),
        });
        cx.notify();
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        div()
            .size_full()
            .relative()
            .flex()
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &crate::CloseSettings, window, cx| {
                cx.global_mut::<crate::Windows>().settings = None;
                window.remove_window();
            }))
            .bg(palette.surface(palette.background))
            .text_color(rgb(palette.text))
            .text_size(px(12.))
            .line_height(px(17.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(176.))
                    .gap(px(3.))
                    .px(px(9.))
                    .pt(px(40.))
                    .pb(px(14.))
                    .bg(palette.surface(palette.sidebar))
                    .border_r_1()
                    .border_color(palette.divider())
                    .children(
                        [
                            ("General", Tab::General),
                            ("Shortcuts", Tab::Shortcuts),
                            ("Plugins", Tab::Plugins),
                            (Kind::Link.title(), Tab::Library(Kind::Link)),
                            (Kind::Snippet.title(), Tab::Library(Kind::Snippet)),
                            (Kind::Command.title(), Tab::Library(Kind::Command)),
                        ]
                        .into_iter()
                        .map(|(label, tab)| {
                            let selected = self.tab == tab;
                            div()
                                .id(label)
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .min_h(px(30.))
                                .py(px(5.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .text_color(rgb(if selected {
                                    palette.text
                                } else {
                                    palette.muted
                                }))
                                .when(selected, |item| {
                                    item.bg(palette.surface(palette.selected))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                })
                                .when(!selected, |item| {
                                    item.hover(|item| item.bg(palette.surface(palette.hover)))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
                                .child(tab.symbol().glyph(14., cx.theme().is_dark()))
                                .child(div().min_w_0().whitespace_normal().child(label))
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .p(px(16.))
                    .pt(px(40.))
                    .child(match self.tab {
                        Tab::General => self.general(cx).into_any_element(),
                        Tab::Shortcuts => self.shortcuts.clone().into_any_element(),
                        Tab::Plugins => self.plugins.clone().into_any_element(),
                        Tab::Library(Kind::Link) => self.links.render(cx).into_any_element(),
                        Tab::Library(Kind::Snippet) => self.snippets.render(cx).into_any_element(),
                        Tab::Library(Kind::Command) => self.commands.render(cx).into_any_element(),
                    }),
            )
            .child(
                // Keep the standard window controls in the glass surface and
                // reserve an empty strip for dragging, without a second bar.
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .h(px(32.))
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    }),
            )
    }
}

pub(crate) fn settings_card(palette: Palette) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .flex_none()
        .whitespace_normal()
        .flex()
        .flex_col()
        .gap(px(8.))
        .rounded(px(12.))
        .border_1()
        .border_color(palette.divider())
        .bg(palette.surface(palette.card))
        .p(px(12.))
}

impl Settings {
    fn launch_at_login(&self, cx: &mut Context<Self>) -> gpui::Div {
        let palette = Palette::current(cx);
        let enabled = matches!(
            self.login_status,
            LoginStatus::On | LoginStatus::NeedsApproval
        );
        let description = match self.login_status {
            LoginStatus::NeedsApproval => "Allow Turan in macOS Login Items to finish setup.",
            LoginStatus::Unavailable(reason) => reason,
            _ => "Start Turan in the menu bar when you log in.",
        };
        settings_card(palette)
            .gap(px(5.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Launch at Login"),
                    )
                    .child(
                        Switch::new("launch-at-login")
                            .small()
                            .checked(enabled)
                            .disabled(matches!(self.login_status, LoginStatus::Unavailable(_)))
                            .on_click(cx.listener(|this, enabled: &bool, _, cx| {
                                this.set_launch_at_login(*enabled, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(palette.muted))
                    .child(description),
            )
            .when(self.login_status == LoginStatus::NeedsApproval, |section| {
                section.child(
                    div()
                        .id("open-login-items")
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(rgb(palette.accent))
                        .on_click(|_, _, _| login_item::open_system_settings())
                        .child("Open Login Items"),
                )
            })
            .when_some(self.login_error.clone(), |section, error| {
                section.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(palette.error))
                        .child(error),
                )
            })
    }

    fn appearance(&self, cx: &Context<Self>) -> gpui::Div {
        let selected = *cx.global::<Appearance>();
        settings_card(Palette::current(cx))
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Appearance"),
            )
            .child(
                div().flex().gap(px(4.)).children(
                    [Appearance::System, Appearance::Dark, Appearance::Light]
                        .into_iter()
                        .map(|appearance| {
                            let button = Button::new(("appearance", appearance as usize))
                                .small()
                                .label(appearance.label())
                                .on_click(move |_, _, cx| appearance.select(cx));
                            if appearance == selected {
                                button.primary()
                            } else {
                                button.outline()
                            }
                        }),
                ),
            )
    }

    fn general(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        div()
            .id("general-settings")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .gap(px(10.))
            .child(self.appearance(cx))
            .child(self.launch_at_login(cx))
            .child(
                settings_card(palette)
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Default currency"))
                    .child(div().min_w_0().text_size(px(11.)).text_color(rgb(palette.muted))
                        .child("Used when a conversion has no target, such as 3 USD."))
                    .child(div().flex().items_center().gap(px(8.))
                        .child(div().flex_1().min_w_0().h(px(29.))
                            .child(Select::new(&self.select).small()
                                .icon(Icon::empty().path(Symbol::ChevronDown.path()))
                                .placeholder("Select currency").search_placeholder("Search by name or code")))
                        .child(Button::new("save-settings").primary().small().label("Save")
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx)))))
                    .when_some(self.currency_message.clone(), |panel, message| settings_message(palette, panel, message)),
            )
            .child(
                settings_card(palette)
                    .items_start()
                    .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child("Location"))
                    .child(div().w_full().min_w_0().text_size(px(11.)).text_color(rgb(palette.muted))
                        .child("Use your approximate location to suggest a currency for your region."))
                    .child(Button::new("use-current-location").ghost().small().disabled(self.location_task.is_some())
                        .label(if self.location_task.is_some() { "Finding location…" } else { "Use Current Location" })
                        .on_click(cx.listener(|this, _, window, cx| this.locate(window, cx))))
                    .when_some(self.location_message.clone(), |panel, message| settings_message(palette, panel, message)),
            )
    }
}

fn settings_message(
    palette: Palette,
    panel: gpui::Div,
    (message, success): (String, bool),
) -> gpui::Div {
    panel.child(
        div()
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .text_size(px(11.))
            .text_color(rgb(if success {
                palette.success
            } else {
                palette.error
            }))
            .child(message),
    )
}
