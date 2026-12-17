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
    suspended: HashMap<String, HotKey>,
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
        suspended: HashMap::new(),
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
    // Carbon consumes registered shortcuts before GPUI can record them.
    pub fn suspend(&mut self) -> Result<(), String> {
        let manager = self
            .manager
            .as_ref()
            .ok_or("Global shortcuts are unavailable.")?;
        for (id, key) in self.active.clone() {
            if let Err(error) = manager.unregister(key) {
                self.resume();
                return Err(format!("Couldn't start recording: {error}"));
            }
            self.active.remove(&id);
            self.suspended.insert(id, key);
        }
        Ok(())
    }

    pub fn resume(&mut self) {
        for (id, key) in self.suspended.drain() {
            if let Some(manager) = &self.manager {
                match manager.register(key) {
                    Ok(()) => {
                        self.active.insert(id, key);
                    }
                    Err(error) => eprintln!("Couldn't restore {id}: {error}"),
                }
            }
        }
    }

    pub fn text(&self, id: &str) -> Option<String> {
        self.configured.get(id).copied().map(display)
    }

    pub fn active(&self, id: &str) -> bool {
        self.active.contains_key(id) || self.suspended.contains_key(id)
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

/// Convert GPUI key names, ignoring the typed Option character.
pub fn recorded_shortcut(stroke: &gpui::Keystroke) -> Result<String, String> {
    if stroke.modifiers.function {
        return Err("The Fn modifier is not supported.".into());
    }
    // GPUI folds Shift into punctuation (e.g. Shift+1 becomes "!").
    let (key, shifted) = match stroke.key.as_str() {
        "!" => ("1", true),
        "@" => ("2", true),
        "#" => ("3", true),
        "$" => ("4", true),
        "%" => ("5", true),
        "^" => ("6", true),
        "&" => ("7", true),
        "*" => ("8", true),
        "(" => ("9", true),
        ")" => ("0", true),
        "_" => ("Minus", true),
        "+" => ("Equal", true),
        "{" => ("BracketLeft", true),
        "}" => ("BracketRight", true),
        "|" => ("Backslash", true),
        ":" => ("Semicolon", true),
        "\"" => ("Quote", true),
        "<" => ("Comma", true),
        ">" => ("Period", true),
        "?" => ("Slash", true),
        "~" => ("Backquote", true),
        "-" => ("Minus", false),
        "=" => ("Equal", false),
        key => (key, false),
    };
    let mut parts = Vec::new();
    for (pressed, name) in [
        (stroke.modifiers.control, "Control"),
        (stroke.modifiers.alt, "Option"),
        (stroke.modifiers.shift || shifted, "Shift"),
        (stroke.modifiers.platform, "Command"),
    ] {
        if pressed {
            parts.push(name);
        }
    }
    parts.push(key);
    let key = parse(&parts.join("+"))?;
    Ok(display(key))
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

    fn stroke(key: &str, modifiers: gpui::Modifiers) -> gpui::Keystroke {
        gpui::Keystroke {
            key: key.into(),
            modifiers,
            key_char: Some("ignored".into()),
        }
    }

    #[test]
    fn records_modifiers_and_unmodified_keys() {
        let all = gpui::Modifiers {
            control: true,
            alt: true,
            shift: true,
            platform: true,
            ..Default::default()
        };
        for (key, expected) in [
            ("a", "A"),
            ("7", "7"),
            ("left", "Left"),
            ("space", "Space"),
            ("-", "Minus"),
            ("=", "Equal"),
            ("f12", "F12"),
        ] {
            let captured = recorded_shortcut(&stroke(key, all)).unwrap();
            assert_eq!(captured, format!("Control+Option+Shift+Command+{expected}"));
            assert!(parse(&captured).is_ok());
        }
        assert_eq!(
            recorded_shortcut(&stroke(
                "space",
                gpui::Modifiers {
                    alt: true,
                    ..Default::default()
                }
            ))
            .unwrap(),
            "Option+Space"
        );
    }

    #[test]
    fn restores_shift_folded_into_punctuation() {
        for (key, expected) in [("!", "1"), ("+", "Equal"), ("?", "Slash"), ("_", "Minus")] {
            assert_eq!(
                recorded_shortcut(&stroke(
                    key,
                    gpui::Modifiers {
                        platform: true,
                        ..Default::default()
                    }
                ))
                .unwrap(),
                format!("Shift+Command+{expected}")
            );
        }
    }

    #[test]
    fn rejects_unmodified_shift_only_fn_and_unsupported_keys() {
        assert!(recorded_shortcut(&stroke("a", Default::default())).is_err());
        assert!(
            recorded_shortcut(&stroke(
                "a",
                gpui::Modifiers {
                    shift: true,
                    ..Default::default()
                }
            ))
            .is_err()
        );
        assert!(
            recorded_shortcut(&stroke(
                "a",
                gpui::Modifiers {
                    function: true,
                    platform: true,
                    ..Default::default()
                }
            ))
            .is_err()
        );
        assert!(
            recorded_shortcut(&stroke(
                "unknown",
                gpui::Modifiers {
                    alt: true,
                    ..Default::default()
                }
            ))
            .is_err()
        );
    }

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
