mod appearance;
mod applications;
mod calculator;
mod calendar;
mod clipboard;
mod clipboard_paste;
mod command_icons;
mod command_paths;
mod currency;
mod custom_command;
mod emoji;
mod file_search;
mod force_quit;
mod glass;
mod launcher;
mod library;
mod library_settings;
mod location;
mod login_item;
mod menu_bar;
mod notes;
mod performance;
mod performance_apps;
mod plugin_form;
mod plugin_install;
mod plugin_screen;
mod plugin_secrets;
mod plugin_settings;
mod plugins;
mod search;
mod settings;
mod shortcut_settings;
mod shortcuts;
mod shutdown;
mod storage;
mod system_actions;
mod ui;
mod updater;
mod usage;
mod weather;
mod window_management;

use applications::Applications;
use gpui::{
    App, AppContext, Application, Bounds, KeyBinding, Menu, MenuItem, TitlebarOptions,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, px, size,
};
use gpui_component::Root;

gpui::actions!(turan, [Quit, OpenSettings, CloseSettings]);

struct LastWindowTarget(Option<i32>);
impl gpui::Global for LastWindowTarget {}

#[derive(Default)]
struct Windows {
    launcher: Option<WindowHandle<Root>>,
    settings: Option<WindowHandle<Root>>,
}
impl gpui::Global for Windows {}

fn main() {
    let initial_target = window_management::frontmost_pid();
    let applications = Applications::discover();
    let app = Application::new().with_assets(command_icons::CommandAssets);
    app.run(move |cx| {
        // GPUI sets Regular before invoking this callback.
        let main_thread = objc2::MainThreadMarker::new().expect("GPUI runs on the main thread");
        let app = objc2_app_kit::NSApplication::sharedApplication(main_thread);
        if !app.setActivationPolicy(objc2_app_kit::NSApplicationActivationPolicy::Accessory) {
            eprintln!("Couldn't hide Turan from the Dock and app switcher.");
        }
        cx.set_global(LastWindowTarget(initial_target));
        cx.set_global(Windows::default());
        gpui_component::init(cx);
        library::Library::init(cx);
        plugins::Plugins::init(cx);
        shutdown::ShutdownSchedule::init(cx);
        launcher::bind_keys(cx);
        appearance::init(cx);
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-w", CloseSettings, Some("Settings")),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &OpenSettings, cx| open_settings(cx));
        cx.set_menus(vec![Menu {
            name: "Turan".into(),
            items: vec![
                MenuItem::action("Settings", OpenSettings),
                MenuItem::action("Quit Turan", Quit),
            ],
        }]);

        clipboard::ClipboardHistory::start(cx);
        currency::Currency::start(cx);
        cx.set_global(weather::Weather::default());
        let menu_applications = applications.clone();
        let can_check_updates = updater::init(cx);
        if let Err(error) =
            menu_bar::install(cx, can_check_updates, move |command, cx| match command {
                menu_bar::MenuCommand::Show => open_launcher(&menu_applications, cx),
                menu_bar::MenuCommand::Settings => open_settings(cx),
                menu_bar::MenuCommand::CheckForUpdates => updater::check_for_updates(cx),
                menu_bar::MenuCommand::Quit => cx.quit(),
            })
        {
            eprintln!("Couldn't add Turan to the menu bar: {error}");
        }
        shortcuts::start(cx, move |cx| toggle_launcher(&applications, cx));
    });
}

fn toggle_launcher(applications: &Applications, cx: &mut App) {
    if let Some(handle) = cx.global_mut::<Windows>().launcher.take() {
        if handle
            .update(cx, |_, window, _| window.remove_window())
            .is_ok()
        {
            return;
        }
    }
    open_launcher(applications, cx);
}

fn focus(handle: Option<WindowHandle<Root>>, cx: &mut App) -> bool {
    if let Some(handle) = handle {
        return handle
            .update(cx, |_, window, cx| {
                cx.activate(true);
                window.activate_window();
            })
            .is_ok();
    }
    false
}

fn open_launcher(applications: &Applications, cx: &mut App) {
    if focus(cx.global::<Windows>().launcher, cx) {
        return;
    }
    let target = cx.global_mut::<LastWindowTarget>();
    target.0 = window_management::frontmost_pid().or(target.0);
    let windows = window_management::WindowManagement::capture(target.0);
    let bounds = Bounds::centered(None, size(px(700.), px(500.)), cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            is_resizable: false,
            is_minimizable: false,
            // GPUI uses an NSPanel above normal windows, joining every Space
            // and remaining available alongside full-screen applications.
            kind: WindowKind::PopUp,
            window_background: gpui::WindowBackgroundAppearance::Blurred,
            ..Default::default()
        },
        |window, cx| {
            appearance::observe(window, cx);
            if let Err(error) = glass::install(window) {
                eprintln!("Couldn't install native glass; using system blur: {error}");
            }
            let launcher =
                cx.new(|cx| launcher::Launcher::new(applications.clone(), windows, window, cx));
            cx.new(|cx| Root::new(launcher, window, cx))
        },
    );
    match opened {
        Ok(handle) => {
            cx.global_mut::<Windows>().launcher = Some(handle);
            cx.activate(true);
        }
        Err(error) => eprintln!("Couldn't open Turan: {error}"),
    }
}

fn open_settings(cx: &mut App) {
    open_settings_at(cx, None);
}

fn open_settings_at(cx: &mut App, tab: Option<settings::Tab>) {
    if let Some(handle) = cx.global_mut::<Windows>().launcher.take() {
        // Settings can be opened from inside the launcher's own update.
        // Remove it once that update has returned the window to the app.
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        });
    }
    if let Some(handle) = cx.global::<Windows>().settings {
        let focused = handle.update(cx, |root, window, cx| {
            if let Some(tab) = tab
                && let Ok(settings) = root.view().clone().downcast::<settings::Settings>()
            {
                settings.update(cx, |settings, cx| settings.show_tab(tab, cx));
            }
            cx.activate(true);
            window.activate_window();
        });
        if focused.is_ok() {
            return;
        }
    }
    let bounds = Bounds::centered(None, size(px(700.), px(480.)), cx);
    match cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Turan Settings".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            is_resizable: true,
            window_background: gpui::WindowBackgroundAppearance::Blurred,
            window_min_size: Some(size(px(530.), px(365.))),
            ..Default::default()
        },
        |window, cx| {
            appearance::observe(window, cx);
            if let Err(error) = glass::install(window) {
                eprintln!("Couldn't install settings glass; using system blur: {error}");
            }
            let settings = cx.new(|cx| {
                let mut settings = settings::Settings::new(window, cx);
                if let Some(tab) = tab {
                    settings.show_tab(tab, cx);
                }
                settings
            });
            cx.new(|cx| Root::new(settings, window, cx))
        },
    ) {
        Ok(handle) => {
            cx.global_mut::<Windows>().settings = Some(handle);
            cx.activate(true);
        }
        Err(error) => eprintln!("Couldn't open Settings: {error}"),
    }
}
