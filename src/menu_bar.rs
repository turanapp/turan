use std::sync::Arc;

use futures::{StreamExt, channel::mpsc};
use gpui::App;
use tray_icon::{
    Icon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

pub enum MenuCommand {
    Show,
    Settings,
    CheckForUpdates,
    Quit,
}

pub fn install(
    cx: &mut App,
    can_check_updates: bool,
    handle: impl Fn(MenuCommand, &mut App) + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    let show = MenuItem::new("Show", true, None);
    let settings = MenuItem::new("Settings", true, None);
    let updates = can_check_updates.then(|| MenuItem::new("Check for Updates…", true, None));
    let quit = MenuItem::new("Quit", true, None);
    let separator = PredefinedMenuItem::separator();
    let mut items: Vec<&dyn tray_icon::menu::IsMenuItem> = vec![&show, &settings];
    if let Some(updates) = &updates {
        items.push(updates);
    }
    items.extend([&separator as &dyn tray_icon::menu::IsMenuItem, &quit]);
    let menu = Menu::with_items(&items)?;

    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon_templated(turan_icon()?)
        .with_tooltip("Turan")
        .build()?;

    let (sender, mut receiver) = mpsc::unbounded();
    let (show, settings, quit) = (show.id().clone(), settings.id().clone(), quit.id().clone());
    let updates = updates.map(|item| item.id().clone());
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let action = if event.id == show {
            MenuCommand::Show
        } else if event.id == settings {
            MenuCommand::Settings
        } else if updates.as_ref() == Some(&event.id) {
            MenuCommand::CheckForUpdates
        } else if event.id == quit {
            MenuCommand::Quit
        } else {
            return;
        };
        let _ = sender.unbounded_send(action);
    })));
    cx.spawn(async move |cx| {
        let _icon = icon;
        while let Some(action) = receiver.next().await {
            if cx.update(|cx| handle(action, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    Ok(())
}

fn turan_icon() -> Result<Icon, Box<dyn std::error::Error>> {
    let png = include_bytes!("../assets/icons/turan-menu.png");
    let rgba = image::load_from_memory_with_format(png, image::ImageFormat::Png)?.into_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(Icon::from_rgba_with_scale(
        rgba.into_raw(),
        width,
        height,
        2.0,
    )?)
}
