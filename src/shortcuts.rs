use std::{collections::HashMap, path::Path, time::Duration};

use futures::{StreamExt, channel::mpsc};
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use gpui::{App, Global};
use rusqlite::{Connection, params};

use crate::{
    storage::database_path,
    window_management::{WindowManagement, frontmost_pid},
};

pub const LAUNCHER: &str = "launcher";

pub struct Shortcuts {
    manager: Option<GlobalHotKeyManager>,
    database: Option<Connection>,
    configured: HashMap<String, HotKey>,
    active: HashMap<String, HotKey>,
}

impl Global for Shortcuts {}

pub fn start(cx: &mut App, toggle_launcher: impl Fn(&mut App) + 'static) {
    let mut service = Shortcuts {
        manager: GlobalHotKeyManager::new()
            .map_err(|error| {
                eprintln!("Couldn't initialize global shortcuts: {error}");
            })
            .ok(),
        database: None,
        configured: HashMap::from([(LAUNCHER.into(), default_launcher())]),
        active: HashMap::new(),
    };
    match database_path()
        .map_err(|error| error.to_string())
        .and_then(|path| open(&path).map_err(|error| error.to_string()))
    {
        Ok((database, stored)) => {
            service.database = Some(database);
            service.configured.extend(stored);
        }
        Err(error) => eprintln!("Couldn't load global shortcuts: {error}"),
    }
    if let Some(manager) = &service.manager {
        let mut settings: Vec<_> = service.configured.iter().collect();
        settings.sort_by_key(|(id, _)| (id.as_str() != LAUNCHER, id.as_str()));
        for (id, key) in settings {
            match manager.register(*key) {
                Ok(()) => {
                    service.active.insert(id.clone(), *key);
                }
                Err(error) => eprintln!("Couldn't register {id}: {error}"),
            }
        }
    }
    cx.set_global(service);

    let (sender, mut receiver) = mpsc::unbounded();
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Released {
            let _ = sender.unbounded_send(event.id);
        }
    }));
    cx.spawn(async move |cx| {
        while let Some(id) = receiver.next().await {
            if cx
                .update(|cx| {
                    let action = cx
                        .global::<Shortcuts>()
                        .active
                        .iter()
                        .find(|(_, key)| key.id() == id)
                        .map(|(id, _)| id.clone());
                    match action.as_deref() {
                        Some(LAUNCHER) => toggle_launcher(cx),
                        Some(_) => {
                            // A window shortcut acts on the app in front without opening Turan.
                            if let Some(pid) = frontmost_pid() {
                                let manager = WindowManagement::capture(Some(pid));
                                cx.background_executor()
                                    .spawn(async move {
                                        if let Some(action) = action {
                                            if let Err(error) = manager.run_shortcut(&action) {
                                                eprintln!("Window shortcut failed: {error}");
                                            }
                                        }
                                    })
                                    .detach();
                            }
                        }
                        None => {}
                    }
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

impl Shortcuts {
    pub fn text(&self, id: &str) -> Option<String> {
        self.configured.get(id).copied().map(display)
    }

    pub fn active(&self, id: &str) -> bool {
        self.active.contains_key(id)
    }

    pub fn save(&mut self, id: &str, input: &str) -> Result<(), String> {
        let next = if input.trim().is_empty() {
            // The launcher always has a configured shortcut. Clear resets it to the default.
            (id == LAUNCHER).then(default_launcher)
        } else {
            Some(parse(input)?)
        };
        if let Some(next) = next {
            if self
                .configured
                .iter()
                .any(|(target, key)| target != id && *key == next)
            {
                return Err("This shortcut is already assigned to another Turan command.".into());
            }
        }
        let previous = self.active.get(id).copied();
        let manager = self
            .manager
            .as_ref()
            .ok_or("Global shortcuts are unavailable.")?;
        let database = self
            .database
            .as_mut()
            .ok_or("Local settings are unavailable.")?;
        let transaction = database.transaction().map_err(|error| error.to_string())?;
        match next {
            Some(key) => transaction.execute(
                "INSERT INTO shortcut_settings (command_id, hotkey) VALUES (?1, ?2)
                 ON CONFLICT(command_id) DO UPDATE SET hotkey = excluded.hotkey",
                params![id, key.to_string()],
            ),
            None => {
                transaction.execute("DELETE FROM shortcut_settings WHERE command_id = ?1", [id])
            }
        }
        .map_err(|error| error.to_string())?;

        // Keep the old registration until macOS accepts the replacement.
        if next != previous {
            if let Some(next) = next {
                manager
                    .register(next)
                    .map_err(|error| format!("Couldn't register this shortcut: {error}"))?;
            }
            if let Some(previous) = previous {
                if let Err(error) = manager.unregister(previous) {
                    if let Some(next) = next {
                        let _ = manager.unregister(next);
                    }
                    return Err(format!("Couldn't release the previous shortcut: {error}"));
                }
            }
        }
        if let Err(error) = transaction.commit() {
            if next != previous {
                if let Some(next) = next {
                    let _ = manager.unregister(next);
                }
                if let Some(previous) = previous {
                    if manager.register(previous).is_err() {
                        self.active.remove(id);
                    }
                }
            }
            return Err(format!("Couldn't save this shortcut: {error}"));
        }

        if let Some(next) = next {
            self.configured.insert(id.into(), next);
            self.active.insert(id.into(), next);
        } else {
            self.configured.remove(id);
            self.active.remove(id);
        }
        Ok(())
    }
}

fn default_launcher() -> HotKey {
    HotKey::new(Some(Modifiers::ALT), Code::Space)
}

fn parse(input: &str) -> Result<HotKey, String> {
    let key = input
        .parse::<HotKey>()
        .map_err(|_| "Enter a shortcut such as Option+Space or Control+Option+Left.".to_owned())?;
    if !key
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META)
    {
        return Err("Include Command, Control, or Option in the shortcut.".into());
    }
    Ok(key)
}

fn display(key: HotKey) -> String {
    let mut labels = Vec::new();
    for (modifier, label) in [
        (Modifiers::CONTROL, "Control"),
        (Modifiers::ALT, "Option"),
        (Modifiers::SHIFT, "Shift"),
        (Modifiers::META, "Command"),
    ] {
        if key.mods.contains(modifier) {
            labels.push(label.to_owned());
        }
    }
    let key = key.key.to_string();
    let name = key
        .strip_prefix("Key")
        .or_else(|| key.strip_prefix("Digit"))
        .or_else(|| key.strip_prefix("Arrow"))
        .unwrap_or(&key);
    labels.push(name.to_owned());
    labels.join("+")
}

fn open(path: &Path) -> rusqlite::Result<(Connection, HashMap<String, HotKey>)> {
    let database = Connection::open(path)?;
    database.busy_timeout(Duration::from_millis(500))?;
    database.execute_batch(
        "CREATE TABLE IF NOT EXISTS shortcut_settings (
             command_id TEXT PRIMARY KEY NOT NULL,
             hotkey TEXT NOT NULL
         )",
    )?;
    let stored = {
        let mut statement = database.prepare("SELECT command_id, hotkey FROM shortcut_settings")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut stored = HashMap::new();
        for row in rows {
            let (id, key) = row?;
            if let Ok(key) = parse(&key) {
                stored.insert(id, key);
            }
        }
        stored
    };
    Ok((database, stored))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_round_trip_and_require_a_modifier() {
        for text in ["Option+Space", "Control+Option+Left", "Command+Shift+7"] {
            let key = parse(text).unwrap();
            assert_eq!(parse(&key.to_string()).unwrap(), key);
            assert_eq!(parse(&display(key)).unwrap(), key);
        }
        assert_eq!(parse("Option + Space").unwrap(), default_launcher());
        assert!(parse("A").is_err());
    }
}
