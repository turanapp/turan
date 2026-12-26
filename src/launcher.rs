use crate::appearance::Palette;
use chrono::{Datelike, Local, NaiveDate};
use std::{sync::Arc, time::Duration};

use futures::{FutureExt, StreamExt, select_biased};
use gpui::{
    App, ClipboardItem, Context, Div, Entity, FocusHandle, IntoElement, KeyBinding, ObjectFit,
    PromptLevel, Render, ScrollHandle, SharedString, Subscription, Task, Window, div, img, point,
    prelude::*, px, rgb,
};
use gpui_component::{
    ActiveTheme, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    popover::Popover,
};

use crate::{
    applications::Applications,
    calculator::Calculator,
    calendar::{self, CalendarCommand, CalendarEvent, EventDetails, MonthCalendar},
    clipboard::{
        ClipboardCommand, ClipboardHistory, ClipboardSearch, HISTORY_TITLE, image_preview,
    },
    currency::{self, Currency},
    emoji::{self, EmojiCommand, EmojiUsage},
    file_search::{self, FileSearch},
    force_quit::{self, ForceQuitCommand, RunningApp},
    library::{Entry, Kind as LibraryKind, Library},
    location::{Access, Located, LocationRequest, Purpose},
    notes::{self, Notes, NotesCommand},
    performance::{self, Capacity, PerformanceCommand, Sample},
    performance_apps::{self, ApplicationSample, Rankings},
    search::{ResultAction, SearchProvider, SearchResult},
    shutdown::{self, ShutdownSchedule, ShutdownSearch},
    system_actions::SystemActions,
    weather::{self, Place, Query as WeatherQuery, Status as WeatherStatus, Weather},
    window_management::{WindowManagement, center_launcher},
};

gpui::actions!(
    turan,
    [
        PreviousResult,
        NextResult,
        CloseLauncher,
        ClearLibraryKeyword,
        CompleteCommandPath,
        CopyPreviewEntry,
        SaveNote,
        CopyFilePath,
        CalendarLeft,
        CalendarRight,
        CalendarUp,
        CalendarDown,
        CalendarPreviousMonth,
        CalendarNextMonth,
        CalendarToday,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let context = Some("Turan > Input");
    cx.bind_keys([
        KeyBinding::new("up", PreviousResult, context),
        KeyBinding::new("down", NextResult, context),
        KeyBinding::new("escape", CloseLauncher, context),
        KeyBinding::new("escape", CloseLauncher, Some("NoteEditor > Input")),
        KeyBinding::new("cmd-s", SaveNote, Some("NoteEditor > Input")),
        KeyBinding::new(
            "enter",
            CopyPreviewEntry,
            Some("Turan > TextPreview > Input"),
        ),
        KeyBinding::new("escape", CloseLauncher, Some("Turan > TextPreview > Input")),
        KeyBinding::new(
            "backspace",
            ClearLibraryKeyword,
            Some("Turan > LibraryKeywordEmpty > Input"),
        ),
        KeyBinding::new(
            "tab",
            CompleteCommandPath,
            Some("Turan > CommandPath > Input"),
        ),
        KeyBinding::new(
            "backspace",
            ClearLibraryKeyword,
            Some("Turan > CommandPath > Input"),
        ),
        KeyBinding::new("cmd-shift-c", CopyFilePath, context),
        KeyBinding::new("escape", CloseLauncher, Some("CalendarMonth")),
        KeyBinding::new("escape", CloseLauncher, Some("SystemPerformance")),
        KeyBinding::new("left", CalendarLeft, Some("CalendarMonth")),
        KeyBinding::new("right", CalendarRight, Some("CalendarMonth")),
        KeyBinding::new("up", CalendarUp, Some("CalendarMonth")),
        KeyBinding::new("down", CalendarDown, Some("CalendarMonth")),
        KeyBinding::new("pageup", CalendarPreviousMonth, Some("CalendarMonth")),
        KeyBinding::new("pagedown", CalendarNextMonth, Some("CalendarMonth")),
        KeyBinding::new("home", CalendarToday, Some("CalendarMonth")),
    ]);
}

const PAGE_SIZE: usize = 20;
const SEARCH_PLACEHOLDER: &str = "Search apps or calculate…";
const HISTORY_PLACEHOLDER: &str = "Search clipboard history…";
const CITY_PLACEHOLDER: &str = "Search for a city…";

enum WeatherMode {
    Current,
    CitySearch,
    CityForecast(Place),
}

struct WeatherView {
    back_query: SharedString,
    mode: WeatherMode,
    places: Vec<Place>,
    notice: &'static str,
}

struct CalendarView {
    back_query: SharedString,
    events: Vec<CalendarEvent>,
    notice: &'static str,
}

struct MonthView {
    back_query: SharedString,
    calendar: MonthCalendar,
    events: Vec<CalendarEvent>,
    status: MonthStatus,
}

enum MonthStatus {
    NeedsAccess,
    RequestingAccess,
    Loading,
    Ready,
    Failed(&'static str),
}

struct PerformanceView {
    back_query: SharedString,
    sample: Option<Sample>,
    cpu_usage: Option<f64>,
    apps: Rankings,
    apps_cpu_ready: bool,
}

struct NotesView {
    back_query: SharedString,
    store: Result<Notes, String>,
    editor: Option<NoteEditor>,
}

struct NoteEditor {
    delete_pending: bool,
    id: Option<i64>,
    back_query: SharedString,
    input: Entity<InputState>,
    error: Option<String>,
}

pub struct Launcher {
    providers: Vec<Box<dyn SearchProvider>>,
    plugins: crate::plugins::PluginSearch,
    plugin_view: Option<Entity<crate::plugin_screen::PluginScreen>>,
    plugin_back: Option<SharedString>,
    plugin_view_events: Option<Subscription>,
    plugin_task: Option<Task<()>>,
    plugin_cancel: Option<crate::plugins::Cancellation>,
    _plugin_updates: Subscription,
    library_keyword: Option<(LibraryKind, String)>,
    notes_view: Option<NotesView>,
    command_path_task: Option<Task<()>>,
    file_back: Option<SharedString>,
    shutdown_back: Option<SharedString>,
    shutdown_search: ShutdownSearch,
    _shutdown_updates: Subscription,
    emoji_back: Option<SharedString>,
    emoji_usage: Option<EmojiUsage>,
    file_task: Option<Task<()>>,
    file_notice: String,
    _library_updates: Subscription,
    applications: Applications,
    input: Entity<InputState>,
    clipboard: ClipboardSearch,
    weather: Weather,
    weather_task: Option<Task<()>>,
    weather_view: Option<WeatherView>,
    previous_query: Option<SharedString>,
    calendar_view: Option<CalendarView>,
    month_view: Option<MonthView>,
    performance_view: Option<PerformanceView>,
    performance_task: Option<Task<()>>,
    month_task: Option<Task<()>>,
    month_permission_task: Option<Task<()>>,
    detail_focus: FocusHandle,
    calendar_task: Option<Task<()>>,
    force_quit_back: Option<SharedString>,
    force_quit_confirmation: Option<RunningApp>,
    enter_key: force_quit::EnterKey,
    force_quit_task: Option<Task<()>>,
    force_quit_status: Option<String>,
    results: Vec<SearchResult>,
    selected: usize,
    scroll: ScrollHandle,
    preview_scroll: ScrollHandle,
    text_preview: Entity<InputState>,
    launch_error: Option<String>,
    launching: bool,
    copied: bool,
    _input_subscription: Subscription,
    _clipboard_subscription: Subscription,
    _currency_subscription: Subscription,
    _calendar_activation: Subscription,
    _outside_click_task: Option<Task<()>>,
}

impl Launcher {
    pub fn new(
        applications: Applications,
        windows: WindowManagement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let outside_click_task = match crate::window_management::observe_outside_clicks(window) {
            Ok((monitor, mut clicks)) => Some(cx.spawn_in(window, async move |this, cx| {
                let _monitor = monitor;
                if clicks.next().await.is_some() {
                    let _ = this.update_in(cx, |_, window, cx| {
                        cx.global_mut::<crate::Windows>().launcher = None;
                        window.remove_window();
                    });
                }
            })),
            Err(error) => {
                eprintln!("Couldn't monitor launcher dismissal: {error}");
                None
            }
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(SEARCH_PLACEHOLDER));
        let input_subscription =
            cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if this.plugin_view.is_some() {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        let query = input.read(cx).value();
                        if this.enter_library_keyword(query.as_str(), window, cx) {
                            return;
                        }
                        this.change_weather_query(query.as_str(), window, cx);
                        this.reset_results(query.as_str(), cx);
                    }
                    InputEvent::PressEnter { secondary: false } => this.press_enter(window, cx),
                    InputEvent::PressEnter { secondary: true } if this.file_back.is_some() => {
                        if let Some(SearchResult {
                            action: ResultAction::File(path),
                            ..
                        }) = this.results.get(this.selected)
                        {
                            let path = path.clone();
                            this.run_action(
                                "file".into(),
                                false,
                                Arc::new(move || crate::applications::open_target(&path, true)),
                                window,
                                cx,
                            );
                        }
                    }
                    _ => {}
                }
            });
        input.update(cx, |input, cx| input.focus(window, cx));

        let history = ClipboardHistory::entity(cx);
        let clipboard_subscription = cx.observe_in(&history, window, |this, _, _, cx| {
            let query = this.input.read(cx).value();
            if this.previous_query.is_some() {
                let results = this.clipboard.results(query.as_str());
                let selected = this
                    .results
                    .get(this.selected)
                    .and_then(|previous| {
                        results
                            .iter()
                            .position(|result| match (&previous.action, &result.action) {
                                (ResultAction::Copy(before), ResultAction::Copy(after)) => {
                                    before == after
                                }
                                (
                                    ResultAction::CopyImage(before),
                                    ResultAction::CopyImage(after),
                                ) => before == after,
                                _ => false,
                            })
                    })
                    .unwrap_or(0);
                this.results = results;
                if selected != this.selected {
                    this.select_result(selected, cx);
                } else {
                    cx.notify();
                }
            }
        });
        let currency = Currency::entity(cx);
        let currency_subscription = cx.observe_in(&currency, window, |this, _, _, cx| {
            let query = this.input.read(cx).value();
            if this.previous_query.is_none()
                && this.weather_view.is_none()
                && this.calendar_view.is_none()
                && this.month_view.is_none()
                && this.performance_view.is_none()
                && this.file_back.is_none()
                && this.notes_view.is_none()
                && this.shutdown_back.is_none()
                && this.emoji_back.is_none()
                && this.force_quit_back.is_none()
                && currency::is_query(query.as_str())
            {
                this.reset_results(query.as_str(), cx);
            }
        });
        let weather = cx.global::<Weather>().clone();
        let library = Library::entity(cx);
        let library_updates = cx.observe_in(&library, window, |this, _, _, cx| {
            if this.previous_query.is_none()
                && this.force_quit_back.is_none()
                && this.calendar_view.is_none()
                && this.month_view.is_none()
                && this.performance_view.is_none()
                && this.weather_view.is_none()
                && this.file_back.is_none()
                && this.notes_view.is_none()
                && this.shutdown_back.is_none()
                && this.emoji_back.is_none()
            {
                let query = this.input.read(cx).value();
                this.reset_results(query.as_str(), cx);
            }
        });
        let shutdown = ShutdownSchedule::entity(cx);
        let shutdown_search = shutdown.read(cx).provider();
        let shutdown_updates = cx.observe_in(&shutdown, window, |this, _, _, cx| {
            if this.shutdown_back.is_some()
                || (this.previous_query.is_none()
                    && this.force_quit_back.is_none()
                    && this.calendar_view.is_none()
                    && this.month_view.is_none()
                    && this.performance_view.is_none()
                    && this.weather_view.is_none()
                    && this.library_keyword.is_none()
                    && this.file_back.is_none()
                    && this.notes_view.is_none()
                    && this.emoji_back.is_none())
            {
                let query = this.input.read(cx).value();
                this.reset_results(query.as_str(), cx);
            }
        });
        let plugin_service = crate::plugins::Plugins::entity(cx);
        let plugins = plugin_service.read(cx).provider();
        let plugin_updates = cx.observe_in(&plugin_service, window, |this, _, window, cx| {
            if this.plugin_view.take().is_some() {
                this.plugin_view_events.take();
                if let Some(query) = this.plugin_back.take() {
                    this.set_query(query, SEARCH_PLACEHOLDER, window, cx);
                }
            }
            if this.main_search_active() {
                let query = this.input.read(cx).value();
                this.reset_results(query.as_str(), cx);
            }
        });
        let providers: Vec<Box<dyn SearchProvider>> = vec![
            Box::new(plugins.clone()),
            Box::new(library.read(cx).provider()),
            Box::new(crate::settings::SettingsSearch),
            Box::new(SystemActions),
            Box::new(shutdown_search.clone()),
            Box::new(FileSearch),
            Box::new(EmojiCommand),
            Box::new(NotesCommand),
            Box::new(PerformanceCommand),
            Box::new(applications.clone()),
            Box::new(Calculator),
            Box::new(currency.read(cx).provider()),
            Box::new(ClipboardCommand),
            Box::new(CalendarCommand),
            Box::new(ForceQuitCommand),
            Box::new(windows),
            Box::new(weather.clone()),
        ];
        let icon_catalog = applications.clone();
        let icons = cx.background_spawn(async move { icon_catalog.load_icons() });
        cx.spawn_in(window, async move |this, cx| {
            icons.await;
            let _ = this.update_in(cx, |this, _, cx| {
                if this.previous_query.is_none()
                    && this.weather_view.is_none()
                    && this.calendar_view.is_none()
                    && this.month_view.is_none()
                    && this.performance_view.is_none()
                    && this.library_keyword.is_none()
                    && this.file_back.is_none()
                    && this.notes_view.is_none()
                    && this.shutdown_back.is_none()
                    && this.emoji_back.is_none()
                    && this.force_quit_back.is_none()
                {
                    let query = this.input.read(cx).value();
                    this.reset_results(query.as_str(), cx);
                    cx.notify();
                }
            });
        })
        .detach();
        let calendar_activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && this
                    .month_view
                    .as_ref()
                    .is_some_and(|view| !matches!(view.status, MonthStatus::RequestingAccess))
            {
                this.load_month_events(window, cx);
            }
        });
        let results = applications.search_commands(&providers, "");
        Self {
            providers,
            plugins,
            plugin_view: None,
            plugin_back: None,
            plugin_view_events: None,
            plugin_task: None,
            plugin_cancel: None,
            _plugin_updates: plugin_updates,
            library_keyword: None,
            notes_view: None,
            command_path_task: None,
            file_back: None,
            shutdown_back: None,
            shutdown_search,
            _shutdown_updates: shutdown_updates,
            emoji_back: None,
            emoji_usage: None,
            file_task: None,
            file_notice: String::new(),
            _library_updates: library_updates,
            applications,
            input,
            clipboard: history.read(cx).provider(),
            weather,
            weather_task: None,
            weather_view: None,
            previous_query: None,
            calendar_view: None,
            month_view: None,
            performance_view: None,
            performance_task: None,
            month_task: None,
            month_permission_task: None,
            detail_focus: cx.focus_handle(),
            calendar_task: None,
            force_quit_back: None,
            force_quit_confirmation: None,
            enter_key: force_quit::EnterKey::default(),
            force_quit_task: None,
            force_quit_status: None,
            results,
            selected: 0,
            scroll: ScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
            text_preview: cx.new(|cx| InputState::new(window, cx).multi_line(true)),
            launch_error: None,
            launching: false,
            copied: false,
            _input_subscription: input_subscription,
            _outside_click_task: outside_click_task,
            _clipboard_subscription: clipboard_subscription,
            _currency_subscription: currency_subscription,
            _calendar_activation: calendar_activation,
        }
    }

    fn change_weather_query(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.weather_task.take();
        if self.previous_query.is_some()
            || self.calendar_view.is_some()
            || self.force_quit_back.is_some()
        {
            return;
        }
        if let Some(view) = &mut self.weather_view {
            view.mode = WeatherMode::CitySearch;
            self.search_cities(text, window, cx);
        } else if let Some(query @ WeatherQuery::City(_)) = weather::parse(text) {
            self.load_weather(query, None, window, cx);
        }
    }

    fn search_cities(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.weather_view else {
            return;
        };
        view.places.clear();
        let city = text.trim().to_owned();
        if city.chars().count() < 2 || city.len() > 120 {
            view.notice = "Enter a city name";
            return;
        }
        view.notice = "Searching cities…";
        let language = objc2_foundation::NSLocale::currentLocale()
            .languageCode()
            .to_string();
        self.weather_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let places = cx
                .background_executor()
                .spawn(async move { weather::find_places(&city, &language) })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                let Some(view) = &mut this.weather_view else {
                    return;
                };
                match places {
                    Ok(places) => {
                        view.places = places;
                        view.notice = "No matching cities";
                    }
                    Err(message) => view.notice = message,
                }
                let text = this.input.read(cx).value();
                this.reset_results(text.as_str(), cx);
            });
        }));
    }

    fn open_weather(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.weather_task.take();
        self.weather_view = Some(WeatherView {
            back_query: self.input.read(cx).value(),
            mode: WeatherMode::CitySearch,
            places: Vec::new(),
            notice: "Enter a city name",
        });
        self.set_query("".into(), CITY_PLACEHOLDER, window, cx);
    }

    fn use_current_weather_location(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.weather_view else {
            return;
        };
        if !matches!(view.mode, WeatherMode::CitySearch) {
            return;
        }
        view.mode = WeatherMode::Current;
        self.load_weather(WeatherQuery::Current, None, window, cx);
        let query = self.input.read(cx).value();
        self.reset_results(query.as_str(), cx);
    }

    fn load_weather(
        &mut self,
        query: WeatherQuery,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.weather_task.take();
        let request = match &query {
            WeatherQuery::Current => {
                if matches!(LocationRequest::access(), Access::Unavailable) {
                    self.weather
                        .status(query, WeatherStatus::LocationUnavailable);
                    return;
                }
                if self.weather.cached(&query) {
                    return;
                }
                match LocationRequest::start(Purpose::Weather, true) {
                    Ok(request) => Some(request),
                    Err(_) => {
                        self.weather
                            .status(query, WeatherStatus::LocationUnavailable);
                        return;
                    }
                }
            }
            WeatherQuery::City(city) if city.chars().count() < 2 => {
                self.weather
                    .status(query, WeatherStatus::Failed("Enter a city name"));
                return;
            }
            WeatherQuery::City(_) | WeatherQuery::Place(_) if self.weather.cached(&query) => return,
            WeatherQuery::City(_) | WeatherQuery::Place(_) => None,
        };
        self.weather.status(query.clone(), WeatherStatus::Loading);
        let language = objc2_foundation::NSLocale::currentLocale()
            .languageCode()
            .to_string();
        self.weather_task = Some(cx.spawn_in(window, async move |this, cx| {
            let coordinates = if let Some((request, receiver)) = request {
                let timer = cx.background_executor().timer(Duration::from_secs(35)).fuse();
                let receiver = receiver.fuse();
                futures::pin_mut!(timer, receiver);
                let result = select_biased! {
                    result = receiver => match result {
                        Ok(Ok(Located::Weather { latitude, longitude })) => Ok(Some((latitude, longitude))),
                        _ => Err("Location unavailable"),
                    },
                    _ = timer => Err("Location request timed out"),
                };
                drop(request);
                result
            } else {
                if matches!(query, WeatherQuery::City(_)) {
                    cx.background_executor().timer(Duration::from_millis(400)).await;
                }
                Ok(None)
            };
            let result = match coordinates {
                Ok(coordinates) => {
                    let request_query = query.clone();
                    cx.background_executor().spawn(async move {
                        weather::fetch(request_query, coordinates, place, &language)
                    }).await
                }
                Err(message) => Err(message),
            };
            let _ = this.update_in(cx, |this, _, cx| {
                match result {
                    Ok(conditions) => this.weather.save(query, conditions),
                    Err(message) => this.weather.status(query, WeatherStatus::Failed(message)),
                }
                let text = this.input.read(cx).value();
                this.reset_results(text.as_str(), cx);
            });
        }));
    }

    fn open_performance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.performance_view = Some(PerformanceView {
            back_query: self.input.read(cx).value(),
            sample: None,
            cpu_usage: None,
            apps: Rankings::default(),
            apps_cpu_ready: false,
        });
        self.detail_focus.focus(window);
        self.performance_task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut previous_cpu = None;
            let mut previous_apps = None;
            loop {
                let applications = performance_apps::running_applications();
                let (sample, apps) =
                    cx.background_executor()
                        .spawn(async move {
                            (performance::sample(), ApplicationSample::read(applications))
                        })
                        .await;
                let apps_cpu_ready = previous_apps.is_some();
                let rankings = apps.rank(previous_apps.as_ref());
                previous_apps = Some(apps);
                let cpu_usage = previous_cpu
                    .zip(sample.cpu)
                    .and_then(|(previous, current)| performance::cpu_usage(previous, current));
                previous_cpu = sample.cpu;
                if !this
                    .update_in(cx, |this, _, cx| {
                        let Some(view) = &mut this.performance_view else {
                            return false;
                        };
                        view.sample = Some(sample);
                        view.cpu_usage = cpu_usage;
                        view.apps = rankings;
                        view.apps_cpu_ready = apps_cpu_ready;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        }));
        cx.notify();
    }

    fn open_month_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.month_view = Some(MonthView {
            back_query: self.input.read(cx).value(),
            calendar: MonthCalendar {
                selected: Local::now().date_naive(),
            },
            events: Vec::new(),
            status: MonthStatus::NeedsAccess,
        });
        self.preview_scroll.set_offset(point(px(0.), px(0.)));
        self.detail_focus.focus(window);
        self.load_month_events(window, cx);
    }

    fn change_month(
        &mut self,
        update: impl FnOnce(&mut MonthCalendar),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(view) = &mut self.month_view {
            let previous = view.calendar.selected;
            update(&mut view.calendar);
            let selected = view.calendar.selected;
            if selected != previous {
                self.preview_scroll.set_offset(point(px(0.), px(0.)));
            }
            if (selected.year(), selected.month()) != (previous.year(), previous.month())
                && !matches!(view.status, MonthStatus::RequestingAccess)
            {
                self.load_month_events(window, cx);
            }
            cx.notify();
        }
    }

    fn request_month_access(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if calendar::needs_settings() {
            cx.open_url(calendar::SETTINGS_URL);
            return;
        }
        let Some(view) = &mut self.month_view else {
            return;
        };
        match calendar::request_access() {
            Ok(None) => self.load_month_events(window, cx),
            Ok(Some((store, receiver))) => {
                view.status = MonthStatus::RequestingAccess;
                self.month_permission_task = Some(cx.spawn_in(window, async move |this, cx| {
                    let granted = receiver.await == Ok(true);
                    drop(store);
                    let _ = this.update_in(cx, |this, window, cx| {
                        if granted {
                            this.load_month_events(window, cx);
                        } else if let Some(view) = &mut this.month_view {
                            view.status = MonthStatus::Failed(calendar::ACCESS_DENIED);
                            cx.notify();
                        }
                    });
                }));
            }
            Err(message) => view.status = MonthStatus::Failed(message),
        }
        cx.notify();
    }

    fn load_month_events(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.month_view else {
            return;
        };
        self.month_task.take();
        view.events.clear();
        cx.notify();
        if !calendar::has_read_access() {
            if !matches!(view.status, MonthStatus::Failed(_)) {
                view.status = MonthStatus::NeedsAccess;
            }
            return;
        }
        let weeks = view.calendar.weeks();
        let mut days = weeks.into_iter().flatten().flatten();
        let Some(first) = days.next() else { return };
        let Some(end) = days.last().unwrap_or(first).succ_opt() else {
            return;
        };
        view.status = MonthStatus::Loading;
        self.month_task = Some(cx.spawn_in(window, async move |this, cx| {
            let events = cx
                .background_executor()
                .spawn(async move { calendar::events_between(first, end) })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(view) = &mut this.month_view {
                    view.status = match events {
                        Ok(events) => {
                            view.events = events;
                            MonthStatus::Ready
                        }
                        Err(message) => MonthStatus::Failed(message),
                    };
                    cx.notify();
                }
            });
        }));
    }

    fn open_calendar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.calendar_view = Some(CalendarView {
            back_query: self.input.read(cx).value(),
            events: Vec::new(),
            notice: "Loading calendar…",
        });
        self.set_query("".into(), "Search calendar events…", window, cx);
        self.calendar_task = Some(cx.spawn_in(window, async move |this, cx| {
            let events = match calendar::request_access() {
                Ok(Some((store, receiver))) => match receiver.await {
                    Ok(true) => {
                        drop(store);
                        cx.background_executor()
                            .spawn(async { calendar::events() })
                            .await
                    }
                    _ => Err(calendar::ACCESS_DENIED),
                },
                Ok(None) => {
                    cx.background_executor()
                        .spawn(async { calendar::events() })
                        .await
                }
                Err(message) => Err(message),
            };
            let _ = this.update_in(cx, |this, _, cx| {
                if let Some(view) = &mut this.calendar_view {
                    match events {
                        Ok(events) => {
                            view.events = events;
                            view.notice = "No events in the next seven days";
                        }
                        Err(message) => view.notice = message,
                    }
                }
                let query = this.input.read(cx).value();
                this.reset_results(query.as_str(), cx);
            });
        }));
    }

    fn open_force_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.force_quit_back = Some(self.input.read(cx).value());
        self.force_quit_status = None;
        self.set_query("".into(), "Search running applications…", window, cx);
    }

    fn confirm_force_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.force_quit_confirmation.take() else {
            return;
        };
        self.force_quit_status = Some(format!("Closing {}…", app.name));
        let requested = app.terminate();
        self.force_quit_task = Some(cx.spawn_in(window, async move |this, cx| {
            let message = match requested {
                Ok(()) => {
                    for _ in 0..20 {
                        if app.terminated() {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                    }
                    if app.terminated() {
                        format!("{} closed", app.name)
                    } else {
                        format!("{} has not exited yet", app.name)
                    }
                }
                Err(error) => format!("{}: {error}", app.name),
            };
            let _ = this.update_in(cx, |this, _, cx| {
                this.force_quit_task.take();
                let query = this.input.read(cx).value();
                this.reset_results(query.as_str(), cx);
                this.force_quit_status = Some(message);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn search_files(&mut self, query: &str, cx: &mut Context<Self>) {
        self.file_task.take();
        let query = query.trim().to_owned();
        if query.is_empty() {
            self.file_notice = "Type a file or folder name".into();
            return;
        }
        self.file_notice = "Searching Spotlight…".into();
        self.file_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let results = cx
                .background_executor()
                .spawn(async move { file_search::find(&query) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match results {
                    Ok(results) => {
                        this.file_notice = "No matching indexed files or folders".into();
                        this.results = results;
                    }
                    Err(error) => this.file_notice = error.to_string(),
                }
                cx.notify();
            });
        }));
    }

    fn enter_library_keyword(
        &mut self,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.library_keyword.is_some()
            || self.previous_query.is_some()
            || self.force_quit_back.is_some()
            || self.calendar_view.is_some()
            || self.month_view.is_some()
            || self.performance_view.is_some()
            || self.weather_view.is_some()
            || self.file_back.is_some()
            || self.notes_view.is_some()
            || self.shutdown_back.is_some()
            || self.emoji_back.is_some()
        {
            return false;
        }
        let query = query.trim_start();
        let library = Library::entity(cx);
        let library = library.read(cx);
        let direct = query
            .split_once(char::is_whitespace)
            .and_then(|(keyword, argument)| Some((library.entry_for_keyword(keyword)?, argument)));
        let matched = direct.or_else(|| {
            let (keyword, argument) = query.split_once(':')?;
            let entry = library.entry_for_keyword(keyword)?;
            (entry.kind == LibraryKind::Command).then_some((entry, argument))
        });
        let Some((entry, argument)) = matched else {
            return false;
        };
        self.open_library_keyword(entry, argument, window, cx);
        true
    }

    fn open_library_keyword(
        &mut self,
        entry: Entry,
        argument: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = if entry.kind == LibraryKind::Command {
            if entry.value.contains('{') {
                "Enter an optional argument…"
            } else {
                "Press Enter to run"
            }
        } else if entry.value.contains("{query}") {
            "Enter a search term…"
        } else {
            "Press Enter to open"
        };
        self.library_keyword = Some((entry.kind, entry.keyword));
        self.set_query(
            argument.trim_start().to_owned().into(),
            placeholder,
            window,
            cx,
        );
    }

    fn open_notes(
        &mut self,
        store: Result<Notes, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.notes_view = Some(NotesView {
            back_query: self.input.read(cx).value(),
            store,
            editor: None,
        });
        self.set_query("".into(), "Search notes…", window, cx);
    }

    fn edit_note(&mut self, id: Option<i64>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.notes_view else {
            return;
        };
        let Ok(store) = &view.store else {
            return;
        };
        let body = if let Some(id) = id {
            let Some(note) = store.get(id) else {
                return;
            };
            note.body.clone()
        } else {
            String::new()
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .multi_line(true)
                .placeholder("Write a note…")
                .default_value(body)
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        view.editor = Some(NoteEditor {
            delete_pending: false,
            id,
            input,
            back_query: self.input.read(cx).value(),
            error: None,
        });
        cx.notify();
    }

    fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = &mut self.notes_view else {
            return;
        };
        let (Ok(store), Some(editor)) = (&mut view.store, &mut view.editor) else {
            return;
        };
        if editor.delete_pending {
            return;
        }
        let body = editor.input.read(cx).value();
        if let Err(error) = store.save(editor.id, body.as_str()) {
            editor.error = Some(error);
            cx.notify();
            return;
        }
        view.editor = None;
        self.set_query("".into(), "Search notes…", window, cx);
    }

    fn confirm_delete_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self
            .notes_view
            .as_mut()
            .and_then(|view| view.editor.as_mut())
        else {
            return;
        };
        let Some(id) = editor.id.filter(|_| !editor.delete_pending) else {
            return;
        };
        editor.delete_pending = true;
        let answer = window.prompt(
            PromptLevel::Warning,
            "Delete this note?",
            Some("The note will be permanently removed from Quick Notes."),
            &["Cancel", "Delete Note"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = answer.await == Ok(1);
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(view) = &mut this.notes_view else {
                    return;
                };
                let (Ok(store), Some(editor)) = (&mut view.store, &mut view.editor) else {
                    return;
                };
                if editor.id != Some(id) || !editor.delete_pending {
                    return;
                }
                editor.delete_pending = false;
                if confirmed {
                    match store.delete(id) {
                        Ok(()) => {
                            let query = editor.back_query.clone();
                            view.editor = None;
                            this.set_query(query, "Search notes…", window, cx);
                            return;
                        }
                        Err(error) => editor.error = Some(error),
                    }
                }
                editor.input.update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn main_search_active(&self) -> bool {
        self.plugin_view.is_none()
            && self.library_keyword.is_none()
            && self.notes_view.is_none()
            && self.shutdown_back.is_none()
            && self.emoji_back.is_none()
            && self.file_back.is_none()
            && self.previous_query.is_none()
            && self.force_quit_back.is_none()
            && self.calendar_view.is_none()
            && self.weather_view.is_none()
            && self.month_view.is_none()
            && self.performance_view.is_none()
    }

    fn search_plugin(&mut self, query: crate::plugins::PluginQuery, cx: &mut Context<Self>) {
        let cancellation = crate::plugins::Cancellation::default();
        let token = cancellation.token();
        self.plugin_cancel = Some(cancellation);
        self.plugin_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let result = cx
                .background_executor()
                .spawn(async move { query.execute(&token) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.results = match result {
                    Ok(items) if items.is_empty() => {
                        vec![crate::plugins::notice("No plugin results")]
                    }
                    Ok(items) => items,
                    Err(error) => vec![crate::plugins::notice(error)],
                };
                this.selected = 0;
                cx.notify();
            });
        }));
    }

    fn reset_results(&mut self, query: &str, cx: &mut Context<Self>) {
        self.plugin_cancel.take();
        self.plugin_task.take();
        self.command_path_task.take();
        self.results = if let Some((_, keyword)) = &self.library_keyword {
            let entry = Library::entity(cx).read(cx).entry_for_keyword(keyword);
            if let Some(entry) = &entry
                && entry.kind == LibraryKind::Command
                && let Some(completion) = crate::custom_command::Template::parse(&entry.value)
                    .ok()
                    .and_then(|template| template.path_completion())
            {
                let query = query.to_owned();
                self.command_path_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(90))
                        .await;
                    let suggestions = cx
                        .background_executor()
                        .spawn(async move { completion.results(&query) })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        this.results.extend(suggestions);
                        cx.notify();
                    });
                }));
            }
            entry
                .and_then(|entry| entry.argument_result(query, 450))
                .into_iter()
                .collect()
        } else if let Some(view) = &self.notes_view {
            view.store
                .as_ref()
                .map(|notes| notes.results(query))
                .unwrap_or_default()
        } else if self.shutdown_back.is_some() {
            self.shutdown_search.options(query)
        } else if self.emoji_back.is_some() {
            emoji::results(query, self.emoji_usage.as_ref())
        } else if self.file_back.is_some() {
            self.search_files(query, cx);
            Vec::new()
        } else if self.previous_query.is_some() {
            self.clipboard.results(query)
        } else if self.force_quit_back.is_some() {
            force_quit::running_results(query, &self.applications)
        } else if let Some(view) = &self.calendar_view {
            view.events
                .iter()
                .filter(|event| event.matches(query))
                .map(CalendarEvent::result)
                .collect()
        } else if let Some(view) = &self.weather_view {
            match &view.mode {
                WeatherMode::Current => vec![self.weather.result(&WeatherQuery::Current)],
                WeatherMode::CityForecast(place) => {
                    vec![self.weather.result(&WeatherQuery::Place(place.id))]
                }
                WeatherMode::CitySearch if !view.places.is_empty() => {
                    view.places.iter().map(Place::result).collect()
                }
                WeatherMode::CitySearch => Vec::new(),
            }
        } else if let Some(request) = self.plugins.query(query) {
            self.search_plugin(request, cx);
            vec![crate::plugins::notice("Searching plugin…")]
        } else {
            self.applications.search_commands(&self.providers, query)
        };
        self.selected = 0;
        self.force_quit_confirmation = None;
        if self.force_quit_task.is_none() {
            self.force_quit_status = None;
        }
        self.copied = false;
        self.launch_error = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        self.preview_scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn set_query(
        &mut self,
        query: SharedString,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(query.clone(), window, cx);
            input.focus(window, cx);
        });
        self.reset_results(query.as_str(), cx);
    }

    fn back_or_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugin_view.take().is_some() {
            self.plugin_view_events.take();
            let query = self.plugin_back.take().unwrap_or_default();
            self.set_query(query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some(editor) = self.notes_view.as_mut().and_then(|view| view.editor.take()) {
            self.set_query(editor.back_query, "Search notes…", window, cx);
            return;
        }
        if let Some(view) = self.notes_view.take() {
            self.set_query(view.back_query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some(view) = self.performance_view.take() {
            self.performance_task.take();
            self.set_query(view.back_query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some((_, keyword)) = self.library_keyword.take() {
            self.set_query(keyword.into(), SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some(query) = self.shutdown_back.take() {
            self.set_query(query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some(query) = self.emoji_back.take() {
            self.set_query(query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some(query) = self.file_back.take() {
            self.file_task.take();
            self.set_query(query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some(view) = self.month_view.take() {
            self.month_task.take();
            self.month_permission_task.take();
            self.set_query(view.back_query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if self.force_quit_confirmation.take().is_some() {
            cx.notify();
            return;
        }
        if let Some(query) = self.force_quit_back.take() {
            self.force_quit_task.take();
            self.force_quit_status = None;
            self.set_query(query, SEARCH_PLACEHOLDER, window, cx);
            return;
        }
        if let Some(view) = &mut self.weather_view {
            if !matches!(view.mode, WeatherMode::CitySearch) {
                self.weather_task.take();
                view.mode = WeatherMode::CitySearch;
                let query = self.input.read(cx).value();
                if view.places.is_empty() {
                    self.search_cities(query.as_str(), window, cx);
                }
                self.reset_results(query.as_str(), cx);
                return;
            }
        }
        if let Some(query) = self.previous_query.take() {
            self.set_query(query, SEARCH_PLACEHOLDER, window, cx);
        } else if let Some(view) = self.calendar_view.take() {
            self.calendar_task.take();
            self.set_query(view.back_query, SEARCH_PLACEHOLDER, window, cx);
        } else if let Some(view) = self.weather_view.take() {
            self.weather_task.take();
            self.set_query(view.back_query, SEARCH_PLACEHOLDER, window, cx);
        } else {
            window.remove_window();
        }
    }

    fn complete_command_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let completion = self
            .results
            .get(self.selected)
            .filter(|result| matches!(result.action, ResultAction::CompleteCommandPath(_)))
            .or_else(|| {
                self.results
                    .iter()
                    .find(|result| matches!(result.action, ResultAction::CompleteCommandPath(_)))
            });
        if let Some(SearchResult {
            action: ResultAction::CompleteCommandPath(path),
            ..
        }) = completion
        {
            self.set_query(path.clone().into(), "Enter an optional path…", window, cx);
        } else {
            cx.propagate();
        }
    }

    fn press_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.enter_key.is_down() {
            return;
        }
        if self.results.get(self.selected).is_some_and(|result| {
            matches!(
                result.action,
                ResultAction::OpenShutdown
                    | ResultAction::ScheduleShutdown(_)
                    | ResultAction::CancelShutdown
            )
        }) {
            self.enter_key.press();
        }
        let opens_force_quit = self
            .results
            .get(self.selected)
            .is_some_and(|result| matches!(result.action, ResultAction::OpenForceQuit));
        if self.force_quit_back.is_some() || opens_force_quit {
            self.enter_key.press();
            if self.force_quit_confirmation.is_some() {
                self.confirm_force_quit(window, cx);
                return;
            }
        }
        if self
            .results
            .get(self.selected)
            .is_some_and(|result| matches!(result.action, ResultAction::CompleteCommandPath(_)))
        {
            self.select_result(0, cx);
        }
        self.activate(window, cx);
    }

    fn activate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.launching {
            return;
        }
        let Some(result) = self.results.get(self.selected) else {
            return;
        };
        self.applications.record_command(result);
        let activate = match &result.action {
            ResultAction::CompletePluginCommand(keyword) => {
                self.set_query(format!("{keyword} ").into(), SEARCH_PLACEHOLDER, window, cx);
                return;
            }
            ResultAction::OpenPluginView(query) => {
                let query = query.clone();
                self.plugin_cancel.take();
                self.plugin_task.take();
                self.plugin_back = Some(self.input.read(cx).value());
                let view = cx.new(|cx| {
                    crate::plugin_screen::PluginScreen::new(query, self.input.clone(), window, cx)
                });
                self.plugin_view_events = Some(cx.subscribe_in(
                    &view,
                    window,
                    |this, _, _: &crate::plugin_screen::Back, window, cx| {
                        this.back_or_close(window, cx)
                    },
                ));
                self.plugin_view = Some(view);
                cx.notify();
                return;
            }
            ResultAction::CompleteCommandPath(path) => {
                self.set_query(path.clone().into(), "Enter an optional path…", window, cx);
                return;
            }

            ResultAction::Copy(value) => {
                let value = value.clone();
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                if self.emoji_back.is_some()
                    && let Some(usage) = &mut self.emoji_usage
                {
                    match usage.record_copy(&value, crate::usage::now_ms()) {
                        Ok(()) => {
                            let query = self.input.read(cx).value();
                            self.results = emoji::results(query.as_str(), Some(usage));
                            if let Some(index) = self.results.iter().position(|result| {
                                matches!(&result.action, ResultAction::Copy(glyph) if glyph == &value)
                            }) {
                                self.select_result(index, cx);
                            }
                        }
                        Err(error) => eprintln!("Couldn't save emoji usage: {error}"),
                    }
                }
                self.copied = true;
                if self.previous_query.is_some() {
                    self.paste_clipboard_selection(window, cx);
                }
                cx.notify();
                return;
            }
            ResultAction::CopyImage(image) => {
                cx.write_to_clipboard(ClipboardItem::new_image(image));
                self.copied = true;
                if self.previous_query.is_some() {
                    self.paste_clipboard_selection(window, cx);
                }
                cx.notify();
                return;
            }
            ResultAction::EmptyTrash => {
                self.confirm_empty_trash(window, cx);
                return;
            }
            ResultAction::OpenSettings(tab) => {
                crate::open_settings_at(cx, Some(*tab));
                return;
            }
            ResultAction::OpenLibraryEntry(keyword) => {
                if let Some(link) = Library::entity(cx).read(cx).entry_for_keyword(keyword) {
                    self.open_library_keyword(link, "", window, cx);
                }
                return;
            }
            ResultAction::OpenNotes => {
                let store = Notes::open_local();
                self.open_notes(store, window, cx);
                return;
            }
            ResultAction::NewNote => {
                self.edit_note(None, window, cx);
                return;
            }
            ResultAction::EditNote(id) => {
                self.edit_note(Some(*id), window, cx);
                return;
            }
            ResultAction::CaptureNote(body) => {
                match Notes::open_local().and_then(|mut store| {
                    store.save(None, body)?;
                    Ok(store)
                }) {
                    Ok(store) => self.open_notes(Ok(store), window, cx),
                    Err(error) => {
                        self.launch_error = Some(error);
                        cx.notify();
                    }
                }
                return;
            }
            ResultAction::OpenShutdown => {
                self.shutdown_back = Some(self.input.read(cx).value());
                self.set_query("".into(), "Enter a delay, such as 1h 30m…", window, cx);
                return;
            }
            ResultAction::ScheduleShutdown(delay) => {
                let delay = *delay;
                ShutdownSchedule::entity(cx)
                    .update(cx, |schedule, cx| schedule.schedule(delay, cx));
                return;
            }
            ResultAction::CancelShutdown => {
                ShutdownSchedule::entity(cx).update(cx, |schedule, cx| schedule.cancel(cx));
                return;
            }
            ResultAction::OpenPerformance => {
                self.open_performance(window, cx);
                return;
            }
            ResultAction::OpenEmoji => {
                self.emoji_usage = match EmojiUsage::open_local() {
                    Ok(usage) => Some(usage),
                    Err(error) => {
                        eprintln!("Couldn't open emoji usage: {error}");
                        None
                    }
                };
                self.emoji_back = Some(self.input.read(cx).value());
                self.set_query("".into(), "Search emoji…", window, cx);
                return;
            }
            ResultAction::OpenFileSearch => {
                self.file_back = Some(self.input.read(cx).value());
                self.set_query("".into(), "Search indexed files and folders…", window, cx);
                return;
            }
            ResultAction::File(path) => {
                let path = path.clone();
                Arc::new(move || crate::applications::open_target(&path, false))
            }
            ResultAction::OpenClipboard => {
                self.previous_query = Some(self.input.read(cx).value());
                self.set_query("".into(), HISTORY_PLACEHOLDER, window, cx);
                return;
            }
            ResultAction::OpenForceQuit => {
                self.open_force_quit(window, cx);
                return;
            }
            ResultAction::ForceQuit(app) => {
                if self.force_quit_task.is_none() {
                    self.force_quit_status = None;
                    self.force_quit_confirmation = Some(app.clone());
                    cx.notify();
                }
                return;
            }
            ResultAction::CenterTuran => {
                self.launch_error = center_launcher(window).err().map(|error| error.to_string());
                cx.notify();
                return;
            }
            ResultAction::OpenCalendar => {
                self.open_month_calendar(window, cx);
                return;
            }
            ResultAction::OpenCalendarEvents => {
                self.open_calendar(window, cx);
                return;
            }
            ResultAction::RevealSecret(_)
            | ResultAction::SecureCopy(_)
            | ResultAction::Info
            | ResultAction::CalendarEvent(_)
            | ResultAction::WeatherForecast { .. } => return,
            ResultAction::OpenWeather => {
                self.open_weather(window, cx);
                return;
            }
            ResultAction::WeatherCity(place) => {
                let place = place.clone();
                let Some(view) = &mut self.weather_view else {
                    return;
                };
                view.mode = WeatherMode::CityForecast(place.clone());
                self.load_weather(WeatherQuery::Place(place.id), Some(place), window, cx);
                let query = self.input.read(cx).value();
                self.reset_results(query.as_str(), cx);
                return;
            }
            ResultAction::Run(activate) => activate.clone(),
        };
        self.run_action(
            result.title.clone(),
            matches!(result.kind, "Command" | "Plugin"),
            activate,
            window,
            cx,
        );
    }

    fn confirm_empty_trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.launching = true;
        let answer = window.prompt(
            PromptLevel::Critical,
            "Empty the Trash?",
            Some("All items in the Trash will be permanently deleted."),
            &["Cancel", "Empty Trash"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let confirmed = answer.await == Ok(1);
            let _ = this.update_in(cx, |this, window, cx| {
                this.launching = false;
                if confirmed {
                    this.run_action(
                        "Empty Trash".into(),
                        true,
                        Arc::new(crate::system_actions::empty_trash),
                        window,
                        cx,
                    );
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn paste_clipboard_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match crate::clipboard_paste::ClipboardPaste::prepare(
            cx.global::<crate::LastWindowTarget>().0,
        ) {
            Ok(paste) => {
                cx.global_mut::<crate::Windows>().launcher = None;
                window.remove_window();
                paste.start(cx);
            }
            Err(error) => self.launch_error = Some(format!("Copied to clipboard. {error}")),
        }
    }

    fn run_action(
        &mut self,
        title: String,
        is_command: bool,
        activate: Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.launching {
            return;
        }
        self.launching = true;
        self.launch_error = None;
        let launch = cx.background_spawn(async move { activate() });
        cx.spawn_in(window, async move |this, cx| {
            let result = launch.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.launching = false;
                match result {
                    Ok(()) => window.remove_window(),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => cx.notify(),
                    Err(error) => {
                        eprintln!("Couldn't open {title}: {error}");
                        this.launch_error = Some(if is_command {
                            error.to_string()
                        } else {
                            format!("Couldn't open {title}.")
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn move_selection(&mut self, direction: isize, cx: &mut Context<Self>) {
        let Some(last) = self.results.len().checked_sub(1) else {
            return;
        };
        self.select_result(self.selected.saturating_add_signed(direction).min(last), cx);
    }

    fn select_result(&mut self, index: usize, cx: &mut Context<Self>) {
        if index / PAGE_SIZE != self.selected / PAGE_SIZE {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        if index != self.selected {
            self.force_quit_confirmation = None;
            self.preview_scroll.set_offset(point(px(0.), px(0.)));
            self.copied = false;
        }
        self.selected = index;
        self.scroll.scroll_to_item(index % PAGE_SIZE);
        cx.notify();
    }

    fn force_quit_preview(&self, app: &RunningApp, cx: &mut Context<Self>) -> Div {
        let palette = Palette::current(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(12.))
            .p(px(16.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(format!("Force quit {}?", app.name)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(palette.muted))
                    .child(format!("PID {} · Unsaved changes may be lost.", app.pid)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        keycap(palette, "Esc Cancel")
                            .id("cancel-force-quit")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.force_quit_confirmation = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        keycap(palette, "↵ Force Quit")
                            .id("confirm-force-quit")
                            .cursor_pointer()
                            .bg(rgb(palette.danger_background))
                            .text_color(rgb(palette.text))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_force_quit(window, cx)
                            })),
                    ),
            )
    }

    fn row(&self, index: usize, result: &SearchResult, cx: &Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let selected = self.selected == index;
        let activate_on_click = self.previous_query.is_none();
        let is_image = matches!(result.action, ResultAction::CopyImage(_));
        let icon = div()
            .h(px(if is_image { 42. } else { 30. }))
            .w(px(if is_image { 62. } else { 30. }))
            .flex_none();
        let icon = match &result.icon {
            Some(image) if is_image => icon.child(
                img(image_preview::<128, 88>(image.clone()))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            Some(image) => icon.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            None => {
                let (background, foreground) = result.symbol.palette(cx.theme().is_dark());
                let tile = icon
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.))
                    .bg(rgb(background));
                let initial = match &result.action {
                    ResultAction::ForceQuit(app) => app.name.chars().next(),
                    ResultAction::Run(_) if result.kind == "Application" => {
                        result.title.chars().next()
                    }
                    _ => None,
                };
                if let ResultAction::Copy(glyph) = &result.action
                    && result.kind == "Emoji"
                {
                    tile.text_size(px(19.)).child(glyph.clone())
                } else if let Some(initial) = initial {
                    tile.text_color(rgb(foreground))
                        .text_size(px(14.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(initial.to_uppercase().to_string())
                } else {
                    tile.child(result.symbol.glyph(20., cx.theme().is_dark()))
                }
            }
        };
        div()
            .id(("result", index))
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(52.))
            .flex_shrink_0()
            .px(px(10.))
            .rounded(px(12.))
            .border_1()
            .border_color(if selected {
                gpui::Hsla::from(rgb(palette.selection_border)).opacity(0.25)
            } else {
                gpui::transparent_black()
            })
            .when(selected, |row| row.bg(palette.surface(palette.selected)))
            .when(!selected, |row| {
                row.hover(|row| row.bg(palette.surface(palette.hover)))
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.select_result(index, cx);
                if activate_on_click {
                    this.activate(window, cx);
                }
            }))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .truncate()
                            .child(result.title.clone()),
                    )
                    .when(!result.subtitle.is_empty(), |column| {
                        column.child(
                            div()
                                .text_size(px(11.))
                                .text_color(rgb(palette.muted))
                                .truncate()
                                .child(result.subtitle.clone()),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(rgb(if selected {
                        palette.accent
                    } else {
                        palette.muted
                    }))
                    .child(result.kind),
            )
    }
}

impl Launcher {
    fn render_note_editor(&self, editor: &NoteEditor, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.surface(palette.background))
            .text_color(rgb(palette.text))
            .key_context("NoteEditor")
            .on_action(
                cx.listener(|this, _: &CloseLauncher, window, cx| this.back_or_close(window, cx)),
            )
            .on_action(cx.listener(|this, _: &SaveNote, window, cx| this.save_note(window, cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .h(px(62.))
                    .px(px(22.))
                    .border_b_1()
                    .border_color(palette.divider())
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(if editor.id.is_some() {
                                "Edit Note"
                            } else {
                                "New Note"
                            }),
                    )
                    .child(
                        keycap(palette, "← Back  esc")
                            .id("note-editor-back")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.back_or_close(window, cx)),
                            ),
                    ),
            )
            .child(
                div().flex_1().min_h_0().p(px(16.)).child(
                    Input::new(&editor.input)
                        .appearance(false)
                        .h(gpui::relative(1.))
                        .text_size(px(14.))
                        .line_height(px(21.)),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .flex_none()
                    .h(px(48.))
                    .px(px(22.))
                    .border_t_1()
                    .border_color(palette.divider())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(rgb(if editor.error.is_some() {
                                palette.error
                            } else {
                                palette.muted
                            }))
                            .child(
                                editor
                                    .error
                                    .as_deref()
                                    .unwrap_or("First line is the title")
                                    .to_owned(),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(8.))
                            .when(editor.id.is_some(), |actions| {
                                actions.child(
                                    keycap(palette, "Delete Note")
                                        .id("delete-note")
                                        .text_color(rgb(palette.error))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_delete_note(window, cx)
                                        })),
                                )
                            })
                            .child(
                                keycap(palette, "Save  ⌘S")
                                    .id("save-note")
                                    .cursor_pointer()
                                    .bg(palette.surface(palette.button))
                                    .text_color(rgb(palette.text))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_note(window, cx)
                                    })),
                            ),
                    ),
            )
    }

    fn render_text_preview(
        &self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        if self.text_preview.read(cx).value().as_str() != text {
            self.text_preview.update(cx, |input, cx| {
                input.set_value(text.to_owned(), window, cx);
            });
        }
        div()
            .key_context("TextPreview")
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(
                Input::new(&self.text_preview)
                    .disabled(true)
                    .appearance(false)
                    .h(gpui::relative(1.))
                    .px(px(14.))
                    .py(px(10.))
                    .text_size(px(14.))
                    .line_height(px(21.)),
            )
    }

    fn render_performance(
        &self,
        view: &PerformanceView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::current(cx);
        let sample = view.sample.unwrap_or_default();
        let cpu_description =
            if view.sample.is_none() || (sample.cpu.is_some() && view.cpu_usage.is_none()) {
                "Measuring CPU activity…"
            } else if view.cpu_usage.is_none() {
                "CPU data unavailable"
            } else {
                "Across all cores"
            };
        let capacity_description = |capacity: Option<Capacity>| {
            capacity.map_or_else(
                || {
                    if view.sample.is_none() {
                        "Measuring…".into()
                    } else {
                        "Data unavailable".into()
                    }
                },
                |capacity| {
                    const GIB: f64 = 1_073_741_824.;
                    format!(
                        "{:.1} of {:.1} GiB used",
                        capacity.used as f64 / GIB,
                        capacity.total as f64 / GIB
                    )
                },
            )
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.surface(palette.background))
            .text_color(rgb(palette.text))
            .key_context("SystemPerformance")
            .track_focus(&self.detail_focus)
            .on_action(
                cx.listener(|this, _: &CloseLauncher, window, cx| this.back_or_close(window, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(66.))
                    .flex_none()
                    .px(px(22.))
                    .border_b_1()
                    .border_color(palette.divider())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(9.))
                            .text_size(px(18.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(
                                crate::command_icons::Symbol::Performance
                                    .glyph(23., cx.theme().is_dark()),
                            )
                            .child(performance::TITLE),
                    )
                    .child(
                        keycap(palette, "← Back  esc")
                            .id("performance-back")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.back_or_close(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(px(11.))
                    .px(px(22.))
                    .py(px(12.))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(performance_metric(
                                palette,
                                "CPU",
                                view.cpu_usage,
                                cpu_description.into(),
                                palette.cpu,
                            ))
                            .child(performance_metric(
                                palette,
                                "Memory",
                                sample.memory.map(Capacity::percent),
                                capacity_description(sample.memory),
                                palette.memory,
                            ))
                            .child(performance_metric(
                                palette,
                                "Startup Disk",
                                sample.disk.map(Capacity::percent),
                                capacity_description(sample.disk),
                                palette.disk,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(performance_ranking(
                                palette,
                                "Top CPU Apps",
                                if view.apps_cpu_ready {
                                    "No app CPU data available"
                                } else {
                                    "Measuring…"
                                },
                                view.apps.cpu.iter().map(|app| {
                                    (
                                        app.name.clone(),
                                        format!("{:.1}%", app.cpu.unwrap_or_default()),
                                    )
                                }),
                            ))
                            .child(performance_ranking(
                                palette,
                                "Top Memory Apps",
                                if view.sample.is_none() {
                                    "Measuring…"
                                } else {
                                    "No app memory data available"
                                },
                                view.apps.memory.iter().map(|app| {
                                    let amount =
                                        format!("{:.0} MiB", app.memory as f64 / 1_048_576.);
                                    let value = sample.memory.map_or(amount.clone(), |memory| {
                                        format!(
                                            "{amount} · {:.1}%",
                                            app.memory as f64 / memory.total as f64 * 100.
                                        )
                                    });
                                    (app.name.clone(), value)
                                }),
                            )),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(palette.muted))
                            .child("Updates every second · 100% app CPU = one core"),
                    ),
            )
    }

    fn render_month(
        &self,
        view: &MonthView,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let palette = Palette::current(cx);
        const HEADER_HEIGHT: f32 = 66.;
        const WEEKDAY_HEIGHT: f32 = 28.;
        const FOOTER_HEIGHT: f32 = 41.;
        const CELL_PADDING_Y: f32 = 2.;
        const DAY_HEIGHT: f32 = 14.;
        const EVENT_HEIGHT: f32 = 11.;

        let calendar = &view.calendar;
        let date = calendar.selected;
        let today = Local::now().date_naive();
        let weeks = calendar.weeks();
        let grid_height = f32::from(window.viewport_size().height)
            - HEADER_HEIGHT
            - WEEKDAY_HEIGHT
            - FOOTER_HEIGHT;
        let event_space = (grid_height / weeks.len().max(1) as f32).floor()
            - 1.
            - 2. * CELL_PADDING_Y
            - DAY_HEIGHT;
        let event_slots = (event_space / EVENT_HEIGHT).floor() as usize;
        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(palette.surface(palette.background))
            .text_color(rgb(palette.text))
            .key_context("CalendarMonth")
            .track_focus(&self.detail_focus)
            .on_action(
                cx.listener(|this, _: &CloseLauncher, window, cx| this.back_or_close(window, cx)),
            )
            .on_action(cx.listener(|this, _: &CalendarLeft, window, cx| {
                this.change_month(|cal| cal.step_day(-1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CalendarRight, window, cx| {
                this.change_month(|cal| cal.step_day(1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CalendarUp, window, cx| {
                this.change_month(|cal| cal.step_day(-7), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CalendarDown, window, cx| {
                this.change_month(|cal| cal.step_day(7), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CalendarPreviousMonth, window, cx| {
                this.change_month(|cal| cal.step_month(false), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CalendarNextMonth, window, cx| {
                this.change_month(|cal| cal.step_month(true), window, cx)
            }))
            .on_action(cx.listener(|this, _: &CalendarToday, window, cx| {
                this.change_month(|cal| cal.selected = Local::now().date_naive(), window, cx)
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(HEADER_HEIGHT))
                    .flex_none()
                    .px(px(22.))
                    .border_b_1()
                    .border_color(palette.divider())
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(date.format("%B %Y").to_string()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                keycap(palette, "‹")
                                    .id("previous-month")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.change_month(|cal| cal.step_month(false), window, cx)
                                    })),
                            )
                            .child(
                                keycap(palette, "Today")
                                    .id("calendar-today")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.change_month(
                                            |cal| cal.selected = Local::now().date_naive(),
                                            window,
                                            cx,
                                        )
                                    })),
                            )
                            .child(
                                keycap(palette, "›")
                                    .id("next-month")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.change_month(|cal| cal.step_month(true), window, cx)
                                    })),
                            )
                            .child(
                                keycap(palette, "← Back  esc")
                                    .id("calendar-back")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.back_or_close(window, cx)
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().flex().h(px(WEEKDAY_HEIGHT)).flex_none().children(
                                ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].map(|day| {
                                    div()
                                        .flex_1()
                                        .text_right()
                                        .pr(px(8.))
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.muted))
                                        .child(day)
                                }),
                            ))
                            .children(weeks.into_iter().enumerate().map(|(week, days)| {
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .border_t_1()
                                    .border_color(palette.divider())
                                    .children(days.into_iter().enumerate().map(|(column, day)| {
                                        div()
                                            .id(("calendar-day", week * 7 + column))
                                            .flex_1()
                                            .min_w_0()
                                            .border_color(palette.divider())
                                            .when(column > 0, |cell| cell.border_l_1())
                                            .when_some(day, |cell, day| {
                                                let events: Vec<_> = view
                                                    .events
                                                    .iter()
                                                    .filter(|event| event.occurs_on(day))
                                                    .collect();
                                                let shown = if events.len() > event_slots {
                                                    event_slots.saturating_sub(1)
                                                } else {
                                                    events.len()
                                                };
                                                let remaining = events.len() - shown;
                                                cell.flex()
                                                    .flex_col()
                                                    .overflow_hidden()
                                                    .px(px(7.))
                                                    .py(px(CELL_PADDING_Y))
                                                    .when(day == date, |cell| {
                                                        cell.bg(palette.surface(palette.selected))
                                                    })
                                                    .text_color(rgb(if day == today {
                                                        palette.accent
                                                    } else if day.month() == date.month() {
                                                        palette.text
                                                    } else {
                                                        palette.muted
                                                    }))
                                                    .cursor_pointer()
                                                    .hover(|cell| {
                                                        cell.bg(palette.surface(palette.hover))
                                                    })
                                                    .on_click(cx.listener(
                                                        move |this, _, window, cx| {
                                                            this.change_month(
                                                                |cal| cal.selected = day,
                                                                window,
                                                                cx,
                                                            )
                                                        },
                                                    ))
                                                    .child(
                                                        div()
                                                            .text_right()
                                                            .text_size(px(13.))
                                                            .flex_none()
                                                            .h(px(DAY_HEIGHT))
                                                            .line_height(px(DAY_HEIGHT))
                                                            .child(day.day().to_string()),
                                                    )
                                                    .children(events.iter().take(shown).map(
                                                        |event| {
                                                            div()
                                                                .flex()
                                                                .flex_none()
                                                                .h(px(EVENT_HEIGHT))
                                                                .min_w_0()
                                                                .items_center()
                                                                .gap(px(4.))
                                                                .text_size(px(10.))
                                                                .line_height(px(EVENT_HEIGHT))
                                                                .child(
                                                                    div()
                                                                        .flex_none()
                                                                        .size(px(4.))
                                                                        .rounded_full()
                                                                        .bg(rgb(palette.accent)),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .min_w_0()
                                                                        .truncate()
                                                                        .child(event.title.clone()),
                                                                )
                                                        },
                                                    ))
                                                    .when(
                                                        remaining > 0 && event_slots > 0,
                                                        |cell| {
                                                            cell.child(self.month_overflow(
                                                                palette,
                                                                day,
                                                                &events,
                                                                remaining,
                                                                EVENT_HEIGHT,
                                                            ))
                                                        },
                                                    )
                                            })
                                    }))
                            })),
                    )
                    .child(self.render_month_events(view, cx)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(FOOTER_HEIGHT))
                    .flex_none()
                    .px(px(22.))
                    .border_t_1()
                    .border_color(palette.divider())
                    .text_size(px(12.))
                    .text_color(rgb(palette.muted))
                    .child(date.format("%A, %d %B %Y").to_string())
                    .child(hint(palette, "← ↑ ↓ →", "Navigate")),
            )
    }
    fn month_overflow(
        &self,
        palette: Palette,
        day: NaiveDate,
        events: &[&CalendarEvent],
        remaining: usize,
        row_height: f32,
    ) -> impl IntoElement {
        let entries: Vec<_> = events
            .iter()
            .map(|event| (event.title.clone(), event.time_on(day)))
            .collect();
        let detail_focus = self.detail_focus.clone();
        Popover::new(("month-overflow", day.num_days_from_ce() as u32))
            .bg(palette.surface(palette.raised))
            .border_color(palette.divider())
            .on_open_change(move |open, window, _| {
                if !open {
                    detail_focus.focus(window);
                    window.refresh();
                }
            })
            .trigger(
                Button::new("month-overflow-trigger")
                    .ghost()
                    .compact()
                    .h(px(row_height))
                    .p_0()
                    .text_size(px(10.))
                    .line_height(px(row_height))
                    .text_color(rgb(palette.accent))
                    .label(format!("+{remaining}"))
                    .on_click(|_, _, cx| cx.stop_propagation()),
            )
            .content(move |_, _, _| {
                div()
                    .id("month-overflow-content")
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(216.))
                    .text_color(rgb(palette.text))
                    .child(
                        div()
                            .pb(px(5.))
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(day.format("%A, %d %B").to_string()),
                    )
                    .child(
                        div()
                            .id("month-overflow-events")
                            .max_h(px(168.))
                            .overflow_y_scroll()
                            .children(entries.iter().map(|(title, time)| {
                                div()
                                    .py(px(5.))
                                    .border_t_1()
                                    .border_color(palette.divider())
                                    .child(div().text_size(px(12.)).child(title.clone()))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(palette.muted))
                                            .child(time.clone()),
                                    )
                            })),
                    )
            })
    }

    fn render_month_events(&self, view: &MonthView, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        let day = view.calendar.selected;
        let events = view.events.iter().filter(|event| event.occurs_on(day));
        let notice = match view.status {
            MonthStatus::NeedsAccess => Some("Allow Calendar access to show events."),
            MonthStatus::RequestingAccess => Some("Waiting for Calendar access…"),
            MonthStatus::Loading => Some("Loading events…"),
            MonthStatus::Ready if events.clone().next().is_none() => Some("No events on this day"),
            MonthStatus::Failed(message) => Some(message),
            MonthStatus::Ready => None,
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(232.))
            .min_h_0()
            .border_l_1()
            .border_color(palette.divider())
            .child(
                div()
                    .flex_none()
                    .px(px(14.))
                    .py(px(10.))
                    .text_size(px(14.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(day.format("%A, %d %B").to_string()),
            )
            .child(
                div()
                    .id("month-events")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.preview_scroll)
                    .px(px(14.))
                    .when_some(notice, |panel, notice| {
                        panel.child(
                            div()
                                .py(px(6.))
                                .text_size(px(12.))
                                .text_color(rgb(palette.muted))
                                .child(notice),
                        )
                    })
                    .when(
                        matches!(
                            view.status,
                            MonthStatus::NeedsAccess | MonthStatus::Failed(_)
                        ),
                        |panel| {
                            panel.child(
                                keycap(
                                    palette,
                                    if calendar::needs_settings() {
                                        "Open Calendar Settings"
                                    } else {
                                        "Allow Calendar Access"
                                    },
                                )
                                .id("allow-month-access")
                                .cursor_pointer()
                                .on_click(cx.listener(
                                    |this, _, window, cx| this.request_month_access(window, cx),
                                )),
                            )
                        },
                    )
                    .children(events.map(|event| {
                        div()
                            .py(px(7.))
                            .border_b_1()
                            .border_color(palette.divider())
                            .child(div().text_size(px(13.)).child(event.title.clone()))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.muted))
                                    .child(event.time_on(day)),
                            )
                    })),
            )
    }
}

impl Render for Launcher {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Palette::current(cx);
        if let Some(view) = &self.plugin_view {
            return view.clone().into_any_element();
        }
        if let Some(editor) = self
            .notes_view
            .as_ref()
            .and_then(|view| view.editor.as_ref())
        {
            return self.render_note_editor(editor, cx).into_any_element();
        }
        if let Some(view) = &self.performance_view {
            return self.render_performance(view, cx).into_any_element();
        }
        if let Some(view) = &self.month_view {
            return self.render_month(view, window, cx).into_any_element();
        }
        let clipboard_mode = self.previous_query.is_some();
        let force_quit_mode = self.force_quit_back.is_some();
        let file_mode = self.file_back.is_some();
        let notes_mode = self.notes_view.is_some();
        let shutdown_mode = self.shutdown_back.is_some();
        let emoji_mode = self.emoji_back.is_some();
        let in_detail = self.library_keyword.is_some()
            || file_mode
            || notes_mode
            || shutdown_mode
            || emoji_mode
            || clipboard_mode
            || self.weather_view.is_some()
            || self.calendar_view.is_some()
            || force_quit_mode;
        let heading = if let Some((kind, _)) = &self.library_keyword {
            match kind {
                LibraryKind::Command => "Command",
                _ => "Quick Link",
            }
        } else if notes_mode {
            notes::TITLE
        } else if shutdown_mode {
            shutdown::TITLE
        } else if emoji_mode {
            emoji::TITLE
        } else if file_mode {
            "File Search"
        } else if clipboard_mode {
            HISTORY_TITLE
        } else if force_quit_mode {
            force_quit::TITLE
        } else if self.calendar_view.is_some() {
            "Calendar Events"
        } else if self.weather_view.is_some() {
            "Weather"
        } else {
            "RESULTS"
        };
        let calendar_notice = self.calendar_view.as_ref().map(|view| {
            if view.events.is_empty() {
                view.notice
            } else {
                "No matching events"
            }
        });
        let empty_message = if self.library_keyword.is_some() {
            "Saved item unavailable"
        } else if let Some(view) = &self.notes_view {
            view.store
                .as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or("No matching notes")
        } else if shutdown_mode {
            "Enter a delay, such as 45m or 1h 30m"
        } else if emoji_mode {
            "No matching emoji"
        } else if file_mode {
            self.file_notice.as_str()
        } else {
            calendar_notice.unwrap_or_else(|| {
                self.weather_view.as_ref().map_or(
                    if force_quit_mode {
                        "No matching running applications"
                    } else if clipboard_mode {
                        "No clipboard entries found"
                    } else {
                        "No applications found"
                    },
                    |view| view.notice,
                )
            })
        };
        let count = self.results.len();
        let page_start = self.selected / PAGE_SIZE * PAGE_SIZE;
        let page_end = (page_start + PAGE_SIZE).min(count);
        let has_path_suggestions = self
            .results
            .iter()
            .any(|result| matches!(result.action, ResultAction::CompleteCommandPath(_)));
        let selected_action = self.results.get(self.selected).map(|result| &result.action);
        let can_copy = matches!(
            selected_action,
            Some(ResultAction::Copy(_) | ResultAction::CopyImage(_))
        );
        let preview = match selected_action {
            Some(ResultAction::Copy(text))
                if clipboard_mode
                    || self
                        .results
                        .get(self.selected)
                        .is_some_and(|result| result.kind == "Snippet") =>
            {
                Some(
                    self.render_text_preview(text, window, cx)
                        .into_any_element(),
                )
            }
            Some(ResultAction::EditNote(id)) => self
                .notes_view
                .as_ref()
                .and_then(|view| view.store.as_ref().ok())
                .and_then(|store| store.get(*id))
                .map(|note| {
                    self.render_text_preview(&note.body, window, cx)
                        .into_any_element()
                }),
            Some(ResultAction::CopyImage(image)) if clipboard_mode => Some(
                img(image_preview::<640, 560>(image.clone()))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
            ),
            Some(ResultAction::ForceQuit(_)) => self
                .force_quit_confirmation
                .as_ref()
                .map(|app| self.force_quit_preview(app, cx).into_any_element()),
            Some(ResultAction::CalendarEvent(details)) if self.calendar_view.is_some() => {
                Some(calendar_preview(palette, details, &self.preview_scroll).into_any_element())
            }
            Some(ResultAction::WeatherForecast { days, .. }) => {
                Some(forecast_preview(palette, days, cx.theme().is_dark()).into_any_element())
            }
            _ => None,
        };
        let status = if let Some(error) = &self.launch_error {
            error.clone()
        } else if let Some(status) = &self.force_quit_status {
            status.clone()
        } else if self.copied {
            "Copied to clipboard".into()
        } else if self.launching {
            "Opening…".into()
        } else {
            if count > PAGE_SIZE {
                format!("{}–{page_end} of {count}", page_start + 1)
            } else {
                format!("{count} {}", if count == 1 { "result" } else { "results" })
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(palette.surface(palette.background))
            .text_color(rgb(palette.text))
            .key_context("Turan")
            .on_action(cx.listener(|this, _: &CopyPreviewEntry, window, cx| {
                this.press_enter(window, cx);
            }))
            .on_action(cx.listener(|this, _: &CompleteCommandPath, window, cx| {
                this.complete_command_path(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearLibraryKeyword, window, cx| {
                if this.library_keyword.is_some() && this.input.read(cx).value().is_empty() {
                    this.library_keyword = None;
                    this.set_query("".into(), SEARCH_PLACEHOLDER, window, cx);
                } else {
                    cx.propagate();
                }
            }))
            .capture_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _, _| {
                if event.keystroke.key == "enter" {
                    this.enter_key.release();
                }
            }))
            .on_action(cx.listener(|this, _: &CopyFilePath, _, cx| {
                if let Some(SearchResult {
                    action: ResultAction::File(path),
                    ..
                }) = this.results.get(this.selected)
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        path.to_string_lossy().into_owned(),
                    ));
                    this.copied = true;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &PreviousResult, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &NextResult, _, cx| this.move_selection(1, cx)))
            .on_action(
                cx.listener(|this, _: &CloseLauncher, window, cx| this.back_or_close(window, cx)),
            )
            .child(
                div()
                    .flex()
                    .h(px(82.))
                    .flex_none()
                    .items_center()
                    .gap(px(14.))
                    .px(px(26.))
                    .border_b_1()
                    .border_color(palette.divider())
                    .child(
                        div()
                            .flex_none()
                            .size(px(18.))
                            .relative()
                            .child(
                                div()
                                    .absolute()
                                    .top(px(1.))
                                    .left_0()
                                    .size(px(12.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(rgb(palette.accent)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(12.))
                                    .left(px(11.))
                                    .size(px(4.))
                                    .rounded_full()
                                    .bg(rgb(palette.accent)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(
                                self.library_keyword.is_some()
                                    && self.input.read(cx).value().is_empty(),
                                |input| input.key_context("LibraryKeywordEmpty"),
                            )
                            .when(has_path_suggestions, |input| {
                                input.key_context("CommandPath")
                            })
                            .child(
                                Input::new(&self.input).large().appearance(false).text_size(px(22.)).when_some(
                                    self.library_keyword
                                        .as_ref()
                                        .map(|(_, keyword)| keyword.clone()),
                                    |input, keyword| {
                                        input.prefix(
                                            div()
                                                .id("library-keyword")
                                                .max_w(px(150.))
                                                .truncate()
                                                .px(px(8.))
                                                .py(px(3.))
                                                .rounded(px(5.))
                                                .bg(palette.surface(palette.selected))
                                                .text_color(rgb(palette.accent))
                                                .text_size(px(12.))
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.back_or_close(window, cx);
                                                }))
                                                .child(keyword),
                                        )
                                    },
                                ),
                            ),
                    )
                    .child(
                        keycap(palette, if in_detail { "← Back  esc" } else { "esc" })
                            .id("back-or-close")
                            .cursor_pointer()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.back_or_close(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .flex_none()
                    .h(px(34.))
                    .px(px(24.))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(rgb(palette.muted))
                    .child(heading)
                    .child("Turan"),
            )
            .when(
                self.weather_view
                    .as_ref()
                    .is_some_and(|view| matches!(view.mode, WeatherMode::CitySearch)),
                |launcher| {
                    launcher.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(10.))
                            .px(px(24.))
                            .pb(px(8.))
                            .child(
                                Button::new("weather-use-current-location")
                                    .outline()
                                    .small()
                                    .label("Use Current Location")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.use_current_weather_location(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.muted))
                                    .child("Your approximate location is sent to Open-Meteo for the forecast."),
                            ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("results")
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(14.))
                            .pb(px(10.))
                            .when(count == 0, |list| {
                                list.child(
                                    div()
                                        .size_full()
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(6.))
                                        .child(empty_message.to_owned())
                                        .when(
                                            self.weather_view.is_none()
                                                && self.calendar_view.is_none()
                                                && !force_quit_mode,
                                            |empty| {
                                                empty.child(
                                            div().text_size(px(13.)).text_color(rgb(palette.muted)).child(
                                                if clipboard_mode {
                                                    "Copy text or an image, or try another search."
                                                } else {
                                                    "Try another search."
                                                },
                                            ),
                                        )
                                            },
                                        ),
                                )
                            })
                            .children(
                                self.results[page_start..page_end].iter().enumerate().map(
                                    |(index, result)| self.row(page_start + index, result, cx),
                                ),
                            ),
                    )
                    .when_some(preview, |body, preview| {
                        body.child(
                            div()
                                .w(px(340.))
                                .flex_none()
                                .min_h_0()
                                .border_l_1()
                                .border_color(palette.divider())
                                .px(px(16.))
                                .pb(px(12.))
                                .child(
                                    div()
                                        .size_full()
                                        .overflow_hidden()
                                        .rounded(px(12.))
                                        .bg(palette.surface(palette.inset))
                                        .child(preview),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .gap(px(10.))
                    .h(px(47.))
                    .px(px(22.))
                    .border_t_1()
                    .border_color(palette.divider())
                    .text_size(px(12.))
                    .text_color(rgb(palette.muted))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(div().min_w_0().truncate().child(status))
                            .when(page_start > 0, |footer| {
                                footer.child(
                                    keycap(palette, "‹").id("previous-page").cursor_pointer().on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.select_result(page_start - PAGE_SIZE, cx);
                                        }),
                                    ),
                                )
                            })
                            .when(page_end < count, |footer| {
                                footer.child(keycap(palette, "›").id("next-page").cursor_pointer().on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.select_result(page_end, cx);
                                    }),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(hint(palette, "↑ ↓", "Navigate"))
                            .when(has_path_suggestions, |hints| {
                                hints.child(hint(palette, "Tab", "Complete path"))
                            })
                            .when(
                                matches!(selected_action, Some(ResultAction::File(_))),
                                |hints| {
                                    hints
                                        .child(hint(palette, "⌘ ↵", "Reveal"))
                                        .child(hint(palette, "⇧⌘C", "Copy Path"))
                                },
                            )
                            .when(
                                !matches!(
                                    selected_action,
                                    Some(
                                        ResultAction::RevealSecret(_) | ResultAction::SecureCopy(_) | ResultAction::Info
                                            | ResultAction::CalendarEvent(_)
                                            | ResultAction::WeatherForecast { .. }
                                    )
                                ),
                                |hints| {
                                    hints.child(hint(
                                        palette, "↵",
                                        if can_copy && clipboard_mode {
                                            "Paste"
                                        } else if can_copy {
                                            "Copy"
                                        } else if matches!(
                                            selected_action,
                                            Some(ResultAction::ScheduleShutdown(_))
                                        ) {
                                            "Schedule"
                                        } else if matches!(
                                            selected_action,
                                            Some(ResultAction::CancelShutdown)
                                        ) {
                                            "Cancel shutdown"
                                        } else if matches!(
                                            selected_action,
                                            Some(ResultAction::ForceQuit(_))
                                        ) {
                                            if self.force_quit_confirmation.is_some() {
                                                "Force Quit"
                                            } else {
                                                "Force Quit…"
                                            }
                                        } else if matches!(
                                            self.library_keyword,
                                            Some((LibraryKind::Command, _))
                                        ) {
                                            "Run"
                                        } else {
                                            "Open"
                                        },
                                    ))
                                },
                            ),
                    ),
            )
            .into_any_element()
    }
}

fn calendar_preview(
    palette: Palette,
    event: &EventDetails,
    scroll: &ScrollHandle,
) -> impl IntoElement {
    div()
        .id("calendar-event-preview")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .p(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .whitespace_normal()
                        .child(event.title.clone()),
                )
                .child(event_field(palette, "Starts", event.start.clone()))
                .child(event_field(palette, "Ends", event.end.clone()))
                .when_some(event.location.clone(), |panel, location| {
                    panel.child(event_field(palette, "Location", location))
                })
                .when_some(event.link.as_ref(), |panel, link| {
                    let url = link.url.to_string();
                    panel.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.muted))
                                    .child(if link.is_meeting {
                                        "Meeting link"
                                    } else {
                                        "Event link"
                                    }),
                            )
                            .child(
                                div()
                                    .id("calendar-event-link")
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .text_color(rgb(palette.accent))
                                    .whitespace_normal()
                                    .child(url.clone())
                                    .on_click(move |_, _, cx| cx.open_url(&url)),
                            ),
                    )
                })
                .when_some(event.notes.clone(), |panel, notes| {
                    panel.child(event_field(palette, "Description", notes))
                }),
        )
}

fn event_field(palette: Palette, label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(palette.muted))
                .child(label),
        )
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(19.))
                .whitespace_normal()
                .child(value),
        )
}

fn forecast_preview(palette: Palette, days: &[weather::ForecastDay], dark: bool) -> Div {
    let temperature = |value: Option<f64>| {
        value.map_or_else(|| "—".to_owned(), |degrees| format!("{degrees:.1}°"))
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .px(px(14.))
        .py(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pb(px(6.))
                .text_size(px(12.))
                .text_color(rgb(palette.muted))
                .child("Forecast")
                .child("Low / High · °C"),
        )
        .when(days.is_empty(), |panel| {
            panel.child(
                div()
                    .pt(px(8.))
                    .text_size(px(13.))
                    .child("Forecast unavailable"),
            )
        })
        .children(days.iter().map(|day| {
            div()
                .flex()
                .items_center()
                .gap(px(9.))
                .h(px(54.))
                .border_t_1()
                .border_color(palette.divider())
                .child(
                    div()
                        .w(px(28.))
                        .flex_shrink_0()
                        .child(weather::icon(day.code).glyph(21., dark)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().text_size(px(13.)).child(day.day_name))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(palette.muted))
                                        .child(day.date.format("%d.%m").to_string()),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(11.))
                                .text_color(rgb(palette.muted))
                                .child(
                                    day.code
                                        .map_or("Conditions unavailable", weather::description),
                                ),
                        ),
                )
                .child(div().text_size(px(13.)).flex_shrink_0().child(format!(
                    "{} / {}",
                    temperature(day.low),
                    temperature(day.high)
                )))
        }))
}

fn performance_ranking(
    palette: Palette,
    title: &'static str,
    empty: &'static str,
    rows: impl Iterator<Item = (String, String)>,
) -> Div {
    let mut rows = rows.peekable();
    let is_empty = rows.peek().is_none();
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .px(px(12.))
        .py(px(8.))
        .border_1()
        .border_color(palette.divider())
        .rounded(px(14.))
        .bg(palette.surface(palette.card))
        .child(
            div()
                .pb(px(5.))
                .text_size(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(title),
        )
        .when(is_empty, |list| {
            list.child(
                div()
                    .py(px(5.))
                    .text_size(px(12.))
                    .text_color(rgb(palette.muted))
                    .child(empty),
            )
        })
        .children(rows.map(|(name, value)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .h(px(25.))
                .border_t_1()
                .border_color(palette.divider())
                .child(div().min_w_0().truncate().text_size(px(12.)).child(name))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(rgb(palette.accent))
                        .child(value),
                )
        }))
}

fn performance_metric(
    palette: Palette,
    label: &'static str,
    percent: Option<f64>,
    detail: String,
    accent: u32,
) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(px(10.))
        .p(px(14.))
        .rounded(px(14.))
        .border_1()
        .border_color(palette.divider())
        .bg(palette.surface(palette.card))
        .child(
            div()
                .text_size(px(13.))
                .text_color(rgb(palette.muted))
                .child(label),
        )
        .child(
            div()
                .text_size(px(30.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(percent.map_or_else(|| "—".into(), |percent| format!("{percent:.1}%"))),
        )
        .child(
            div()
                .w_full()
                .h(px(5.))
                .rounded_full()
                .overflow_hidden()
                .bg(palette.surface(palette.track))
                .when_some(percent, |bar, percent| {
                    bar.child(
                        div()
                            .h_full()
                            .w(gpui::relative((percent / 100.).clamp(0., 1.) as f32))
                            .rounded_full()
                            .bg(rgb(accent)),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(palette.muted))
                .child(detail),
        )
}

fn keycap(palette: Palette, label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_h(px(24.))
        .px(px(9.))
        .py(px(3.))
        .rounded_full()
        .border_1()
        .border_color(palette.divider())
        .bg(palette.surface(palette.raised))
        .text_color(rgb(palette.text))
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::MEDIUM)
        .hover(|pill| pill.bg(palette.surface(palette.hover)))
        .child(SharedString::from(label))
}

fn hint(palette: Palette, key: &'static str, label: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(7.))
        .px(px(9.))
        .py(px(4.))
        .rounded_full()
        .bg(palette.surface(palette.raised))
        .text_size(px(11.))
        .text_color(rgb(palette.muted))
        .child(
            div()
                .text_color(rgb(palette.text))
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(key),
        )
        .child(label)
}
