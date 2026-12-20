use crate::{command_icons::Symbol, custom_command::Template};
use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{App, AppContext, Entity, Global};
use rusqlite::{Connection, TransactionBehavior, params};
use url::Url;

use crate::search::{ResultAction, SearchProvider, SearchResult, title_score};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Link,
    Snippet,
    Command,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Link => "Quick Links",
            Self::Snippet => "Snippets",
            Self::Command => "Commands",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::Snippet => "snippet",
            Self::Command => "command",
        }
    }
}

#[derive(Clone)]
pub struct Entry {
    pub id: i64,
    pub kind: Kind,
    pub title: String,
    pub keyword: String,
    pub value: String,
}

pub struct Library {
    db: Result<Connection, String>,
    entries: LibrarySearch,
}

#[derive(Clone, Default)]
pub struct LibrarySearch(Rc<RefCell<Vec<Entry>>>);

struct GlobalLibrary(Entity<Library>);
impl Global for GlobalLibrary {}

impl Library {
    pub fn init(cx: &mut App) {
        let entity = cx.new(|_| Self::open());
        cx.set_global(GlobalLibrary(entity));
    }

    pub fn entity(cx: &App) -> Entity<Self> {
        cx.global::<GlobalLibrary>().0.clone()
    }

    fn open() -> Self {
        Self::open_path(crate::storage::database_path())
    }

    fn open_path(path: std::io::Result<std::path::PathBuf>) -> Self {
        let opened = (|| -> Result<_, Box<dyn std::error::Error>> {
            let mut db = Connection::open(path?)?;
            db.busy_timeout(std::time::Duration::from_millis(250))?;
            let migration = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            migration.execute_batch(
                "CREATE TABLE IF NOT EXISTS launcher_entries (
                    id INTEGER PRIMARY KEY,
                    kind TEXT NOT NULL CHECK (kind IN ('link', 'snippet', 'command')),
                    title TEXT NOT NULL,
                    keyword TEXT NOT NULL,
                    value TEXT NOT NULL
                );
                CREATE UNIQUE INDEX IF NOT EXISTS launcher_entry_keywords
                    ON launcher_entries(keyword COLLATE NOCASE)
                    WHERE kind IN ('link', 'command') AND keyword <> '';",
            )?;
            let legacy: bool = migration.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'launcher_library')",
                [],
                |row| row.get(0),
            )?;
            if legacy {
                migration.execute_batch(
                    "INSERT INTO launcher_entries (id, kind, title, keyword, value)
                        SELECT id, kind, title, keyword, value FROM launcher_library;
                     DROP TABLE launcher_library;",
                )?;
            }
            migration.commit()?;
            let entries = {
                let mut statement = db.prepare(
                    "SELECT id, kind, title, keyword, value FROM launcher_entries ORDER BY title COLLATE NOCASE, id",
                )?;
                statement
                    .query_map([], |row| {
                        Ok(Entry {
                            id: row.get(0)?,
                            kind: match row.get::<_, String>(1)?.as_str() {
                                "link" => Kind::Link,
                                "command" => Kind::Command,
                                _ => Kind::Snippet,
                            },
                            title: row.get(2)?,
                            keyword: row.get(3)?,
                            value: row.get(4)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            Ok((db, entries))
        })();
        match opened {
            Ok((db, entries)) => Self {
                db: Ok(db),
                entries: LibrarySearch(Rc::new(RefCell::new(entries))),
            },
            Err(error) => Self {
                db: Err(error.to_string()),
                entries: LibrarySearch::default(),
            },
        }
    }

    pub fn provider(&self) -> LibrarySearch {
        self.entries.clone()
    }

    pub fn entry_for_keyword(&self, keyword: &str) -> Option<Entry> {
        if keyword.is_empty() {
            return None;
        }
        self.entries
            .0
            .borrow()
            .iter()
            .find(|entry| {
                entry.kind != Kind::Snippet && entry.keyword.eq_ignore_ascii_case(keyword)
            })
            .cloned()
    }

    pub fn entries(&self, kind: Kind) -> Vec<Entry> {
        self.entries
            .0
            .borrow()
            .iter()
            .filter(|entry| entry.kind == kind)
            .cloned()
            .collect()
    }

    pub fn save(
        &mut self,
        id: Option<i64>,
        kind: Kind,
        title: &str,
        keyword: &str,
        value: &str,
    ) -> Result<(), String> {
        let title = title.trim();
        let keyword = keyword.trim();
        if title.is_empty() || value.trim().is_empty() {
            return Err("Enter a name and content.".into());
        }
        if kind != Kind::Snippet {
            if keyword.chars().any(char::is_whitespace)
                || (kind == Kind::Command && keyword.contains(':'))
            {
                return Err("Use a single word for the keyword.".into());
            }
            if !keyword.is_empty()
                && self.entries.0.borrow().iter().any(|entry| {
                    entry.kind != Kind::Snippet
                        && Some(entry.id) != id
                        && entry.keyword.eq_ignore_ascii_case(keyword)
                })
            {
                return Err("That keyword is already in use.".into());
            }
        }
        let value = match kind {
            Kind::Link => {
                let value = value.trim();
                if value.contains("{query}") && keyword.is_empty() {
                    return Err("A URL with {query} needs a keyword.".into());
                }
                link_url(value, "example").ok_or("Enter a valid HTTP or HTTPS URL.")?;
                value
            }
            Kind::Snippet => value,
            Kind::Command => {
                let value = value.trim();
                let template = Template::parse(value)?;
                if template.parameter.is_some() && keyword.is_empty() {
                    return Err("A command with a parameter needs a keyword.".into());
                }
                value
            }
        };
        let db = self.db.as_ref().map_err(String::clone)?;
        let id = if let Some(id) = id {
            let changed = db.execute("UPDATE launcher_entries SET title = ?1, keyword = ?2, value = ?3 WHERE id = ?4 AND kind = ?5", params![title, keyword, value, id, kind.key()]).map_err(|error| error.to_string())?;
            if changed == 0 {
                return Err("This entry no longer exists.".into());
            }
            id
        } else {
            db.execute("INSERT INTO launcher_entries (kind, title, keyword, value) VALUES (?1, ?2, ?3, ?4)", params![kind.key(), title, keyword, value]).map_err(|error| error.to_string())?;
            db.last_insert_rowid()
        };
        let mut entries = self.entries.0.borrow_mut();
        entries.retain(|entry| entry.id != id);
        entries.push(Entry {
            id,
            kind,
            title: title.into(),
            keyword: keyword.into(),
            value: value.into(),
        });
        entries.sort_by_key(|entry| (entry.title.to_lowercase(), entry.id));
        Ok(())
    }

    pub fn delete(&mut self, id: i64) -> Result<(), String> {
        self.db
            .as_ref()
            .map_err(String::clone)?
            .execute("DELETE FROM launcher_entries WHERE id = ?1", [id])
            .map_err(|error| error.to_string())?;
        self.entries.0.borrow_mut().retain(|entry| entry.id != id);
        Ok(())
    }
}

fn link_url(template: &str, query: &str) -> Option<Url> {
    // Placeholders can substitute path or query data, never the destination host.
    let marker = "turan-query-placeholder";
    let structure = Url::parse(&template.replace("{query}", marker)).ok()?;
    if !matches!(structure.scheme(), "https" | "http")
        || structure.host_str()?.contains(marker)
        || !structure.username().is_empty()
        || structure.password().is_some()
    {
        return None;
    }
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes())
        .collect::<String>()
        .replace('+', "%20");
    Url::parse(&template.replace("{query}", &encoded)).ok()
}

impl SearchProvider for LibrarySearch {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim();
        if query.is_empty() {
            return;
        }
        let normalized = query.to_lowercase();
        let (prefix, argument) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
        let link_group = normalized == "quick links";
        let command_group = matches!(normalized.as_str(), "commands" | "custom commands");
        let snippet_group = matches!(normalized.as_str(), "snippet" | "snippets");
        for entry in self.0.borrow().iter() {
            let (score, action, subtitle) = match entry.kind {
                Kind::Link => {
                    let alias =
                        !entry.keyword.is_empty() && prefix.eq_ignore_ascii_case(&entry.keyword);
                    let score = if alias {
                        Some(450)
                    } else if link_group {
                        Some(300)
                    } else {
                        title_score(&entry.title.to_lowercase(), &normalized)
                    };
                    let Some(score) = score else { continue };
                    if entry.value.contains("{query}") && (!alias || argument.trim().is_empty()) {
                        if !entry.keyword.is_empty() {
                            results.push(entry.result(
                                score,
                                ResultAction::OpenLibraryEntry(entry.keyword.clone()),
                                format!("{} · Enter to search", entry.keyword),
                            ));
                        }
                        continue;
                    }
                    if alias && !argument.trim().is_empty() && !entry.value.contains("{query}") {
                        continue;
                    }
                    results.extend(entry.argument_result(argument, score));
                    continue;
                }
                Kind::Command => {
                    let (command_keyword, command_argument) =
                        query.split_once([':', ' ']).unwrap_or((prefix, argument));
                    let alias = !entry.keyword.is_empty()
                        && command_keyword.eq_ignore_ascii_case(&entry.keyword);
                    let score = if alias {
                        Some(450)
                    } else if command_group {
                        Some(300)
                    } else {
                        title_score(&entry.title.to_lowercase(), &normalized)
                    };
                    let Some(score) = score else {
                        continue;
                    };
                    if alias && !command_argument.trim().is_empty() {
                        results.extend(entry.argument_result(command_argument, score));
                    } else if !entry.keyword.is_empty() {
                        results.push(entry.result(
                            score,
                            ResultAction::OpenLibraryEntry(entry.keyword.clone()),
                            entry.value.clone(),
                        ));
                    } else {
                        results.extend(entry.argument_result("", score));
                    }
                    continue;
                }
                Kind::Snippet => {
                    let filter = if prefix.eq_ignore_ascii_case("snippet")
                        || prefix.eq_ignore_ascii_case("snippets")
                    {
                        argument.trim().to_lowercase()
                    } else {
                        normalized.clone()
                    };
                    let Some(score) = (if snippet_group {
                        Some(300)
                    } else {
                        title_score(&entry.title.to_lowercase(), &filter)
                            .max(title_score(&entry.keyword.to_lowercase(), &filter))
                    }) else {
                        continue;
                    };
                    let subtitle = entry
                        .value
                        .lines()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or("")
                        .chars()
                        .take(160)
                        .collect();
                    (score, ResultAction::Copy(entry.value.clone()), subtitle)
                }
            };
            results.push(entry.result(score, action, subtitle));
        }
    }
}

impl Entry {
    pub fn argument_result(&self, argument: &str, score: u32) -> Option<SearchResult> {
        if self.kind == Kind::Link {
            return self.link_result(argument, score);
        }
        let invocation = Template::parse(&self.value).ok()?.resolve(argument);
        let subtitle = invocation.display();
        Some(self.result(
            score,
            ResultAction::Run(Arc::new(move || invocation.run())),
            subtitle,
        ))
    }

    fn link_result(&self, argument: &str, score: u32) -> Option<SearchResult> {
        let argument = argument.trim();
        if argument.is_empty() && self.value.contains("{query}") {
            return Some(self.result(score, ResultAction::Info, "Enter a search term".into()));
        }
        let destination = link_url(&self.value, argument)?.to_string();
        let url = destination.clone();
        Some(self.result(
            score,
            ResultAction::Run(Arc::new(move || {
                crate::applications::open_target(&url, false)
            })),
            destination,
        ))
    }

    fn result(&self, score: u32, action: ResultAction, subtitle: String) -> SearchResult {
        SearchResult {
            title: self.title.clone(),
            subtitle,
            icon: None,
            symbol: match self.kind {
                Kind::Link => Symbol::Link,
                Kind::Snippet => Symbol::Snippet,
                Kind::Command => Symbol::Terminal,
            },
            kind: match self.kind {
                Kind::Link => "Quick Link",
                Kind::Snippet => "Snippet",
                Kind::Command => "Command",
            },
            score,
            usage_id: None,
            usage: Default::default(),
            action,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopens_saved_entries_and_preserves_multiline_snippets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite3");
        let mut library = Library::open_path(Ok(path.clone()));
        library
            .save(
                None,
                Kind::Link,
                "Issues",
                "jira",
                "https://example.com/{query}",
            )
            .unwrap();
        library
            .save(
                None,
                Kind::Snippet,
                "Address",
                "home",
                "First line\nSecond line\n",
            )
            .unwrap();
        assert!(
            library
                .save(None, Kind::Link, "Duplicate", "JIRA", "https://example.com")
                .is_err()
        );
        drop(library);

        let mut library = Library::open_path(Ok(path));
        let mut results = Vec::new();
        library.provider().search("snippet home", &mut results);
        let [result] = &results[..] else {
            panic!("Expected one matching snippet");
        };
        assert!(
            matches!(&result.action, ResultAction::Copy(value) if value == "First line\nSecond line\n")
        );
        let link = library.entries(Kind::Link).pop().unwrap();
        library
            .save(
                Some(link.id),
                Kind::Link,
                "Work Issues",
                "jira",
                &link.value,
            )
            .unwrap();
        results.clear();
        library.provider().search("jira TUR-42", &mut results);
        assert_eq!(results[0].title, "Work Issues");
        assert_eq!(results[0].subtitle, "https://example.com/TUR-42");
        let mut by_title = Vec::new();
        library.provider().search("work iss", &mut by_title);
        assert!(
            matches!(&by_title[0].action, ResultAction::OpenLibraryEntry(keyword) if keyword == "jira")
        );
        assert!(matches!(&results[0].action, ResultAction::Run(_)));
        library.delete(link.id).unwrap();
        assert!(library.entries(Kind::Link).is_empty());
    }

    #[test]
    fn migrates_existing_links_and_saves_parameterized_commands() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.sqlite3");
        let legacy = Connection::open(&path).unwrap();
        legacy.execute_batch(
            "CREATE TABLE launcher_library (
                id INTEGER PRIMARY KEY,
                kind TEXT NOT NULL CHECK (kind IN ('link', 'snippet')),
                title TEXT NOT NULL,
                keyword TEXT NOT NULL,
                value TEXT NOT NULL
            );
            INSERT INTO launcher_library VALUES (42, 'link', 'Docs', 'docs', 'https://example.com');",
        ).unwrap();
        drop(legacy);

        let mut library = Library::open_path(Ok(path.clone()));
        assert_eq!(library.entry_for_keyword("docs").unwrap().id, 42);
        assert!(
            library
                .save(None, Kind::Command, "Duplicate", "DOCS", "code")
                .is_err()
        );
        library
            .save(
                None,
                Kind::Command,
                "Open Project",
                "project",
                "open -a Terminal /Projects/{project}",
            )
            .unwrap();
        drop(library);

        let library = Library::open_path(Ok(path));
        assert_eq!(library.entries(Kind::Link).len(), 1);
        let provider = library.provider();
        let mut results = Vec::new();
        provider.search("project:x", &mut results);
        assert_eq!(results[0].subtitle, "open -a Terminal /Projects/x");
        assert!(matches!(&results[0].action, ResultAction::Run(_)));
        let command = library.entry_for_keyword("project").unwrap();
        assert_eq!(
            command.argument_result("", 0).unwrap().subtitle,
            "open -a Terminal"
        );
    }

    #[test]
    fn encodes_link_arguments_and_keeps_http_destination_fixed() {
        let url = link_url("https://example.com/find?q={query}", "café & tea").unwrap();
        assert_eq!(url.query_pairs().next().unwrap().1, "café & tea");
        assert!(link_url("https://{query}.example.com/", "other").is_none());
        assert!(link_url("file:///tmp/{query}", "a").is_none());
    }
}
