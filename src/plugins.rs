//! Versioned, one-request-per-process script plugins. No script runs during discovery.
use std::{
    cell::RefCell,
    collections::HashSet,
    fs,
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{fs::OpenOptionsExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui::{App, AppContext, Entity, Global};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::{
    command_icons::Symbol,
    search::{ResultAction, SearchProvider, SearchResult, title_score},
};

const API_VERSION: u32 = 1;
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_STDERR: usize = 8192;
const MAX_ITEMS: usize = 50;
const MAX_PLUGINS: usize = 128;
const MAX_QUERY: usize = 16 * 1024;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub api_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Declared access for installation review; not an OS sandbox.
    #[serde(default)]
    pub permissions: Vec<String>,
    pub entrypoint: Vec<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    pub commands: Vec<PluginCommand>,
    #[serde(default)]
    pub preferences: Vec<crate::plugin_form::Field>,
}

fn default_timeout() -> u64 {
    2000
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCommand {
    pub id: String,
    pub title: String,
    pub keyword: String,
    pub view_id: Option<String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone)]
pub struct Plugin {
    pub manifest: Manifest,
    pub directory: PathBuf,
    pub enabled: bool,
    pub preferences: serde_json::Map<String, serde_json::Value>,
}

#[derive(Default)]
struct Catalog {
    plugins: Vec<Plugin>,
    errors: Vec<String>,
}

#[derive(Clone, Default)]
pub struct PluginSearch(Rc<RefCell<Catalog>>);

pub struct Plugins {
    root: PathBuf,
    database: Result<Connection, String>,
    search: PluginSearch,
}

struct GlobalPlugins(Entity<Plugins>);
impl Global for GlobalPlugins {}

pub fn plugin_directory() -> io::Result<PathBuf> {
    let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("HOME is unavailable"))?;
    Ok(PathBuf::from(home).join("Library/Application Support/Turan/plugins"))
}

impl Plugins {
    pub fn init(cx: &mut App) {
        let entity = cx.new(|_| {
            let root = plugin_directory();
            let database = crate::storage::database_path()
                .map_err(|e| e.to_string())
                .and_then(|path| open_database(&path));
            let mut service = Self {
                root: root.as_ref().cloned().unwrap_or_default(),
                database,
                search: PluginSearch::default(),
            };
            if let Err(error) = root {
                service.search.0.borrow_mut().errors.push(error.to_string());
            } else {
                service.reload();
            }
            service
        });
        cx.set_global(GlobalPlugins(entity));
    }

    pub fn entity(cx: &App) -> Entity<Self> {
        cx.global::<GlobalPlugins>().0.clone()
    }
    pub fn provider(&self) -> PluginSearch {
        self.search.clone()
    }
    pub fn entries(&self) -> Vec<Plugin> {
        self.search.0.borrow().plugins.clone()
    }
    pub fn errors(&self) -> Vec<String> {
        self.search.0.borrow().errors.clone()
    }

    pub fn reload(&mut self) {
        if self.root.as_os_str().is_empty() {
            return;
        }
        let mut catalog = discover(&self.root);
        match &self.database {
            Ok(database) => {
                for plugin in &mut catalog.plugins {
                    let enabled = database.query_row(
                        "SELECT enabled FROM plugin_settings WHERE plugin_id = ?1 AND directory = ?2",
                        params![plugin.manifest.id, plugin.directory.to_string_lossy()],
                        |row| row.get::<_, bool>(0),
                    );
                    let preferences: Result<String, _> = database.query_row(
                        "SELECT value FROM plugin_preferences WHERE plugin_id = ?1 AND directory = ?2",
                        params![plugin.manifest.id, plugin.directory.to_string_lossy()], |row| row.get(0));
                    match preferences {
                        Ok(value) => match serde_json::from_str(&value)
                            .map_err(|e| e.to_string())
                            .and_then(|saved| {
                                crate::plugin_form::values(
                                    &plugin.manifest.preferences,
                                    &saved,
                                    false,
                                )
                            }) {
                            Ok(mut values) => {
                                for field in &plugin.manifest.preferences {
                                    if matches!(field.kind, crate::plugin_form::FieldType::Secret) {
                                        values.remove(&field.id);
                                    }
                                }
                                plugin.preferences = values;
                            }
                            Err(error) => catalog.errors.push(format!(
                                "{} settings reset to defaults: {error}",
                                plugin.manifest.name
                            )),
                        },
                        Err(rusqlite::Error::QueryReturnedNoRows) => {}
                        Err(error) => catalog.errors.push(error.to_string()),
                    }
                    match enabled {
                        Ok(value) => plugin.enabled = value,
                        Err(rusqlite::Error::QueryReturnedNoRows) => {}
                        Err(error) => catalog
                            .errors
                            .push(format!("Couldn't load {}: {error}", plugin.manifest.name)),
                    }
                }
            }
            Err(error) => catalog
                .errors
                .push(format!("Plugin settings are unavailable: {error}")),
        }
        *self.search.0.borrow_mut() = catalog;
    }

    pub fn save_preferences(
        &mut self,
        id: &str,
        supplied: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), String> {
        self.save_preferences_using(id, supplied, &crate::plugin_secrets::Keychain)
    }
    fn save_preferences_using(
        &mut self,
        id: &str,
        supplied: &serde_json::Map<String, serde_json::Value>,
        store: &impl crate::plugin_secrets::SecretStore,
    ) -> Result<(), String> {
        let mut catalog = self.search.0.borrow_mut();
        let plugin = catalog
            .plugins
            .iter_mut()
            .find(|p| p.manifest.id == id)
            .ok_or("Plugin is no longer installed.")?;
        let database = self.database.as_ref().map_err(Clone::clone)?;
        let mut values = crate::plugin_form::values(&plugin.manifest.preferences, supplied, true)?;
        let mut updates = Vec::new();
        for field in &plugin.manifest.preferences {
            if !matches!(field.kind, crate::plugin_form::FieldType::Secret) {
                continue;
            }
            let value = values.remove(&field.id).unwrap_or(serde_json::Value::Null);
            let previous = store.read(id, &plugin.directory, &field.id)?;
            match value {
                serde_json::Value::Null => updates.push((field.id.clone(), previous, None)),
                serde_json::Value::String(value) if !value.is_empty() => {
                    updates.push((field.id.clone(), previous, Some(value)))
                }
                _ if field.required && previous.as_deref().is_none_or(str::is_empty) => {
                    return Err(format!("Enter {} before saving settings.", field.label));
                }
                _ => {}
            }
        }
        let mut applied = 0;
        let result = (|| {
            for (field, _, next) in &updates {
                store.write(id, &plugin.directory, field, next.as_deref())?;
                applied += 1;
            }
            database
                .execute(
                    "INSERT INTO plugin_preferences (plugin_id,directory,value) VALUES (?1,?2,?3)
                ON CONFLICT(plugin_id,directory) DO UPDATE SET value=excluded.value",
                    params![
                        id,
                        plugin.directory.to_string_lossy(),
                        serde_json::to_string(&values).map_err(|e| e.to_string())?
                    ],
                )
                .map_err(|e| e.to_string())?;
            Ok::<_, String>(())
        })();
        if let Err(mut error) = result {
            for (field, previous, _) in updates[..applied].iter().rev() {
                if store
                    .write(id, &plugin.directory, field, previous.as_deref())
                    .is_err()
                {
                    error
                        .push_str(" Couldn't restore a previous Keychain value; re-enter the key.");
                }
            }
            return Err(error);
        }
        plugin.preferences = values;
        Ok(())
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        let mut catalog = self.search.0.borrow_mut();
        let plugin = catalog
            .plugins
            .iter_mut()
            .find(|plugin| plugin.manifest.id == id)
            .ok_or("Plugin is no longer installed. Reload plugins.")?;
        let database = self.database.as_ref().map_err(Clone::clone)?;
        database.execute(
            "INSERT INTO plugin_settings (plugin_id, directory, enabled) VALUES (?1, ?2, ?3)
             ON CONFLICT(plugin_id) DO UPDATE SET directory = excluded.directory, enabled = excluded.enabled",
            params![id, plugin.directory.to_string_lossy(), enabled],
        ).map_err(|error| error.to_string())?;
        plugin.enabled = enabled;
        Ok(())
    }
}

fn open_database(path: &Path) -> Result<Connection, String> {
    let database = Connection::open(path).map_err(|e| e.to_string())?;
    database
        .busy_timeout(Duration::from_millis(250))
        .map_err(|e| e.to_string())?;
    database
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS plugin_settings (
        plugin_id TEXT PRIMARY KEY NOT NULL, directory TEXT NOT NULL,
        enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
    ); CREATE TABLE IF NOT EXISTS plugin_preferences (
        plugin_id TEXT NOT NULL, directory TEXT NOT NULL, value TEXT NOT NULL,
        PRIMARY KEY (plugin_id, directory)
    )",
        )
        .map_err(|e| e.to_string())?;
    Ok(database)
}

pub(crate) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b".-_".contains(&c))
}

fn required_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.contains('\0')
}

pub(crate) fn validate_manifest(manifest: &Manifest) -> Result<(), String> {
    crate::plugin_form::validate_fields(&manifest.preferences)?;
    if manifest.api_version != API_VERSION {
        return Err("Unsupported api_version; expected 1.".into());
    }
    if !identifier(&manifest.id)
        || !required_text(&manifest.name, 100)
        || !required_text(&manifest.version, 100)
    {
        return Err("Supply a valid id, name, and version.".into());
    }
    if manifest.permissions.len() > 20
        || manifest.permissions.iter().any(|p| !required_text(p, 200))
    {
        return Err("Use at most 20 short permission descriptions.".into());
    }
    if manifest.description.len() > 1000 || !(100..=120_000).contains(&manifest.timeout_ms) {
        return Err("Description is too long or timeout_ms is outside 100–120000.".into());
    }
    if manifest.entrypoint.is_empty()
        || manifest.entrypoint.len() > 32
        || manifest
            .entrypoint
            .iter()
            .any(|s| s.is_empty() || s.len() > 4096 || s.contains('\0'))
    {
        return Err("entrypoint must contain an executable and optional literal arguments.".into());
    }
    if manifest.commands.is_empty() || manifest.commands.len() > 16 {
        return Err("Supply 1–16 commands.".into());
    }
    let mut ids = HashSet::new();
    let mut keywords = HashSet::new();
    for command in &manifest.commands {
        if !identifier(&command.id)
            || !identifier(&command.keyword)
            || !required_text(&command.title, 200)
            || command
                .view_id
                .as_ref()
                .is_some_and(|id| !required_text(id, 200))
            || command.description.len() > 1000
            || !ids.insert(&command.id)
            || !keywords.insert(&command.keyword)
        {
            return Err(
                "Commands need unique ids and keywords, a title, and a short description.".into(),
            );
        }
    }
    Ok(())
}

fn discover(root: &Path) -> Catalog {
    let mut catalog = Catalog::default();
    let entries = match fs::create_dir_all(root).and_then(|_| fs::read_dir(root)) {
        Ok(entries) => entries,
        Err(error) => {
            catalog
                .errors
                .push(format!("Couldn't read plugins: {error}"));
            return catalog;
        }
    };
    let mut paths = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry)
                if entry.path().is_dir()
                    && !entry.file_name().to_string_lossy().starts_with('.') =>
            {
                paths.push(entry.path())
            }
            Ok(_) => {}
            Err(error) => catalog.errors.push(error.to_string()),
        }
    }
    paths.sort();
    if paths.len() > MAX_PLUGINS {
        catalog.errors.push(format!(
            "Only the first {MAX_PLUGINS} plugin folders are loaded."
        ));
    }
    let mut ids = HashSet::new();
    let mut keywords = HashSet::new();
    for directory in paths.into_iter().take(MAX_PLUGINS) {
        let loaded = (|| -> Result<Plugin, String> {
            let directory = directory.canonicalize().map_err(|e| e.to_string())?;
            // A malformed plugin must not block discovery on a FIFO or device.
            let file = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(directory.join("turan-plugin.json"))
                .map_err(|e| e.to_string())?;
            let metadata = file.metadata().map_err(|e| e.to_string())?;
            if !metadata.is_file() || metadata.len() > MAX_MANIFEST {
                return Err("Manifest must be a regular file of at most 64 KiB.".into());
            }
            let bytes = read_limited(file, MAX_MANIFEST)?;
            let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            validate_manifest(&manifest)?;
            if ids.contains(&manifest.id)
                || manifest
                    .commands
                    .iter()
                    .any(|command| keywords.contains(&command.keyword))
            {
                return Err("Duplicate plugin id or command keyword; rename it and reload.".into());
            }
            ids.insert(manifest.id.clone());
            keywords.extend(
                manifest
                    .commands
                    .iter()
                    .map(|command| command.keyword.clone()),
            );
            let preferences =
                crate::plugin_form::values(&manifest.preferences, &serde_json::Map::new(), false)?;
            Ok(Plugin {
                manifest,
                directory,
                enabled: false,
                preferences,
            })
        })();
        match loaded {
            Ok(plugin) => catalog.plugins.push(plugin),
            Err(error) => catalog
                .errors
                .push(format!("{}: {error}", directory.display())),
        }
    }
    catalog
}

fn read_limited(reader: impl Read, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("File exceeds size limit.".into());
    }
    Ok(bytes)
}

impl SearchProvider for PluginSearch {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        for plugin in self
            .0
            .borrow()
            .plugins
            .iter()
            .filter(|plugin| plugin.enabled)
        {
            for command in &plugin.manifest.commands {
                let score = title_score(&command.title.to_lowercase(), &query)
                    .max(title_score(&command.keyword, &query));
                if let Some(score) = score {
                    results.push(
                        result(
                            command.title.clone(),
                            format!("{} · {}", plugin.manifest.name, command.keyword),
                            score,
                            match &command.view_id {
                                Some(id) => ResultAction::OpenPluginView(PluginQuery {
                                    plugin: plugin.clone(),
                                    command: command.id.clone(),
                                    query: String::new(),
                                    view_id: Some(id.clone()),
                                }),
                                None => {
                                    ResultAction::CompletePluginCommand(command.keyword.clone())
                                }
                            },
                        )
                        .with_usage_id(command_usage_id(&plugin.manifest.id, &command.id)),
                    );
                }
            }
        }
    }
}

impl PluginSearch {
    pub fn query(&self, query: &str) -> Option<PluginQuery> {
        let query = query.trim_start();
        let (keyword, argument) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
        for plugin in self
            .0
            .borrow()
            .plugins
            .iter()
            .filter(|plugin| plugin.enabled)
        {
            if let Some(command) = plugin
                .manifest
                .commands
                .iter()
                .find(|command| command.keyword.eq_ignore_ascii_case(keyword))
            {
                return Some(PluginQuery {
                    plugin: plugin.clone(),
                    command: command.id.clone(),
                    query: argument.trim().into(),
                    view_id: None,
                });
            }
        }
        None
    }
}

#[derive(Clone)]
pub struct PluginQuery {
    plugin: Plugin,
    command: String,
    query: String,
    view_id: Option<String>,
}

#[derive(Serialize)]
struct Request<'a> {
    api_version: u32,
    #[serde(rename = "type")]
    kind: &'a str,
    command: &'a str,
    query: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    action_id: Option<&'a str>,
    preferences: serde_json::Map<String, serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    view_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    values: Option<&'a serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    items: Vec<Item>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    id: String,
    pub title: String,
    #[serde(default)]
    subtitle: String,
    action: Action,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Copy { text: String },
    OpenUrl { url: String },
    Run { action_id: String },
    View { view_id: String },
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatRole {
    User,
    Assistant,
}
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatMessage {
    pub role: ChatRole,
    pub content: String,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Screen {
    Search {
        title: String,
        query: String,
        placeholder: String,
        fields: Vec<crate::plugin_form::Field>,
        action_id: String,
        submit_label: String,
        #[serde(default)]
        items: Vec<Item>,
        #[serde(default)]
        markdown: String,
    },
    Chat {
        title: String,
        #[serde(default)]
        view_id: Option<String>,
        messages: Vec<ChatMessage>,
        #[serde(default)]
        draft: String,
        action_id: String,
        #[serde(default)]
        actions: Vec<Item>,
    },
    List {
        title: String,
        items: Vec<Item>,
    },
    Detail {
        title: String,
        markdown: String,
        #[serde(default)]
        actions: Vec<Item>,
    },
    Form {
        title: String,
        fields: Vec<crate::plugin_form::Field>,
        action_id: String,
        submit_label: String,
    },
}
impl Screen {
    pub fn title(&self) -> &str {
        match self {
            Self::List { title, .. }
            | Self::Detail { title, .. }
            | Self::Form { title, .. }
            | Self::Chat { title, .. }
            | Self::Search { title, .. } => title,
        }
    }
}

impl PluginQuery {
    pub fn with_query(mut self, query: String) -> Self {
        self.query = query;
        self
    }
    pub fn with_view_id(mut self, view_id: String) -> Self {
        self.view_id = Some(view_id);
        self
    }
    pub fn title(&self) -> &str {
        &self.plugin.manifest.name
    }
    fn runtime_preferences(
        &self,
        store: &impl crate::plugin_secrets::SecretStore,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let mut values = self.plugin.preferences.clone();
        for field in &self.plugin.manifest.preferences {
            if matches!(field.kind, crate::plugin_form::FieldType::Secret) {
                let value = store
                    .read(&self.plugin.manifest.id, &self.plugin.directory, &field.id)?
                    .unwrap_or_default();
                if field.required && value.is_empty() {
                    return Err(format!(
                        "Configure {} in Settings → Plugins first.",
                        field.label
                    ));
                }
                values.insert(field.id.clone(), serde_json::Value::String(value));
            }
        }
        Ok(values)
    }
    fn request<'a>(
        &'a self,
        kind: &'a str,
        action_id: Option<&'a str>,
        values: Option<&'a serde_json::Map<String, serde_json::Value>>,
    ) -> Result<Request<'a>, String> {
        Ok(Request {
            api_version: API_VERSION,
            kind,
            command: &self.command,
            query: &self.query,
            action_id,
            preferences: self.runtime_preferences(&crate::plugin_secrets::Keychain)?,
            view_id: self.view_id.as_deref(),
            values,
        })
    }
    pub fn screen(
        &self,
        submit: Option<(&str, &serde_json::Map<String, serde_json::Value>)>,
        cancel: &AtomicBool,
    ) -> Result<Screen, String> {
        crate::plugin_form::values(
            &self.plugin.manifest.preferences,
            &self.plugin.preferences,
            true,
        )?;
        let request = self.request(
            if submit.is_some() { "submit" } else { "view" },
            submit.map(|s| s.0),
            submit.map(|s| s.1),
        )?;
        let bytes = run_process(&self.plugin, &request, cancel)?;
        let screen: Screen =
            serde_json::from_slice(&bytes).map_err(|e| format!("Invalid plugin view: {e}"))?;
        if !required_text(screen.title(), 200) {
            return Err("View needs a short title.".into());
        }
        match &screen {
            Screen::Search {
                query,
                placeholder,
                fields,
                action_id,
                submit_label,
                items,
                markdown,
                ..
            } => {
                crate::plugin_form::validate_fields(fields)?;
                if query.len() > 16 * 1024
                    || !required_text(placeholder, 200)
                    || !required_text(action_id, 200)
                    || !required_text(submit_label, 100)
                    || fields.len() > 4
                    || fields
                        .iter()
                        .any(|f| !matches!(f.kind, crate::plugin_form::FieldType::Select))
                    || markdown.len() > 256 * 1024
                {
                    return Err(
                        "Search views need a short query, labels, and at most four select fields."
                            .into(),
                    );
                }
                self.results(items.clone())?;
            }
            Screen::Chat {
                view_id,
                messages,
                draft,
                action_id,
                actions,
                ..
            } => {
                if view_id.as_ref().is_some_and(|id| !required_text(id, 200))
                    || draft.len() > 16 * 1024
                    || !required_text(action_id, 200)
                    || messages.len() > 40
                    || messages.iter().map(|m| m.content.len()).sum::<usize>() > 128 * 1024
                    || messages
                        .iter()
                        .any(|m| !required_text(&m.content, 64 * 1024))
                {
                    return Err("Chat contains invalid or excessive messages.".into());
                }
                self.results(actions.clone())?;
            }
            Screen::List { items, .. } => {
                self.results(items.clone())?;
            }
            Screen::Detail {
                markdown, actions, ..
            } => {
                self.results(actions.clone())?;
                if markdown.len() > 256 * 1024 {
                    return Err("Detail exceeds 256 KiB.".into());
                }
            }
            Screen::Form {
                fields,
                action_id,
                submit_label,
                ..
            } => {
                crate::plugin_form::validate_fields(fields)?;
                if fields
                    .iter()
                    .any(|field| matches!(field.kind, crate::plugin_form::FieldType::Secret))
                {
                    return Err(
                        "Secret fields belong in plugin preferences, not view forms.".into(),
                    );
                }
                if !required_text(action_id, 200) || !required_text(submit_label, 100) {
                    return Err("Form needs action_id and submit_label.".into());
                }
            }
        }
        Ok(screen)
    }

    pub fn execute(&self, cancel: &AtomicBool) -> Result<Vec<SearchResult>, String> {
        if self.query.len() > MAX_QUERY {
            return Err("Plugin query exceeds 16 KiB.".into());
        }
        crate::plugin_form::values(
            &self.plugin.manifest.preferences,
            &self.plugin.preferences,
            true,
        )?;
        let request = self.request("query", None, None)?;
        let bytes = run_process(&self.plugin, &request, cancel)?;
        let response: Response =
            serde_json::from_slice(&bytes).map_err(|e| format!("Invalid plugin response: {e}"))?;
        self.results(response.items)
    }

    pub fn results(&self, items: Vec<Item>) -> Result<Vec<SearchResult>, String> {
        if items.len() > MAX_ITEMS {
            return Err("Plugin returned more than 50 items.".into());
        }
        let mut ids = HashSet::new();
        let mut results = Vec::new();
        for item in items {
            if !required_text(&item.id, 200)
                || !required_text(&item.title, 500)
                || item.subtitle.len() > 2000
                || !ids.insert(item.id)
            {
                return Err("Plugin items need unique ids, titles, and short subtitles.".into());
            }
            let action = match item.action {
                Action::View { view_id } => {
                    if !required_text(&view_id, 200) {
                        return Err("Invalid view_id.".into());
                    }
                    let mut query = self.clone();
                    query.view_id = Some(view_id);
                    ResultAction::OpenPluginView(query)
                }
                Action::Copy { text } => ResultAction::Copy(text),
                Action::OpenUrl { url } => {
                    let parsed = url::Url::parse(&url).map_err(|_| "Invalid plugin URL.")?;
                    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
                        return Err("Plugin URLs must use http or https.".into());
                    }
                    ResultAction::Run(Arc::new(move || {
                        crate::applications::open_target(&url, false)
                    }))
                }
                Action::Run { action_id } => {
                    if !required_text(&action_id, 200) {
                        return Err("Invalid plugin action_id.".into());
                    }
                    let invocation = self.clone();
                    ResultAction::Run(Arc::new(move || {
                        let request = invocation
                            .request("action", Some(&action_id), None)
                            .map_err(io::Error::other)?;
                        run_process(&invocation.plugin, &request, &AtomicBool::new(false))
                            .map(|_| ())
                            .map_err(io::Error::other)
                    }))
                }
            };
            results.push(
                result(
                    item.title,
                    format!("{} · {}", self.plugin.manifest.name, item.subtitle),
                    450,
                    action,
                )
                .with_usage_id(command_usage_id(&self.plugin.manifest.id, &self.command)),
            );
        }
        Ok(results)
    }
}

pub fn notice(message: impl Into<String>) -> SearchResult {
    result(message.into(), "Plugin".into(), 0, ResultAction::Info)
}

fn command_usage_id(plugin: &str, command: &str) -> String {
    format!("plugin:{plugin}:{command}")
}

fn result(title: String, subtitle: String, score: u32, action: ResultAction) -> SearchResult {
    SearchResult {
        title,
        subtitle,
        icon: None,
        symbol: Symbol::Terminal,
        kind: "Plugin",
        score,
        usage_id: None,
        usage: Default::default(),
        action,
    }
}

/// Cancels background work when a launcher task is replaced or its view closes.
#[derive(Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn token(&self) -> Arc<AtomicBool> {
        self.0.clone()
    }
}
impl Drop for Cancellation {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        // Also terminate descendants that inherited the plugin's pipes.
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

fn nonblocking(fd: &impl AsRawFd) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags == -1
        || unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1
    {
        return Err(io::Error::last_os_error().to_string());
    }
    Ok(())
}

fn drain(reader: &mut impl Read, bytes: &mut Vec<u8>, limit: usize) -> Result<bool, String> {
    let mut buffer = [0; 4096];
    // Bound work per poll so a writer cannot starve cancellation and deadlines.
    for _ in 0..16 {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                if bytes.len() + count > limit {
                    return Err("Plugin output exceeds size limit.".into());
                }
                bytes.extend_from_slice(&buffer[..count]);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(false)
}

fn run_process(
    plugin: &Plugin,
    request: &Request<'_>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    run_process_inner(plugin, request, cancel).map_err(|mut error| {
        for field in &plugin.manifest.preferences {
            if matches!(field.kind, crate::plugin_form::FieldType::Secret) {
                if let Some(secret) = request
                    .preferences
                    .get(&field.id)
                    .and_then(serde_json::Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    error = error.replace(secret, "[redacted]");
                }
            }
        }
        error
    })
}

fn run_process_inner(
    plugin: &Plugin,
    request: &Request<'_>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Plugin query cancelled.".into());
    }
    let mut input = serde_json::to_vec(request).map_err(|e| e.to_string())?;
    input.push(b'\n');
    let program = &plugin.manifest.entrypoint[0];
    let executable = if Path::new(program).is_relative() && program.contains('/') {
        plugin.directory.join(program)
    } else {
        PathBuf::from(program)
    };
    let mut command = Command::new(executable);
    if plugin.directory.join(".turan-install.json").is_file() {
        command.env(
            "TURAN_PLUGIN_DATA_DIR",
            crate::plugin_install::data_directory(&plugin.directory),
        );
    } else {
        command.env_remove("TURAN_PLUGIN_DATA_DIR");
    }
    // GUI apps don't inherit an interactive shell's PATH. No shell expansion is used.
    let mut paths = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
    ];
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path).filter(|p| p.is_absolute()));
    }
    paths.extend(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from));
    command
        .args(&plugin.manifest.entrypoint[1..])
        .current_dir(&plugin.directory)
        .env(
            "PATH",
            std::env::join_paths(paths).map_err(|e| e.to_string())?,
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut process = Process(
        command
            .spawn()
            .map_err(|e| format!("Couldn't start {}: {e}", plugin.manifest.name))?,
    );
    let mut stdin = process.0.stdin.take();
    let mut stdout = process.0.stdout.take().ok_or("Missing plugin stdout.")?;
    let mut stderr = process.0.stderr.take().ok_or("Missing plugin stderr.")?;
    nonblocking(stdin.as_ref().ok_or("Missing plugin stdin.")?)?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let mut written = 0;
    let mut output = Vec::new();
    let mut errors = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(plugin.manifest.timeout_ms);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Plugin query cancelled.".into());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{} timed out after {} ms.",
                plugin.manifest.name, plugin.manifest.timeout_ms
            ));
        }
        if let Some(pipe) = &mut stdin {
            match pipe.write(&input[written..]) {
                Ok(count) => written += count,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(format!("Couldn't send plugin request: {error}")),
            }
            if written == input.len() {
                stdin.take();
            }
        }
        let output_done = drain(&mut stdout, &mut output, MAX_OUTPUT)?;
        let errors_done = drain(&mut stderr, &mut errors, MAX_STDERR)?;
        if let Some(status) = process.0.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                return Err(format!(
                    "{} exited with {status}: {}",
                    plugin.manifest.name,
                    String::from_utf8_lossy(&errors).trim()
                ));
            }
            if output_done && errors_done {
                return Ok(output);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::{TempDir, tempdir};

    fn manifest(id: &str, keyword: &str) -> serde_json::Value {
        json!({"api_version": 1, "id": id, "name": "Fixture", "version": "1.0.0",
            "entrypoint": ["/bin/sh", "plugin.sh"], "timeout_ms": 500,
            "commands": [{"id": "search", "title": "Fixture search", "keyword": keyword}]})
    }

    fn install(root: &Path, name: &str, value: serde_json::Value) -> PathBuf {
        let directory = root.join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("turan-plugin.json"),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
        directory
    }

    fn fixture(script: &str, response: serde_json::Value) -> (TempDir, PluginQuery) {
        let root = tempdir().unwrap();
        let directory = install(root.path(), "fixture", manifest("fixture", "fixture"));
        fs::write(directory.join("plugin.sh"), script).unwrap();
        fs::write(
            directory.join("response.json"),
            serde_json::to_vec(&response).unwrap(),
        )
        .unwrap();
        let mut plugins = discover(root.path()).plugins;
        let plugin = plugins.pop().unwrap();
        (
            root,
            PluginQuery {
                plugin,
                command: "search".into(),
                query: "Ada ; $(ignored)\n你好".into(),
                view_id: None,
            },
        )
    }

    #[test]
    fn discovery_never_executes_and_isolates_invalid_manifests_and_conflicts() {
        let root = tempdir().unwrap();
        let directory = install(root.path(), "a", manifest("fixture", "fixture"));
        fs::write(directory.join("plugin.sh"), "touch executed").unwrap();
        install(root.path(), "b", manifest("other", "fixture"));
        install(root.path(), "c", json!({"api_version": 9}));
        let catalog = discover(root.path());
        assert_eq!(catalog.plugins.len(), 1);
        assert_eq!(catalog.errors.len(), 2);
        assert!(!catalog.plugins[0].enabled);
        assert!(!directory.join("executed").exists());
    }

    #[test]
    fn non_regular_manifests_cannot_block_discovery() {
        let root = tempdir().unwrap();
        let directory = root.path().join("fixture");
        fs::create_dir_all(&directory).unwrap();
        let path = std::ffi::CString::new(
            directory
                .join("turan-plugin.json")
                .as_os_str()
                .as_encoded_bytes(),
        )
        .unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let catalog = discover(root.path());
        assert!(catalog.plugins.is_empty());
        assert!(catalog.errors[0].contains("regular file"));
    }

    #[test]
    fn validates_versions_keywords_entrypoints_and_bounded_manifests() {
        for value in [
            {
                let mut v = manifest("fixture", "fixture");
                v["api_version"] = json!(2);
                v
            },
            {
                let mut v = manifest("fixture", "two words");
                v["timeout_ms"] = json!(0);
                v
            },
            {
                let mut v = manifest("fixture", "fixture");
                v["entrypoint"] = json!([]);
                v
            },
            {
                let mut v = manifest("fixture", "fixture");
                v["commands"][0]["id"] = json!("");
                v
            },
        ] {
            assert!(validate_manifest(&serde_json::from_value(value).unwrap()).is_err());
        }
        assert!(read_limited(&b"oversized"[..], 3).is_err());
        let mut value = manifest("fixture", "fixture");
        value["unknown"] = json!(true);
        assert!(serde_json::from_value::<Manifest>(value).is_err());
    }

    #[test]
    fn enablement_persists_and_disabled_plugins_do_not_route_queries() {
        let root = tempdir().unwrap();
        install(root.path(), "fixture", manifest("fixture", "fixture"));
        let database = root.path().join("settings.sqlite3");
        let mut plugins = Plugins {
            root: root.path().into(),
            database: open_database(&database),
            search: PluginSearch::default(),
        };
        plugins.reload();
        assert!(plugins.provider().query("fixture Ada").is_none());
        plugins.set_enabled("fixture", true).unwrap();
        let query = plugins.provider().query("FIXTURE Ada Lovelace").unwrap();
        assert_eq!(query.command, "search");
        assert_eq!(query.query, "Ada Lovelace");
        assert!(plugins.provider().query("fixturex Ada").is_none());
        let mut listed = Vec::new();
        plugins.provider().search("Fixture", &mut listed);
        assert_eq!(listed.len(), 1);
        assert!(matches!(
            listed[0].action,
            ResultAction::CompletePluginCommand(_)
        ));
        drop(plugins);
        let mut reopened = Plugins {
            root: root.path().into(),
            database: open_database(&database),
            search: PluginSearch::default(),
        };
        reopened.reload();
        assert!(reopened.provider().query("fixture").is_some());
        reopened.set_enabled("fixture", false).unwrap();
        reopened.reload();
        assert!(reopened.provider().query("fixture").is_none());
    }

    #[test]
    fn query_protocol_preserves_input_and_runs_action_only_on_selection() {
        let response = json!({"items": [
            {"id": "copy", "title": "Copy", "action": {"type": "copy", "text": "你好"}},
            {"id": "url", "title": "Docs", "action": {"type": "open_url", "url": "https://example.com/"}},
            {"id": "run", "title": "Save", "action": {"type": "run", "action_id": "save"}}
        ]});
        let script = "cat > request.json\nif /usr/bin/grep -q '\"type\":\"action\"' request.json; then touch selected; else cat response.json; fi\n";
        let (_root, query) = fixture(script, response);
        let results = query.execute(&AtomicBool::new(false)).unwrap();
        let request: serde_json::Value =
            serde_json::from_slice(&fs::read(query.plugin.directory.join("request.json")).unwrap())
                .unwrap();
        assert_eq!(
            request,
            json!({"api_version":1,"type":"query","command":"search","query":query.query,"preferences":{}})
        );
        assert!(matches!(&results[0].action, ResultAction::Copy(text) if text == "你好"));
        assert!(matches!(&results[1].action, ResultAction::Run(_)));
        assert!(!query.plugin.directory.join("selected").exists());
        if let ResultAction::Run(action) = &results[2].action {
            action().unwrap();
        } else {
            panic!("missing action");
        }
        assert!(query.plugin.directory.join("selected").exists());
        let request: serde_json::Value =
            serde_json::from_slice(&fs::read(query.plugin.directory.join("request.json")).unwrap())
                .unwrap();
        assert_eq!(request["type"], "action");
        assert_eq!(request["action_id"], "save");
    }

    #[test]
    fn rejects_invalid_responses_urls_duplicate_items_and_excess_results() {
        for response in [
            json!({"items":[{"id":"1","title":"Bad","action":{"type":"open_url","url":"file:///etc/hosts"}}]}),
            json!({"items":[{"id":"1","title":"Bad","action":{"type":"shell","command":"echo"}}]}),
            json!({"items":[{"id":"1","title":"A","action":{"type":"copy","text":"a"}},{"id":"1","title":"B","action":{"type":"copy","text":"b"}}]}),
            json!({"items":(0..51).map(|id| json!({"id":id.to_string(),"title":"A","action":{"type":"copy","text":"a"}})).collect::<Vec<_>>()}),
            json!({"bad":true}),
        ] {
            let (_root, query) = fixture("cat > /dev/null\ncat response.json\n", response);
            assert!(query.execute(&AtomicBool::new(false)).is_err());
        }
        let (_root, query) = fixture("cat > /dev/null\nprintf 'not json'\n", json!({}));
        assert!(
            query
                .execute(&AtomicBool::new(false))
                .err()
                .unwrap()
                .contains("Invalid plugin response")
        );
    }

    #[test]
    fn contains_process_errors_and_enforces_deadlines_and_output_limits() {
        for (script, expected) in [
            ("cat > /dev/null\necho broken >&2\nexit 7\n", "broken"),
            ("cat > /dev/null\nsleep 5\n", "timed out"),
            ("cat > /dev/null\n/usr/bin/yes x\n", "size limit"),
            ("cat > /dev/null\n/usr/bin/yes x >&2\n", "size limit"),
            ("sleep 5\n", "timed out"),
        ] {
            let (_root, mut query) = fixture(script, json!({}));
            query.plugin.manifest.timeout_ms = if script.contains("yes") { 1000 } else { 100 };
            let start = Instant::now();
            assert!(
                query
                    .execute(&AtomicBool::new(false))
                    .err()
                    .unwrap()
                    .contains(expected)
            );
            assert!(start.elapsed() < Duration::from_secs(2));
        }
    }

    #[test]
    fn reports_missing_runtime_and_rejects_large_queries_before_spawning() {
        let (_root, mut query) = fixture("touch executed\n", json!({"items": []}));
        query.query = "x".repeat(MAX_QUERY + 1);
        assert!(
            query
                .execute(&AtomicBool::new(false))
                .err()
                .unwrap()
                .contains("16 KiB")
        );
        assert!(!query.plugin.directory.join("executed").exists());
        query.query.clear();
        query.plugin.manifest.entrypoint[0] = "/missing/turan-test-runtime".into();
        assert!(
            query
                .execute(&AtomicBool::new(false))
                .err()
                .unwrap()
                .contains("Couldn't start")
        );
    }

    #[test]
    fn timeout_handles_full_stdin_pipe_and_descendants_holding_stdout() {
        for script in ["sleep 5\n", "cat > /dev/null\nsleep 5 &\nexit 0\n"] {
            let (_root, mut query) = fixture(script, json!({}));
            query.query = "x".repeat(MAX_QUERY);
            query.plugin.manifest.timeout_ms = 100;
            let start = Instant::now();
            assert!(
                query
                    .execute(&AtomicBool::new(false))
                    .err()
                    .unwrap()
                    .contains("timed out")
            );
            assert!(start.elapsed() < Duration::from_secs(2));
        }
    }

    #[test]
    fn command_manifests_opt_into_native_screens() {
        let root = tempdir().unwrap();
        let mut value = manifest("fixture", "fixture");
        value["commands"][0]["view_id"] = json!("dashboard");
        install(root.path(), "fixture", value.clone());
        let mut catalog = discover(root.path());
        catalog.plugins[0].enabled = true;
        let provider = PluginSearch(Rc::new(RefCell::new(catalog)));
        let mut results = Vec::new();
        provider.search("fixture", &mut results);
        match &results[0].action {
            ResultAction::OpenPluginView(query) => {
                assert_eq!(query.view_id.as_deref(), Some("dashboard"));
                assert_eq!(query.command, "search");
            }
            _ => panic!("expected native screen"),
        }
        value["commands"][0]["view_id"] = json!("");
        assert!(validate_manifest(&serde_json::from_value(value).unwrap()).is_err());
    }

    #[test]
    fn preferences_are_validated_persisted_and_isolated_per_plugin() {
        let root = tempdir().unwrap();
        for id in ["first", "second"] {
            let mut value = manifest(id, id);
            value["preferences"] = json!([{"id":"greeting","label":"Greeting","type":"text","required":true,"default":"Hello"}]);
            install(root.path(), id, value);
        }
        let path = root.path().join("settings.sqlite3");
        let mut plugins = Plugins {
            root: root.path().into(),
            database: open_database(&path),
            search: PluginSearch::default(),
        };
        plugins.reload();
        assert!(
            plugins
                .save_preferences(
                    "first",
                    &serde_json::from_value(json!({"greeting":""})).unwrap()
                )
                .is_err()
        );
        plugins
            .save_preferences(
                "first",
                &serde_json::from_value(json!({"greeting":"Merhaba"})).unwrap(),
            )
            .unwrap();
        plugins.reload();
        assert_eq!(
            plugins.entries()[0].preferences["greeting"],
            json!("Merhaba")
        );
        assert_eq!(plugins.entries()[1].preferences["greeting"], json!("Hello"));
        drop(plugins);
        let mut reopened = Plugins {
            root: root.path().into(),
            database: open_database(&path),
            search: PluginSearch::default(),
        };
        reopened.reload();
        assert_eq!(
            reopened.entries()[0].preferences["greeting"],
            json!("Merhaba")
        );
    }

    #[test]
    fn views_and_form_submissions_use_the_versioned_protocol() {
        let (_root, mut query) = fixture(
            "cat > request.json\ncat response.json\n",
            json!({"type":"list","title":"Home","items":[{"id":"details","title":"Open details","action":{"type":"view","view_id":"details"}}]}),
        );
        query.view_id = Some("root".into());
        query
            .plugin
            .preferences
            .insert("greeting".into(), json!("Merhaba"));
        let screen = query.screen(None, &AtomicBool::new(false)).unwrap();
        if let Screen::List { items, .. } = screen {
            let results = query.results(items).unwrap();
            assert!(matches!(results[0].action, ResultAction::OpenPluginView(_)));
        } else {
            panic!("expected list");
        }
        let response = query.plugin.directory.join("response.json");
        fs::write(&response,serde_json::to_vec(&json!({"type":"form","title":"Compose","fields":[{"id":"name","label":"Name","type":"text","required":true}],"action_id":"save","submit_label":"Save"})).unwrap()).unwrap();
        assert!(matches!(
            query.screen(None, &AtomicBool::new(false)).unwrap(),
            Screen::Form { .. }
        ));
        fs::write(
            &response,
            serde_json::to_vec(&json!({"type":"detail","title":"Done","markdown":"# Saved"}))
                .unwrap(),
        )
        .unwrap();
        let values = serde_json::from_value(json!({"name":"Ada"})).unwrap();
        assert!(matches!(
            query
                .screen(Some(("save", &values)), &AtomicBool::new(false))
                .unwrap(),
            Screen::Detail { .. }
        ));
        let request: serde_json::Value =
            serde_json::from_slice(&fs::read(query.plugin.directory.join("request.json")).unwrap())
                .unwrap();
        assert_eq!(request["type"], json!("submit"));
        assert_eq!(request["view_id"], json!("root"));
        assert_eq!(request["action_id"], json!("save"));
        assert_eq!(request["values"]["name"], json!("Ada"));
        assert_eq!(request["preferences"]["greeting"], json!("Merhaba"));
    }

    #[test]
    fn malformed_views_are_rejected_before_rendering() {
        for screen in [
            json!({"type":"html","title":"Bad"}),
            json!({"type":"detail","title":"","markdown":"x"}),
            json!({"type":"form","title":"Bad","fields":[{"id":"n","label":"N","type":"number","default":"wrong"}],"action_id":"save","submit_label":"Save"}),
            json!({"type":"list","title":"Bad","items":[{"id":"x","title":"Bad","action":{"type":"view","view_id":""}}]}),
        ] {
            let (_root, query) = fixture("cat > /dev/null\ncat response.json\n", screen);
            assert!(query.screen(None, &AtomicBool::new(false)).is_err());
        }
    }

    #[test]
    fn secret_preferences_use_keychain_storage_and_never_preferences_json() {
        use crate::plugin_secrets::{MemoryStore, SecretStore};
        let root = tempdir().unwrap();
        let mut manifest = manifest("secret-plugin", "secret-plugin");
        manifest["preferences"] = json!([{"id":"api_key","label":"API key","type":"secret","required":true},{"id":"label","label":"Label","type":"text","default":"Example"}]);
        let directory = install(root.path(), "secret-plugin", manifest)
            .canonicalize()
            .unwrap();
        let path = root.path().join("prefs.sqlite3");
        let mut plugins = Plugins {
            root: root.path().into(),
            database: open_database(&path),
            search: PluginSearch::default(),
        };
        let store = MemoryStore(Default::default());
        plugins.reload();
        plugins.set_enabled("secret-plugin", true).unwrap();
        assert!(
            plugins
                .save_preferences_using("secret-plugin", &Default::default(), &store)
                .is_err()
        );
        plugins
            .save_preferences_using(
                "secret-plugin",
                &serde_json::from_value(json!({"api_key":"fake-secret-123"})).unwrap(),
                &store,
            )
            .unwrap();
        let raw: String = plugins
            .database
            .as_ref()
            .unwrap()
            .query_row("SELECT value FROM plugin_preferences", [], |row| row.get(0))
            .unwrap();
        assert!(!raw.contains("fake-secret-123"));
        assert!(!raw.contains("api_key"));
        assert!(!plugins.entries()[0].preferences.contains_key("api_key"));
        let query = plugins.provider().query("secret-plugin hello").unwrap();
        assert_eq!(
            query.runtime_preferences(&store).unwrap()["api_key"],
            json!("fake-secret-123")
        );
        assert!(
            store
                .read("other-plugin", &directory, "api_key")
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .read("secret-plugin", &directory.join("moved"), "api_key")
                .unwrap()
                .is_none()
        );
        plugins
            .save_preferences_using(
                "secret-plugin",
                &serde_json::from_value(json!({"api_key":""})).unwrap(),
                &store,
            )
            .unwrap();
        assert_eq!(
            store
                .read("secret-plugin", &directory, "api_key")
                .unwrap()
                .unwrap(),
            "fake-secret-123"
        );
        plugins
            .save_preferences_using(
                "secret-plugin",
                &serde_json::from_value(json!({"api_key":null})).unwrap(),
                &store,
            )
            .unwrap();
        assert!(
            store
                .read("secret-plugin", &directory, "api_key")
                .unwrap()
                .is_none()
        );
        assert!(query.runtime_preferences(&store).is_err());
    }

    #[test]
    fn failed_preferences_save_restores_previous_secret() {
        use crate::plugin_secrets::{MemoryStore, SecretStore};
        let root = tempdir().unwrap();
        let mut manifest = manifest("fixture", "fixture");
        manifest["preferences"] = json!([{"id":"api_key","label":"API key","type":"secret"}]);
        let directory = install(root.path(), "fixture", manifest)
            .canonicalize()
            .unwrap();
        let mut plugins = Plugins {
            root: root.path().into(),
            database: open_database(&root.path().join("prefs.sqlite3")),
            search: PluginSearch::default(),
        };
        let store = MemoryStore(Default::default());
        plugins.reload();
        store
            .write("fixture", &directory, "api_key", Some("old-fake-secret"))
            .unwrap();
        plugins
            .database
            .as_ref()
            .unwrap()
            .execute("DROP TABLE plugin_preferences", [])
            .unwrap();
        assert!(
            plugins
                .save_preferences_using(
                    "fixture",
                    &serde_json::from_value(json!({"api_key":"new-fake-secret"})).unwrap(),
                    &store
                )
                .is_err()
        );
        assert_eq!(
            store
                .read("fixture", &directory, "api_key")
                .unwrap()
                .unwrap(),
            "old-fake-secret"
        );
    }

    #[test]
    fn plugin_errors_redact_declared_secrets() {
        let (_root, mut query) = fixture("cat >&2\nexit 1\n", json!({}));
        query.plugin.manifest.preferences =
            serde_json::from_value(json!([{"id":"api_key","label":"API key","type":"secret"}]))
                .unwrap();
        let request = Request {
            api_version: 1,
            kind: "query",
            command: "search",
            query: "test",
            action_id: None,
            view_id: None,
            values: None,
            preferences: serde_json::from_value(json!({"api_key":"fake-redacted-secret"})).unwrap(),
        };
        let error = run_process(&query.plugin, &request, &AtomicBool::new(false))
            .err()
            .unwrap();
        assert!(error.contains("[redacted]"));
        assert!(!error.contains("fake-redacted-secret"));
    }

    #[test]
    fn chat_screens_and_detail_actions_are_validated_before_rendering() {
        let (_root, query) = fixture(
            "cat > /dev/null\ncat response.json\n",
            json!({"type":"chat","title":"Chat","action_id":"send","draft":"Hello","messages":[{"role":"user","content":"Hello"},{"role":"assistant","content":"Hi"}],"actions":[{"id":"copy","title":"Copy","action":{"type":"copy","text":"Hi"}}]}),
        );
        assert!(matches!(
            query.screen(None, &AtomicBool::new(false)).unwrap(),
            Screen::Chat { .. }
        ));
        for response in [
            json!({"type":"chat","title":"Bad","action_id":"send","messages":[{"role":"system","content":"bad"}]}),
            json!({"type":"detail","title":"Bad","markdown":"body","actions":[{"id":"bad","title":"Bad","action":{"type":"open_url","url":"file:///etc/hosts"}}]}),
            json!({"type":"form","title":"Bad","action_id":"send","submit_label":"Send","fields":[{"id":"key","label":"Key","type":"secret"}]}),
        ] {
            fs::write(
                query.plugin.directory.join("response.json"),
                serde_json::to_vec(&response).unwrap(),
            )
            .unwrap();
            assert!(query.screen(None, &AtomicBool::new(false)).is_err());
        }
    }

    #[test]
    fn search_screen_protocol_accepts_controls_and_rejects_invalid_layouts() {
        let mut screen = json!({"type":"search","title":"Translate","query":"Hello 你好","placeholder":"Type text","action_id":"translate","submit_label":"Translate","fields":[{"id":"target","label":"To","type":"select","default":"tr","choices":[{"label":"Turkish","value":"tr"}]}],"items":[{"id":"copy","title":"Merhaba","action":{"type":"copy","text":"Merhaba"}}]});
        let (_root, query) = fixture("cat > /dev/null\ncat response.json\n", screen.clone());
        assert!(matches!(
            query.screen(None, &AtomicBool::new(false)).unwrap(),
            Screen::Search { .. }
        ));
        screen["fields"][0]["type"] = json!("text");
        screen["fields"][0]["choices"] = json!([]);
        fs::write(
            query.plugin.directory.join("response.json"),
            serde_json::to_vec(&screen).unwrap(),
        )
        .unwrap();
        assert!(query.screen(None, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn shipped_plugin_manifests_match_the_host_schema() {
        let manifest: Manifest = serde_json::from_str(include_str!(
            "../examples/plugins/hello-turan/turan-plugin.json"
        ))
        .unwrap();
        validate_manifest(&manifest).unwrap();
    }

    #[test]
    fn dropping_cancellation_stops_running_process_and_its_descendants() {
        let (_root, query) = fixture(
            "cat > /dev/null\n(sleep 1; touch leaked) &\ntouch started\nwait\n",
            json!({}),
        );
        let directory = query.plugin.directory.clone();
        let cancellation = Cancellation::default();
        let token = cancellation.token();
        let worker = std::thread::spawn(move || query.execute(&token).err().unwrap());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !directory.join("started").exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(cancellation);
        assert!(worker.join().unwrap().contains("cancelled"));
        std::thread::sleep(Duration::from_millis(1100));
        assert!(!directory.join("leaked").exists());
    }
    #[test]
    fn plugin_command_ranking_persists_and_survives_renames_without_title_collisions() {
        use crate::search::search_with_usage;
        use crate::usage::{UsageStore, now_ms};
        let root = tempdir().unwrap();
        let mut deepseek = manifest("turan.deepseek", "deepseek");
        deepseek["commands"] = json!([
            {"id":"chat","title":"DeepSeek Chat","keyword":"deepseek","view_id":"chat"},
            {"id":"translate","title":"DeepSeek Translate","keyword":"ai-translate","view_id":"translate"}
        ]);
        let directory = install(root.path(), "deepseek", deepseek.clone());
        let mut other = manifest("another.plugin", "other-chat");
        other["commands"][0]["title"] = json!("DeepSeek Chat");
        install(root.path(), "other", other);
        let providers = || {
            let mut catalog = discover(root.path());
            assert!(catalog.errors.is_empty());
            for plugin in &mut catalog.plugins {
                plugin.enabled = true;
            }
            vec![
                Box::new(PluginSearch(Rc::new(RefCell::new(catalog)))) as Box<dyn SearchProvider>,
                Box::new(crate::calendar::CalendarCommand),
            ]
        };
        let database = root.path().join("usage.sqlite3");
        let store = UsageStore::open(&database).unwrap();
        let results = search_with_usage(&providers(), "", Some(&store));
        let chat = results
            .iter()
            .find(|result| {
                result.command_usage_id().as_deref() == Some("plugin:turan.deepseek:chat")
            })
            .unwrap();
        let calendar = results
            .iter()
            .find(|result| result.title == "Calendar")
            .unwrap();
        let now = now_ms();
        for _ in 0..5 {
            store
                .record_launch(&chat.command_usage_id().unwrap(), now - 1000)
                .unwrap();
        }
        store
            .record_launch(&calendar.command_usage_id().unwrap(), now)
            .unwrap();
        drop(store);
        let reopened = UsageStore::open(&database).unwrap();
        let ranked = search_with_usage(&providers(), "", Some(&reopened));
        assert_eq!(
            ranked[0].command_usage_id().as_deref(),
            Some("plugin:turan.deepseek:chat")
        );
        for result in ranked.iter().filter(|result| {
            result.kind == "Plugin"
                && result.command_usage_id().as_deref() != Some("plugin:turan.deepseek:chat")
        }) {
            assert_eq!(result.usage.score_at(now), 0.);
        }
        assert_eq!(
            search_with_usage(&providers(), "deepseek translate", Some(&reopened))[0].title,
            "DeepSeek Translate"
        );
        deepseek["version"] = json!("2.0.0");
        deepseek["commands"][0]["title"] = json!("Ask DeepSeek");
        deepseek["commands"][0]["keyword"] = json!("ask-ai");
        fs::write(
            directory.join("turan-plugin.json"),
            serde_json::to_vec(&deepseek).unwrap(),
        )
        .unwrap();
        let renamed = search_with_usage(&providers(), "", Some(&reopened));
        assert_eq!(renamed[0].title, "Ask DeepSeek");
        assert_eq!(renamed[0].command_usage_id(), chat.command_usage_id());
        assert!(!directory.join("executed").exists());
    }
    #[test]
    fn keyword_and_dynamic_plugin_results_share_command_usage_identity() {
        let (_root, mut query) = fixture("touch executed", json!({}));
        query.plugin.enabled = true;
        let provider = PluginSearch(Rc::new(RefCell::new(Catalog {
            plugins: vec![query.plugin.clone()],
            errors: Vec::new(),
        })));
        let mut commands = Vec::new();
        provider.search("", &mut commands);
        assert!(matches!(
            commands[0].action,
            ResultAction::CompletePluginCommand(_)
        ));
        let key = commands[0].command_usage_id().unwrap();
        for text in ["private translation input", "different input"] {
            query.query = text.into();
            let items=serde_json::from_value(json!([
                {"id":"copy","title":text,"action":{"type":"copy","text":text}},
                {"id":"open","title":"Open conversation","action":{"type":"view","view_id":"conversation/123"}}
            ])).unwrap();
            for result in query.results(items).unwrap() {
                assert_eq!(result.command_usage_id().as_ref(), Some(&key));
            }
            assert!(!key.contains(text));
        }
        assert!(
            notice("Plugin request failed")
                .with_usage_id(key)
                .command_usage_id()
                .is_none()
        );
        assert!(!query.plugin.directory.join("executed").exists());
    }
}
