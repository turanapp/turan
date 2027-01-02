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
    #[serde(default)]
    pub volatile_session: bool,
    #[serde(default)]
    pub interactive_auth: bool,
    #[serde(default)]
    pub read_only_views: Vec<String>,
    #[serde(default)]
    pub read_only_actions: Vec<String>,
    #[serde(default)]
    pub reuse_encrypted_scratch: bool,
    #[serde(default)]
    pub memory_only_session: bool,
    #[serde(default)]
    pub remember_device: bool,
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
    pub(crate) session: Arc<crate::plugin_security::Session>,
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
        crate::plugin_security::invalidate_all();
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
                                plugin.session.invalidate();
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
            let key = crate::plugin_secrets::storage_key(field, &values);
            let previous = store.read(id, &plugin.directory, &key)?;
            let old_key = crate::plugin_secrets::storage_key(field, &plugin.preferences);
            let scope_changed = old_key != key;
            if field.required && scope_changed && value.as_str().is_none_or(str::is_empty) {
                return Err(format!(
                    "Re-enter {} after changing its server or account.",
                    field.label
                ));
            }
            if scope_changed {
                let old = store.read(id, &plugin.directory, &old_key)?;
                updates.push((old_key, old, None));
            }
            if !field.secret_scope.is_empty() {
                let legacy = store.read(id, &plugin.directory, &field.id)?;
                if legacy.is_some() {
                    updates.push((field.id.clone(), legacy, None));
                }
            }
            if scope_changed && !field.required && value.as_str().is_none_or(str::is_empty) {
                // Optional API auth must not become mandatory for password login.
                // Drop both scopes rather than reusing any target credential.
                updates.push((key, previous, None));
                continue;
            }
            match value {
                serde_json::Value::Null => updates.push((key.clone(), previous, None)),
                serde_json::Value::String(value) if !value.is_empty() => {
                    updates.push((key.clone(), previous, Some(value)))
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
        plugin.session.invalidate();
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
        if !enabled {
            plugin.session.invalidate();
        }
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
    if (manifest.memory_only_session || manifest.remember_device) && !manifest.volatile_session {
        return Err(
            "Memory-only sessions and device credentials require volatile sessions.".into(),
        );
    }
    if manifest.remember_device && !manifest.interactive_auth {
        return Err("Device credentials require interactive authentication.".into());
    }
    if manifest.interactive_auth && !manifest.volatile_session {
        return Err("Interactive authentication requires volatile sessions.".into());
    }
    if !manifest.volatile_session && manifest.preferences.iter().any(|field| field.unlock_only) {
        return Err("Unlock-only credentials require volatile sessions.".into());
    }
    if manifest
        .preferences
        .iter()
        .any(|field| matches!(field.kind, crate::plugin_form::FieldType::Password))
    {
        return Err(
            "Password fields are transient form inputs. Use secret for preferences.".into(),
        );
    }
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
                session: crate::plugin_security::Session::new(),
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
                                    lock_session: false,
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
                    lock_session: false,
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
    lock_session: bool,
}

#[derive(Clone, Serialize)]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<crate::plugin_security::Secret>,
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<crate::plugin_security::Secret>,
    #[serde(skip)]
    security_epoch: u64,
    #[serde(skip)]
    security_generation: u64,
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        self.preferences
            .values_mut()
            .for_each(crate::plugin_security::wipe_json);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    items: Vec<Item>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ItemKind {
    Action,
    Password,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    id: String,
    pub title: String,
    #[serde(default)]
    subtitle: String,
    action: Action,
    #[serde(default)]
    pub actions: Vec<Item>,
    #[serde(default)]
    kind: Option<ItemKind>,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Copy { text: String },
    SecureCopy { action_id: String },
    RevealSecret { action_id: String },
    OpenUrl { url: String },
    Run { action_id: String },
    View { view_id: String },
    LockSession { view_id: String },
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
#[serde(deny_unknown_fields)]
pub struct DetailField {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Screen {
    Search {
        title: String,
        expires_at: Option<u64>,
        expiry_view_id: Option<String>,
        #[serde(default)]
        reset_navigation: bool,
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
        #[serde(default)]
        reset_navigation: bool,
        expires_at: Option<u64>,
        expiry_view_id: Option<String>,
        markdown: String,
        #[serde(default)]
        fields: Vec<DetailField>,
        #[serde(default)]
        actions: Vec<Item>,
    },
    Form {
        title: String,
        message: Option<String>,
        expires_at: Option<u64>,
        expiry_view_id: Option<String>,
        #[serde(default)]
        reset_navigation: bool,
        fields: Vec<crate::plugin_form::Field>,
        action_id: String,
        submit_label: String,
    },
}
impl Screen {
    pub fn expiration(&self) -> Option<(u64, &str)> {
        match self {
            Self::Search {
                expires_at: Some(at),
                expiry_view_id: Some(route),
                ..
            }
            | Self::Detail {
                expires_at: Some(at),
                expiry_view_id: Some(route),
                ..
            }
            | Self::Form {
                expires_at: Some(at),
                expiry_view_id: Some(route),
                ..
            } => Some((*at, route)),
            _ => None,
        }
    }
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
    pub fn auth_info(&self) -> Option<crate::plugin_security::AuthInfo> {
        self.plugin.session.auth_info()
    }
    pub fn answer_auth(&self, id: u64, value: String) -> Result<(), String> {
        self.plugin.session.answer_auth(id, value)
    }
    pub fn locks_session(&self) -> bool {
        self.lock_session
    }
    pub fn is_sensitive(&self) -> bool {
        self.plugin.manifest.volatile_session
    }
    pub fn invalidate_session(&self) {
        self.plugin.session.invalidate();
    }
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
        include_unlock_secrets: bool,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let mut values = self.plugin.preferences.clone();
        for field in &self.plugin.manifest.preferences {
            if field.unlock_only && !include_unlock_secrets {
                values.remove(&field.id);
                continue;
            }
            if matches!(field.kind, crate::plugin_form::FieldType::Secret) {
                let value = store
                    .read(
                        &self.plugin.manifest.id,
                        &self.plugin.directory,
                        &crate::plugin_secrets::storage_key(field, &values),
                    )?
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
        let security_epoch = crate::plugin_security::epoch();
        let security_generation = self.plugin.session.generation();
        if self.is_sensitive()
            && (!crate::plugin_security::available() || crate::plugin_security::locked())
        {
            return Err("Secure vault requests are unavailable while the system is locked or security initialization is incomplete.".into());
        }
        Ok(Request {
            api_version: API_VERSION,
            kind,
            command: &self.command,
            query: &self.query,
            action_id,
            preferences: self.runtime_preferences(
                &crate::plugin_secrets::Keychain,
                kind == "submit" && action_id == Some("unlock"),
            )?,
            view_id: self.view_id.as_deref(),
            values,
            session: None,
            device: None,
            security_epoch,
            security_generation,
        })
    }
    fn read_only(&self, kind: &str, action: Option<&str>) -> bool {
        kind == "secure_copy"
            || (kind == "view"
                && self.view_id.as_ref().is_some_and(|route| {
                    self.plugin.manifest.read_only_views.iter().any(|pattern| {
                        if pattern.ends_with(':') {
                            route.starts_with(pattern)
                        } else {
                            route == pattern
                        }
                    })
                }))
            || (kind == "submit"
                && action.is_some_and(|action| {
                    action != "unlock"
                        && self
                            .plugin
                            .manifest
                            .read_only_actions
                            .iter()
                            .any(|name| name == action)
                }))
    }
    pub fn screen(
        &self,
        submit: Option<(&str, &serde_json::Map<String, serde_json::Value>)>,
        cancel: &AtomicBool,
    ) -> Result<Screen, String> {
        // Missing local setup is not a rejected plugin response. Report it
        // without invoking the plugin or retrieving credentials from Keychain.
        if self.is_sensitive()
            && crate::plugin_form::values(
                &self.plugin.manifest.preferences,
                &self.plugin.preferences,
                true,
            )
            .is_err()
        {
            self.invalidate_session();
            return Err(format!(
                "Open Settings → Plugins → {} → Configure and complete the required login settings.",
                self.plugin.manifest.name
            ));
        }
        let result = self.screen_inner(submit, cancel);
        if self.is_sensitive()
            && result.is_err()
            && !(cancel.load(Ordering::SeqCst)
                && self.read_only(
                    if submit.is_some() { "submit" } else { "view" },
                    submit.map(|s| s.0),
                ))
        {
            self.invalidate_session();
            return Err("Secure plugin response rejected; the vault is locked.".into());
        }
        result
    }
    fn screen_inner(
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
                markdown,
                actions,
                fields,
                ..
            } => {
                if fields.len() > 16
                    || fields
                        .iter()
                        .any(|field| !required_text(&field.label, 100) || field.value.len() > 8192)
                {
                    return Err("Invalid detail fields.".into());
                }
                self.results(actions.clone())?;
                if markdown.len() > 256 * 1024 {
                    return Err("Detail exceeds 256 KiB.".into());
                }
            }
            Screen::Form {
                fields,
                action_id,
                submit_label,
                message,
                ..
            } => {
                if message.as_ref().is_some_and(|m| m.len() > 1000) {
                    return Err("Form message exceeds limit.".into());
                }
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
        if let Some((_, route)) = screen.expiration() {
            if !required_text(route, 200) {
                return Err("Invalid expiry route.".into());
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

    pub fn item_actions(&self, screen: &Screen) -> Vec<Vec<SearchResult>> {
        let items = match screen {
            Screen::List { items, .. } | Screen::Search { items, .. } => items,
            _ => return Vec::new(),
        };
        items
            .iter()
            .map(|item| self.results(item.actions.clone()).unwrap_or_default())
            .collect()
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
            if item.actions.iter().any(|action| !action.actions.is_empty()) {
                return Err("Nested item action menus are not supported.".into());
            }
            self.results(item.actions)?;
            let action = match item.action {
                action @ (Action::SecureCopy { .. } | Action::RevealSecret { .. }) => {
                    let reveal = matches!(action, Action::RevealSecret { .. });
                    let (Action::SecureCopy { action_id } | Action::RevealSecret { action_id }) =
                        action
                    else {
                        unreachable!()
                    };
                    if !required_text(&action_id, 200) {
                        return Err("Invalid secure copy action.".into());
                    }
                    let invocation = self.clone();
                    let fetch: Arc<
                        dyn Fn() -> Result<crate::plugin_security::GrantedSecret, String>
                            + Send
                            + Sync,
                    > = Arc::new(move || {
                        let epoch = crate::plugin_security::epoch();
                        let request = invocation.request("secure_copy", Some(&action_id), None)?;
                        let bytes = zeroize::Zeroizing::new(run_process(
                            &invocation.plugin,
                            &request,
                            &AtomicBool::new(false),
                        )?);
                        #[derive(Deserialize)]
                        #[serde(deny_unknown_fields)]
                        struct Secret {
                            text: String,
                        }
                        let secret: Secret = serde_json::from_slice(&bytes)
                            .map_err(|_| "Invalid secure copy response.")?;
                        if secret.text.len() > 16384 {
                            return Err("Secret exceeds clipboard limit.".into());
                        }
                        if invocation.is_sensitive() {
                            invocation.plugin.session.grant(secret.text, epoch)
                        } else {
                            Ok(crate::plugin_security::GrantedSecret::transient(
                                secret.text,
                                epoch,
                            ))
                        }
                    });
                    if reveal {
                        ResultAction::RevealSecret(fetch)
                    } else {
                        ResultAction::SecureCopy(fetch)
                    }
                }
                action @ (Action::View { .. } | Action::LockSession { .. }) => {
                    let lock = matches!(action, Action::LockSession { .. });
                    let (Action::View { view_id } | Action::LockSession { view_id }) = action
                    else {
                        unreachable!()
                    };
                    if !required_text(&view_id, 200) {
                        return Err("Invalid view_id.".into());
                    }
                    let mut query = self.clone();
                    query.view_id = Some(view_id);
                    query.lock_session = lock;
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
            let mut entry = result(
                item.title,
                format!("{} · {}", self.plugin.manifest.name, item.subtitle),
                450,
                action,
            )
            .with_usage_id(command_usage_id(&self.plugin.manifest.id, &self.command));
            match item.kind {
                Some(ItemKind::Action) => {
                    entry.kind = "Action";
                    entry.symbol = Symbol::Terminal;
                }
                Some(ItemKind::Password) => {
                    entry.kind = "Password";
                    entry.symbol = Symbol::Lock;
                }
                None => {}
            }
            results.push(entry);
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

fn read_only_request(plugin: &Plugin, request: &Request<'_>) -> bool {
    request.kind == "secure_copy"
        || (request.kind == "view"
            && request.view_id.is_some_and(|route| {
                plugin.manifest.read_only_views.iter().any(|pattern| {
                    if pattern.ends_with(':') {
                        route.starts_with(pattern)
                    } else {
                        route == pattern
                    }
                })
            }))
        || (request.kind == "submit"
            && request.action_id.is_some_and(|action| {
                action != "unlock"
                    && plugin
                        .manifest
                        .read_only_actions
                        .iter()
                        .any(|name| name == action)
            }))
}

fn run_process(
    plugin: &Plugin,
    request: &Request<'_>,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, String> {
    let operation = || {
        if !plugin.manifest.volatile_session {
            return run_process_inner(plugin, request, cancel, None);
        }
        if !crate::plugin_security::available() || crate::plugin_security::locked() {
            return Err("Secure sessions are unavailable while the system is locked.".into());
        }
        // Launcher discovery must not consume or revoke an unlocked vault.
        // It receives no session snapshot and cannot create a session.
        if request.kind == "query" {
            let mut discovery = request.clone();
            discovery.session = None;
            let bytes = run_process_inner(plugin, &discovery, cancel, None)?;
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct DiscoveryEnvelope {
                response: serde_json::Value,
                session: Option<crate::plugin_security::Update>,
            }
            let envelope: DiscoveryEnvelope = serde_json::from_slice(&bytes)
                .map_err(|_| "Invalid secure plugin discovery response.")?;
            if envelope.session.is_some() {
                return Err("Discovery cannot create a vault session.".into());
            }
            return serde_json::to_vec(&envelope.response)
                .map_err(|_| "Invalid discovery payload.".into());
        }
        let mut state = plugin
            .session
            .state
            .lock()
            .map_err(|_| "Session unavailable.")?;
        let generation = plugin.session.generation();
        let epoch = crate::plugin_security::epoch();
        if generation != request.security_generation
            || epoch != request.security_epoch
            || crate::plugin_security::locked()
        {
            return Err("A queued vault request was invalidated.".into());
        }
        let started = Instant::now();
        let mut effective = request.clone();
        effective.session = plugin.session.read(&mut state);
        let is_unlock = request.kind == "submit" && request.action_id == Some("unlock");
        let prior_deadline = crate::plugin_security::Session::deadline(&state);
        let forget_device = request.kind == "submit" && request.action_id == Some("forget_device");
        let device_context = if plugin.manifest.remember_device
            && (is_unlock || forget_device)
            && request
                .preferences
                .get("auth_mode")
                .and_then(serde_json::Value::as_str)
                != Some("api")
        {
            let values = request.values.ok_or("Missing device account.")?;
            let (context, payload) = crate::plugin_device::Context::prepare(
                &crate::plugin_secrets::Keychain,
                &plugin.manifest.id,
                &plugin.directory,
                values,
                &request.preferences,
                forget_device,
            )?;
            effective.device = Some(payload);
            Some(context)
        } else {
            None
        };

        // Consume the snapshot before calling untrusted code; errors cannot
        // resurrect an earlier session. Only a validated response restores it.
        if !read_only_request(plugin, request) {
            *state = None;
        }
        if is_unlock {
            effective.session = None;
        }
        let bytes = zeroize::Zeroizing::new(run_process_inner(
            plugin,
            &effective,
            cancel,
            Some((generation, epoch, prior_deadline, is_unlock)),
        )?);
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Envelope {
            response: crate::plugin_security::JsonSecret,
            session: Option<crate::plugin_security::Update>,
            #[serde(default)]
            device_token: Option<crate::plugin_security::Secret>,
            #[serde(default)]
            device_token_rejected: bool,
        }
        let envelope: Envelope =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid secure plugin response.")?;
        if plugin.session.generation() != generation
            || crate::plugin_security::epoch() != epoch
            || crate::plugin_security::locked()
            || cancel.load(Ordering::SeqCst)
        {
            return Err("Session invalidated.".into());
        }
        let response =
            serde_json::to_vec(&envelope.response).map_err(|_| "Invalid secure plugin payload.")?;
        if response.len() > MAX_OUTPUT {
            return Err("Secure plugin response exceeds limit.".into());
        }
        let unlocked = is_unlock && envelope.session.is_some();
        if device_context.is_none()
            && (envelope.device_token.is_some() || envelope.device_token_rejected)
        {
            return Err("Unexpected device credential update.".into());
        }
        plugin.session.commit(
            &mut state,
            envelope.session,
            prior_deadline,
            is_unlock,
            started,
            generation,
            epoch,
        )?;
        if let Some(context) = device_context {
            if cancel.load(Ordering::SeqCst)
                || crate::plugin_security::epoch() != epoch
                || crate::plugin_security::locked()
                || (unlocked && plugin.session.generation() != generation)
            {
                plugin.session.invalidate();
                return Err("Device credential update was invalidated.".into());
            }
            if let Err(error) = context.finish(
                &crate::plugin_secrets::Keychain,
                &plugin.manifest.id,
                &plugin.directory,
                envelope.device_token,
                envelope.device_token_rejected,
                unlocked,
            ) {
                plugin.session.invalidate();
                return Err(error);
            }
            if cancel.load(Ordering::SeqCst)
                || crate::plugin_security::epoch() != epoch
                || crate::plugin_security::locked()
                || (unlocked && plugin.session.generation() != generation)
            {
                context.revoke(
                    &crate::plugin_secrets::Keychain,
                    &plugin.manifest.id,
                    &plugin.directory,
                )?;
                plugin.session.invalidate();
                return Err("Device credential update was invalidated.".into());
            }
        }
        Ok(response)
    };
    operation().map_err(|mut error| {
        if plugin.manifest.volatile_session {
            if request.kind != "query"
                && !(cancel.load(Ordering::SeqCst) && read_only_request(plugin, request))
            {
                plugin.session.invalidate();
            }
            return "Secure plugin request failed; the vault session has been locked.".into();
        }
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
        if request.values.is_some() {
            return "Plugin request failed. Check your input and connection.".into();
        }
        error
    })
}

fn run_process_inner(
    plugin: &Plugin,
    request: &Request<'_>,
    cancel: &AtomicBool,
    security: Option<(u64, u64, Option<Instant>, bool)>,
) -> Result<Vec<u8>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Plugin query cancelled.".into());
    }
    let mut input =
        zeroize::Zeroizing::new(serde_json::to_vec(request).map_err(|e| e.to_string())?);
    input.push(b'\n');
    let program = &plugin.manifest.entrypoint[0];
    let executable = if Path::new(program).is_relative() && program.contains('/') {
        plugin.directory.join(program)
    } else {
        PathBuf::from(program)
    };
    // This guard outlives Process: kill the process group before removing its
    // private scratch files, including on cancellation and timeouts.
    let encrypted = plugin.manifest.volatile_session
        && !plugin.manifest.memory_only_session
        && (request.session.is_some()
            || (request.kind == "submit" && request.action_id == Some("unlock")));
    let mut scratch = crate::plugin_scratch::Lease::new(
        plugin.session.clone(),
        encrypted,
        plugin.manifest.reuse_encrypted_scratch,
    )?;
    let mut command = Command::new(executable);
    command.env("TURAN_PLUGIN_TEMP_DIR", scratch.path());
    command.env(
        "TURAN_PLUGIN_ENCRYPTED_TEMP",
        if encrypted { "1" } else { "0" },
    );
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
    let interactive = plugin.manifest.interactive_auth
        && request.kind == "submit"
        && request.action_id == Some("unlock");
    let _auth_cleanup =
        interactive.then(|| crate::plugin_security::AuthCleanup(plugin.session.clone()));
    let mut device_rejection_seen = false;
    let mut auth_reply: Option<std::sync::mpsc::Receiver<crate::plugin_security::Secret>> = None;
    let mut written = 0;
    let mut output = zeroize::Zeroizing::new(Vec::new());
    let mut errors = zeroize::Zeroizing::new(Vec::new());
    let deadline = Instant::now() + Duration::from_millis(plugin.manifest.timeout_ms);
    loop {
        if !scratch.healthy() {
            return Err("Secure scratch guardian exited. Vault request cancelled.".into());
        }
        if let Some((generation, epoch, deadline, is_unlock)) = security {
            if plugin.session.generation() != generation
                || crate::plugin_security::epoch() != epoch
                || crate::plugin_security::locked()
                || (!is_unlock && deadline.is_some_and(|deadline| Instant::now() >= deadline))
            {
                return Err("Vault session invalidated.".into());
            }
        }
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
            if written < input.len() {
                match pipe.write(&input[written..]) {
                    Ok(count) => written += count,
                    Err(error)
                        if error.kind() == io::ErrorKind::WouldBlock
                            || error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(format!("Couldn't send plugin request: {error}")),
                }
            }
            if written == input.len() && !interactive {
                stdin.take();
            }
        }
        let output_done = drain(
            &mut stdout,
            &mut output,
            if plugin.manifest.volatile_session {
                16 * 1024 * 1024
            } else {
                MAX_OUTPUT
            },
        )?;
        if interactive {
            if let Some(end) = output.iter().position(|b| *b == b'\n') {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Challenge {
                    turan_auth_challenge: crate::plugin_security::AuthKind,
                }
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct DeviceRejected {
                    turan_device_token_rejected: bool,
                }
                if let Ok(rejection) = serde_json::from_slice::<DeviceRejected>(&output[..end]) {
                    if !rejection.turan_device_token_rejected
                        || device_rejection_seen
                        || !plugin.manifest.remember_device
                        || request.device.is_none()
                        || end > 1024
                    {
                        return Err("Invalid device credential rejection frame.".into());
                    }
                    crate::plugin_device::Context::clear_for_request(
                        &crate::plugin_secrets::Keychain,
                        &plugin.manifest.id,
                        &plugin.directory,
                        request.values.ok_or("Missing device account.")?,
                        &request.preferences,
                    )?;
                    device_rejection_seen = true;
                    output.drain(..=end);
                } else if let Ok(challenge) = serde_json::from_slice::<Challenge>(&output[..end]) {
                    if auth_reply.is_some() || end > 1024 {
                        return Err("Invalid authentication challenge stream.".into());
                    }
                    let Some((generation, epoch, _, _)) = security else {
                        return Err("Missing authentication security context.".into());
                    };
                    auth_reply = Some(plugin.session.begin_auth(
                        challenge.turan_auth_challenge,
                        generation,
                        epoch,
                    )?);
                    output.drain(..=end);
                }
            }
            if let Some(reply) = &auth_reply {
                match reply.try_recv() {
                    Ok(code) => {
                        use zeroize::Zeroize;
                        input.zeroize();
                        input.extend_from_slice(
                            &serde_json::to_vec(&serde_json::json!({"code":code}))
                                .map_err(|_| "Invalid verification input.")?,
                        );
                        input.push(b'\n');
                        written = 0;
                        auth_reply = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        return Err("Authentication cancelled.".into());
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
        }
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
                return Ok(output.to_vec());
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
pub(crate) mod tests {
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

    pub(crate) fn fixture(script: &str, response: serde_json::Value) -> (TempDir, PluginQuery) {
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
                lock_session: false,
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
            query.runtime_preferences(&store, true).unwrap()["api_key"],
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
        assert!(query.runtime_preferences(&store, true).is_err());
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
            session: None,
            device: None,
            security_epoch: 0,
            security_generation: 0,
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
    #[test]
    fn item_menus_validate_every_secondary_action() {
        let (_root, query) = fixture("cat > /dev/null\ncat response.json\n", json!({}));
        let good = json!({"id":"login","title":"Login","action":{"type":"view","view_id":"login"},"actions":[{"id":"copy","title":"Copy password","action":{"type":"secure_copy","action_id":"password:login"}}]});
        assert!(
            query
                .results(serde_json::from_value(json!([good.clone()])).unwrap())
                .is_ok()
        );
        let mut bad = good.clone();
        bad["actions"][0]["action"] = json!({"type":"open_url","url":"file:///private/secret"});
        assert!(
            query
                .results(serde_json::from_value(json!([bad])).unwrap())
                .is_err()
        );
        let mut nested = good;
        nested["actions"][0]["actions"] =
            json!([{"id":"nested","title":"Nested","action":{"type":"copy","text":"x"}}]);
        assert!(
            query
                .results(serde_json::from_value(json!([nested])).unwrap())
                .is_err()
        );
    }

    #[test]
    fn transient_password_fields_are_forms_only_and_cannot_embed_secrets() {
        let mut definition = manifest("password-test", "password-test");
        definition["preferences"] = json!([{"id":"password","label":"Password","type":"password"}]);
        assert!(validate_manifest(&serde_json::from_value(definition).unwrap()).is_err());
        let response = json!({"type":"form","title":"Unlock","reset_navigation":true,"action_id":"unlock","submit_label":"Unlock","fields":[{"id":"password","label":"Password","type":"password","required":true}]});
        let (_root, query) = fixture("cat > /dev/null\ncat response.json\n", response.clone());
        assert!(query.screen(None, &AtomicBool::new(false)).is_ok());
        let mut invalid = response;
        invalid["fields"][0]["default"] = json!("never-prefill-this");
        fs::write(
            query.plugin.directory.join("response.json"),
            serde_json::to_vec(&invalid).unwrap(),
        )
        .unwrap();
        assert!(query.screen(None, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn form_failure_does_not_echo_submitted_passwords() {
        let (_root, query) = fixture("cat >&2\nexit 1\n", json!({}));
        let values = serde_json::from_value(json!({"password":"fake-master-secret"})).unwrap();
        let request = query
            .request("submit", Some("unlock"), Some(&values))
            .unwrap();
        let error = run_process(&query.plugin, &request, &AtomicBool::new(false)).unwrap_err();
        assert!(!error.contains("fake-master-secret"));
    }

    #[test]
    fn secure_copy_fetches_only_on_activation() {
        let (_root, query) = fixture(
            "cat > /dev/null\ncat response.json\n",
            json!({"text":"fake-secret"}),
        );
        let mut results = query.results(serde_json::from_value(json!([{"id":"copy","title":"Copy Password","action":{"type":"secure_copy","action_id":"password:login"}}])).unwrap()).unwrap();
        assert_eq!(results[0].title, "Copy Password");
        let ResultAction::SecureCopy(fetch) = results.remove(0).action else {
            panic!("expected secure copy");
        };
        assert_eq!(fetch().unwrap().text.0, "fake-secret");
    }
    #[test]
    fn host_removes_private_scratch_after_success_failure_and_timeout() {
        for ending in ["cat response.json", "exit 1", "sleep 5"] {
            let script = format!(
                "cat > /dev/null\nprintf '%s' \"$TURAN_PLUGIN_TEMP_DIR\" > scratch-path\ntouch \"$TURAN_PLUGIN_TEMP_DIR/token\"\n{ending}\n"
            );
            let (_root, mut query) = fixture(&script, json!({"items":[]}));
            query.plugin.manifest.timeout_ms = 200;
            let _ = query.execute(&AtomicBool::new(false));
            let scratch = fs::read_to_string(query.plugin.directory.join("scratch-path")).unwrap();
            assert!(!scratch.is_empty());
            assert!(!Path::new(&scratch).exists());
        }
    }
    #[test]
    fn scoped_credentials_require_reentry_and_do_not_follow_server_or_account_changes() {
        use crate::plugin_secrets::{MemoryStore, SecretStore, storage_key};
        let root = tempdir().unwrap();
        let mut definition = manifest("scoped", "scoped");
        definition["preferences"] = json!([
            {"id":"server","label":"Server","type":"text","default":"https://a.example","required":true},
            {"id":"account","label":"Account","type":"text","default":"alice","required":true},
            {"id":"key","label":"API key","type":"secret","secret_scope":["server","account"],"required":true}
        ]);
        let directory = install(root.path(), "scoped", definition)
            .canonicalize()
            .unwrap();
        let mut plugins = Plugins {
            root: root.path().into(),
            database: open_database(&root.path().join("settings.sqlite3")),
            search: PluginSearch::default(),
        };
        plugins.reload();
        let store = MemoryStore(Default::default());
        let initial = serde_json::from_value(
            json!({"server":"https://a.example","account":"alice","key":"synthetic-A"}),
        )
        .unwrap();
        plugins
            .save_preferences_using("scoped", &initial, &store)
            .unwrap();
        let original = plugins.entries().remove(0);
        let field = original
            .manifest
            .preferences
            .iter()
            .find(|f| f.id == "key")
            .unwrap();
        let old_key = storage_key(field, &original.preferences);
        let changed = serde_json::from_value(
            json!({"server":"https://b.example","account":"alice","key":""}),
        )
        .unwrap();
        assert!(
            plugins
                .save_preferences_using("scoped", &changed, &store)
                .is_err()
        );
        assert_eq!(
            plugins.entries()[0].preferences["server"],
            "https://a.example"
        );
        let changed = serde_json::from_value(
            json!({"server":"https://b.example","account":"alice","key":"synthetic-B"}),
        )
        .unwrap();
        plugins
            .save_preferences_using("scoped", &changed, &store)
            .unwrap();
        assert!(
            store
                .read("scoped", &directory, &old_key)
                .unwrap()
                .is_none()
        );
        let changed =
            serde_json::from_value(json!({"server":"https://b.example","account":"bob","key":""}))
                .unwrap();
        assert!(
            plugins
                .save_preferences_using("scoped", &changed, &store)
                .is_err()
        );
        // Editing the ordinary stored server string cannot expose the old key.
        let mut plugin = plugins.entries().remove(0);
        plugin
            .preferences
            .insert("server".into(), json!("https://c.example"));
        let query = PluginQuery {
            plugin,
            command: "search".into(),
            query: String::new(),
            view_id: None,
            lock_session: false,
        };
        assert!(query.runtime_preferences(&store, true).is_err());
    }
    #[test]
    fn legacy_unscoped_key_is_never_reused_for_a_scoped_secret() {
        use crate::plugin_secrets::{MemoryStore, SecretStore};
        let (_root, mut query) = fixture("", json!({}));
        query.plugin.manifest.preferences = serde_json::from_value(json!([
            {"id":"server","label":"Server","type":"text","default":"https://a.example"},
            {"id":"key","label":"Key","type":"secret","required":true,"secret_scope":["server"]}
        ]))
        .unwrap();
        query.plugin.preferences =
            serde_json::from_value(json!({"server":"https://a.example"})).unwrap();
        let store = MemoryStore(Default::default());
        store
            .write(
                "fixture",
                &query.plugin.directory,
                "key",
                Some("legacy-synthetic-secret"),
            )
            .unwrap();
        assert!(query.runtime_preferences(&store, true).is_err());
    }
    #[test]
    fn lock_action_is_distinct_from_ordinary_navigation() {
        let (_root, query) = fixture("", json!({}));
        let results = query.results(serde_json::from_value(json!([{"id":"lock","title":"Lock","action":{"type":"lock_session","view_id":"lock"}}])).unwrap()).unwrap();
        let ResultAction::OpenPluginView(query) = &results[0].action else {
            panic!("expected navigation");
        };
        assert!(query.locks_session());
    }
    fn install_native_bitwarden_fixture(query: &mut PluginQuery, source: &Path) {
        use std::os::unix::fs::PermissionsExt;
        // Match the managed-install layout inside this fixture's temporary root.
        // This gives the child its own TURAN_PLUGIN_DATA_DIR rather than allowing
        // remembered-email writes to fall back to the real user's HOME.
        let sandbox = query.plugin.directory.join("native-test");
        let plugins = sandbox.join("plugins");
        let directory = plugins.join("bitwarden");
        for path in [&sandbox, &plugins, &directory] {
            fs::create_dir_all(path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(directory.join(".turan-install.json"), b"{}").unwrap();
        query.plugin.directory = directory;
        for name in ["turan-bitwarden"] {
            let destination = query.plugin.directory.join(name);
            fs::copy(source.join("target/debug").join(name), &destination)
                .expect("build the Rust Bitwarden plugin with --features synthetic-fixtures first");
            fs::set_permissions(destination, fs::Permissions::from_mode(0o700)).unwrap();
        }
        query.plugin.manifest.entrypoint =
            vec!["./turan-bitwarden".into(), "--synthetic-api-fixture".into()];
    }
    fn login_native_fixture(
        query: &PluginQuery,
        values: serde_json::Map<String, serde_json::Value>,
    ) -> (Screen, Vec<u8>) {
        let worker = query.clone();
        let task = std::thread::spawn(move || {
            worker.screen(Some(("unlock", &values)), &AtomicBool::new(false))
        });
        let mut answered = Vec::new();
        let until = Instant::now() + Duration::from_secs(30);
        while !task.is_finished() && Instant::now() < until {
            if let Some(info) = query.auth_info() {
                let (kind, code) = match info.kind {
                    crate::plugin_security::AuthKind::TwoFactor => (1, "111111"),
                    crate::plugin_security::AuthKind::DeviceVerification => (2, "222222"),
                };
                query.answer_auth(info.id, code.into()).unwrap();
                answered.push(kind);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !task.is_finished() {
            query.invalidate_session();
        }
        (task.join().unwrap().unwrap(), answered)
    }
    #[test]
    #[ignore = "Native direct API and isolated Keychain fixture; requires TURAN_BITWARDEN_TEST_DIR"]
    fn secure_bitwarden_protocol_round_trip() {
        let (root, query, mut values) = email_auth_fixture();
        values.insert("remember_device".into(), json!(true));
        let (screen, answered) = login_native_fixture(&query, values.clone());
        assert!(matches!(screen, Screen::Search { .. }));
        assert_eq!(answered, vec![1, 2]);
        assert!(query.plugin.session.scratch.lock().unwrap().is_none());
        assert!(
            !query
                .plugin
                .session
                .state
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .data
                .0
                .contains("SYNTHETIC_MASTER")
        );
        // Existing trust is reused automatically even though issuance is unchecked on this login.
        query.invalidate_session();
        values.insert("remember_device".into(), json!(false));
        let (_, answered) = login_native_fixture(&query, values.clone());
        assert!(answered.is_empty());
        let generation = query.plugin.session.generation();
        assert!(!query.execute(&AtomicBool::new(false)).unwrap().is_empty());
        assert!(query.execute(&AtomicBool::new(true)).is_err());
        assert_eq!(query.plugin.session.generation(), generation);
        assert!(matches!(
            query.screen(None, &AtomicBool::new(false)).unwrap(),
            Screen::Search { .. }
        ));
        let detail_query = query
            .clone()
            .with_view_id("item:12345678-1234-1234-1234-123456789012".into());
        let Screen::Detail {
            actions, fields, ..
        } = detail_query.screen(None, &AtomicBool::new(false)).unwrap()
        else {
            panic!("detail");
        };
        assert_eq!(fields[1].value, "••••••••");
        let results = detail_query.results(actions).unwrap();
        let ResultAction::SecureCopy(fetch) = &results[0].action else {
            panic!("secure copy");
        };
        let grant = fetch().unwrap();
        assert_eq!(grant.text.0, "SYNTHETIC_VAULT_PASSWORD");
        assert!(grant.valid());
        let mut create=serde_json::from_value(json!({"name":"Created","username":"new-user","password":"NEW_SYNTHETIC_PASSWORD","uri":"https://new.test","favorite":true})).unwrap();
        query
            .screen(Some(("save:new", &create)), &AtomicBool::new(false))
            .unwrap();
        let server = query.plugin.directory.join("server.json");
        let encrypted: serde_json::Value =
            serde_json::from_slice(&fs::read(&server).unwrap()).unwrap();
        assert!(!encrypted.to_string().contains("NEW_SYNTHETIC_PASSWORD"));
        let edit_query = query
            .clone()
            .with_view_id("edit:22345678-1234-1234-1234-123456789012".into());
        let Screen::Form { action_id, .. } =
            edit_query.screen(None, &AtomicBool::new(false)).unwrap()
        else {
            panic!("edit form");
        };
        create.insert("password".into(), json!(""));
        create.insert("name".into(), json!("Edited"));
        edit_query
            .screen(Some((&action_id, &create)), &AtomicBool::new(false))
            .unwrap();
        let delete = serde_json::from_value(json!({"confirm":true})).unwrap();
        query
            .screen(
                Some(("delete:22345678-1234-1234-1234-123456789012", &delete)),
                &AtomicBool::new(false),
            )
            .unwrap();
        let encrypted: serde_json::Value =
            serde_json::from_slice(&fs::read(server).unwrap()).unwrap();
        assert!(
            encrypted
                .get("22345678-1234-1234-1234-123456789012")
                .is_none()
        );
        // Closing during an in-flight read preserves the original native session.
        fs::write(query.plugin.directory.join("read-delay"), b"delay").unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancelled.clone();
        let worker = query.clone();
        let task = std::thread::spawn(move || worker.screen(None, &worker_cancel));
        let until = Instant::now() + Duration::from_secs(10);
        while !query.plugin.directory.join("read-started").exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(query.plugin.directory.join("read-started").exists());
        cancelled.store(true, Ordering::SeqCst);
        assert!(task.join().unwrap().is_err());
        fs::remove_file(query.plugin.directory.join("read-delay")).unwrap();
        assert_eq!(query.plugin.session.generation(), generation);
        query.invalidate_session();
        assert!(!grant.valid());
        let data = crate::plugin_install::data_directory(&query.plugin.directory);
        assert!(data.starts_with(root.path().canonicalize().unwrap()));
        assert!(data.join("remembered-email.json").is_file());
        let forget_query = query.clone().with_view_id("forget-device".into());
        forget_query
            .screen(Some(("forget_device", &values)), &AtomicBool::new(false))
            .unwrap();
        let (context, _) = crate::plugin_device::Context::prepare(
            &crate::plugin_secrets::Keychain,
            &query.plugin.manifest.id,
            &query.plugin.directory,
            &values,
            &query.plugin.preferences,
            true,
        )
        .unwrap();
        context
            .revoke(
                &crate::plugin_secrets::Keychain,
                &query.plugin.manifest.id,
                &query.plugin.directory,
            )
            .unwrap();
    }
    #[test]
    fn unlock_only_api_credentials_are_not_read_or_sent_during_vault_operations() {
        use crate::plugin_secrets::{MemoryStore, SecretStore};
        let (_root, mut query) = fixture("", json!({}));
        query.plugin.manifest.preferences = serde_json::from_value(json!([{"id":"key","label":"API key","type":"secret","required":true,"unlock_only":true}])).unwrap();
        let store = MemoryStore(Default::default());
        store
            .write(
                "fixture",
                &query.plugin.directory,
                "key",
                Some("synthetic-unlock-only"),
            )
            .unwrap();
        assert!(
            !query
                .runtime_preferences(&store, false)
                .unwrap()
                .contains_key("key")
        );
        assert_eq!(
            query.runtime_preferences(&store, true).unwrap()["key"],
            "synthetic-unlock-only"
        );
        assert!(validate_manifest(&query.plugin.manifest).is_err());
        query.plugin.manifest.volatile_session = true;
        assert!(validate_manifest(&query.plugin.manifest).is_ok());
    }
    #[test]
    fn incomplete_secure_setup_is_explained_without_executing_a_plugin() {
        let (_root, mut query) = fixture("touch should-not-run\n", json!({}));
        query.plugin.manifest.volatile_session = true;
        query.plugin.manifest.preferences = serde_json::from_value(
            json!([{"id":"client_id","label":"Client ID","type":"text","required":true}]),
        )
        .unwrap();
        let error = query.screen(None, &AtomicBool::new(false)).err().unwrap();
        assert!(error.contains("Settings → Plugins"));
        assert!(!error.contains("response rejected"));
        assert!(!query.plugin.directory.join("should-not-run").exists());
    }
    fn email_auth_fixture() -> (
        TempDir,
        PluginQuery,
        serde_json::Map<String, serde_json::Value>,
    ) {
        crate::plugin_security::install();
        crate::plugin_security::migration_complete();
        let source = PathBuf::from(
            std::env::var_os("TURAN_BITWARDEN_TEST_DIR").expect("set TURAN_BITWARDEN_TEST_DIR"),
        );
        let (root, mut query) = fixture("", json!({}));
        install_native_bitwarden_fixture(&mut query, &source);
        query.plugin.manifest.volatile_session = true;
        query.plugin.manifest.interactive_auth = true;
        query.plugin.manifest.timeout_ms = 120000;
        query.view_id = Some("vault".into());
        query.plugin.manifest.memory_only_session = true;
        query.plugin.manifest.read_only_views = vec![
            "vault".into(),
            "item:".into(),
            "edit:".into(),
            "new".into(),
            "delete:".into(),
        ];
        query.plugin.manifest.read_only_actions = vec!["search".into()];
        query.plugin.manifest.remember_device = true;
        query.plugin.preferences = serde_json::from_value(json!({"auth_mode":"password","server_url":"https://vault.bitwarden.com","timeout_minutes":5.0})).unwrap();
        let values = serde_json::from_value(json!({"server":"https://vault.bitwarden.eu","email":"synthetic@example.test","password":"SYNTHETIC_MASTER","method":"0"})).unwrap();
        (root, query, values)
    }
    #[test]
    #[ignore = "Native direct API, synthetic email/MFA/device flow; requires TURAN_BITWARDEN_TEST_DIR"]
    fn interactive_email_verification_round_trip() {
        let (root, query, values) = email_auth_fixture();
        let worker = query.clone();
        let task = std::thread::spawn(move || {
            worker.screen(Some(("unlock", &values)), &AtomicBool::new(false))
        });
        let mut answered = Vec::new();
        let until = Instant::now() + Duration::from_secs(30);
        while !task.is_finished() && Instant::now() < until {
            if let Some(info) = query.auth_info() {
                let (kind, code) = match info.kind {
                    crate::plugin_security::AuthKind::TwoFactor => (1, "111111"),
                    crate::plugin_security::AuthKind::DeviceVerification => (2, "222222"),
                };
                query.answer_auth(info.id, code.into()).unwrap();
                answered.push(kind);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if !task.is_finished() {
            query.invalidate_session();
        }
        assert!(matches!(
            task.join().unwrap().unwrap(),
            Screen::Search { .. }
        ));
        assert_eq!(answered, vec![1, 2]);
        assert!(query.auth_info().is_none());
        // The selected EU realm survives restoring a volatile session even though
        // the configured default was US. No client ID/API key was supplied.
        assert!(matches!(
            query.screen(None, &AtomicBool::new(false)).unwrap(),
            Screen::Search { .. }
        ));
        let data = crate::plugin_install::data_directory(&query.plugin.directory);
        assert!(data.starts_with(root.path().canonicalize().unwrap()));
        let email: serde_json::Value =
            serde_json::from_slice(&fs::read(data.join("remembered-email.json")).unwrap()).unwrap();
        assert_eq!(email, json!({"email":"synthetic@example.test"}));
        query.invalidate_session();
    }
    #[test]
    #[ignore = "Native direct API; verifies lock cancels a waiting synthetic email challenge"]
    fn interactive_email_verification_is_cancelled_by_lock() {
        let (_root, query, values) = email_auth_fixture();
        let worker = query.clone();
        let task = std::thread::spawn(move || {
            worker.screen(Some(("unlock", &values)), &AtomicBool::new(false))
        });
        let until = Instant::now() + Duration::from_secs(20);
        while query.auth_info().is_none() && !task.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        let prompt = query.auth_info();
        query.invalidate_session();
        assert!(prompt.is_some());
        assert!(
            query
                .answer_auth(prompt.unwrap().id, "111111".into())
                .is_err()
        );
        assert!(task.join().unwrap().is_err());
        assert!(query.auth_info().is_none());
        assert!(query.plugin.session.state.lock().unwrap().is_none());
    }
    #[test]
    #[ignore = "Native Keychain + cancelled direct API login; synthetic credentials only"]
    fn rejected_device_token_is_removed_before_a_cancelled_verification() {
        let (_root, query, mut values) = email_auth_fixture();
        values.insert("remember_device".into(), json!(true));
        let (context, _) = crate::plugin_device::Context::prepare(
            &crate::plugin_secrets::Keychain,
            &query.plugin.manifest.id,
            &query.plugin.directory,
            &values,
            &query.plugin.preferences,
            false,
        )
        .unwrap();
        context
            .finish(
                &crate::plugin_secrets::Keychain,
                &query.plugin.manifest.id,
                &query.plugin.directory,
                Some(crate::plugin_security::Secret(
                    "BAD_SYNTHETIC_REMEMBER_TOKEN".into(),
                )),
                false,
                true,
            )
            .unwrap();
        values.insert("remember_device".into(), json!(false));
        let worker = query.clone();
        let submitted = values.clone();
        let task = std::thread::spawn(move || {
            worker.screen(Some(("unlock", &submitted)), &AtomicBool::new(false))
        });
        let until = Instant::now() + Duration::from_secs(20);
        while query.auth_info().is_none() && !task.is_finished() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(query.auth_info().is_some());
        let (_, payload) = crate::plugin_device::Context::prepare(
            &crate::plugin_secrets::Keychain,
            &query.plugin.manifest.id,
            &query.plugin.directory,
            &values,
            &query.plugin.preferences,
            false,
        )
        .unwrap();
        assert!(!payload.0.contains("BAD_SYNTHETIC_REMEMBER_TOKEN"));
        query.invalidate_session();
        assert!(task.join().unwrap().is_err());
        context
            .revoke(
                &crate::plugin_secrets::Keychain,
                &query.plugin.manifest.id,
                &query.plugin.directory,
            )
            .unwrap();
    }
    #[test]
    #[ignore = "Removes only orphaned synthetic native-test Keychain records, attributes only"]
    fn cleanup_orphaned_native_fixture_records() {
        use security_framework::{
            item::{ItemClass, ItemSearchOptions, Limit},
            passwords::delete_generic_password,
        };
        let service = "app.turan.plugin.fixture";
        let entries = match ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .limit(Limit::All)
            .load_attributes(true)
            .search()
        {
            Ok(e) => e,
            Err(e) if e.code() == -25300 => return,
            Err(_) => panic!("Fixture metadata unavailable"),
        };
        for entry in entries {
            if let Some(account) = entry.simplify_dict().and_then(|a| a.get("acct").cloned()) {
                if let Ok(parts) = serde_json::from_str::<Vec<String>>(&account) {
                    if parts.len() == 2
                        && parts[0].ends_with("/native-test/plugins/bitwarden")
                        && !Path::new(&parts[0]).exists()
                        && parts[1].starts_with("remember-device:")
                    {
                        delete_generic_password(service, &account).unwrap();
                    }
                }
            }
        }
    }
    #[test]
    fn optional_api_credentials_do_not_block_changing_the_password_login_server() {
        use crate::plugin_secrets::{MemoryStore, SecretStore, storage_key};
        let root = tempdir().unwrap();
        let mut definition = manifest("optional-auth", "optional-auth");
        definition["preferences"] = json!([
            {"id":"server","label":"Server","type":"text","default":"https://a.example"},
            {"id":"key","label":"Optional key","type":"secret","secret_scope":["server"]}
        ]);
        let directory = install(root.path(), "optional-auth", definition)
            .canonicalize()
            .unwrap();
        let mut plugins = Plugins {
            root: root.path().into(),
            database: open_database(&root.path().join("settings.sqlite3")),
            search: PluginSearch::default(),
        };
        plugins.reload();
        let store = MemoryStore(Default::default());
        plugins
            .save_preferences_using(
                "optional-auth",
                &serde_json::from_value(
                    json!({"server":"https://a.example","key":"synthetic-old-key"}),
                )
                .unwrap(),
                &store,
            )
            .unwrap();
        let before = plugins.entries().remove(0);
        let key = storage_key(&before.manifest.preferences[1], &before.preferences);
        plugins
            .save_preferences_using(
                "optional-auth",
                &serde_json::from_value(json!({"server":"https://b.example","key":""})).unwrap(),
                &store,
            )
            .unwrap();
        assert!(
            store
                .read("optional-auth", &directory, &key)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            plugins.entries()[0].preferences["server"],
            "https://b.example"
        );
    }
}
