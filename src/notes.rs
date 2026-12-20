use std::path::Path;

use rusqlite::{Connection, params};

use crate::{
    command_icons::Symbol,
    search::{ResultAction, SearchProvider, SearchResult, title_score},
    usage::now_ms,
};

pub const TITLE: &str = "Quick Notes";

pub struct NotesCommand;

impl SearchProvider for NotesCommand {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim();
        if let Some((prefix, body)) = query.split_once(char::is_whitespace)
            && prefix.eq_ignore_ascii_case("note")
            && !body.trim().is_empty()
        {
            let body = body.trim();
            results.push(result(
                "Save Quick Note".into(),
                note_title(body),
                500,
                ResultAction::CaptureNote(body.into()),
            ));
            return;
        }
        let query = query.to_lowercase();
        if let Some(score) = title_score("quick notes", &query).max(title_score("notes", &query)) {
            results.push(result(
                TITLE.into(),
                "Find and edit your local notes".into(),
                score,
                ResultAction::OpenNotes,
            ));
        }
    }
}

#[derive(Clone)]
pub struct Note {
    pub id: i64,
    pub body: String,
    updated_at: i64,
}

pub struct Notes {
    db: Connection,
    entries: Vec<Note>,
}

impl Notes {
    pub fn open_local() -> Result<Self, String> {
        let path = crate::storage::database_path().map_err(|error| error.to_string())?;
        Self::open(&path).map_err(|error| error.to_string())
    }

    fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_millis(250))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS quick_notes (
                id INTEGER PRIMARY KEY,
                body TEXT NOT NULL,
                updated_at INTEGER NOT NULL
            )",
        )?;
        let entries = {
            let mut query = db.prepare("SELECT id, body, updated_at FROM quick_notes")?;
            query
                .query_map([], |row| {
                    Ok(Note {
                        id: row.get(0)?,
                        body: row.get(1)?,
                        updated_at: row.get(2)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(Self { db, entries })
    }

    pub fn get(&self, id: i64) -> Option<&Note> {
        self.entries.iter().find(|note| note.id == id)
    }

    pub fn save(&mut self, id: Option<i64>, body: &str) -> Result<(), String> {
        if body.trim().is_empty() {
            return Err("Write something before saving.".into());
        }
        let updated_at = now_ms();
        let id = if let Some(id) = id {
            let changed = self
                .db
                .execute(
                    "UPDATE quick_notes SET body = ?1, updated_at = ?2 WHERE id = ?3",
                    params![body, updated_at, id],
                )
                .map_err(|error| error.to_string())?;
            if changed == 0 {
                return Err("This note no longer exists.".into());
            }
            id
        } else {
            self.db
                .execute(
                    "INSERT INTO quick_notes (body, updated_at) VALUES (?1, ?2)",
                    params![body, updated_at],
                )
                .map_err(|error| error.to_string())?;
            self.db.last_insert_rowid()
        };
        self.entries.retain(|note| note.id != id);
        self.entries.push(Note {
            id,
            body: body.into(),
            updated_at,
        });
        Ok(())
    }

    pub fn delete(&mut self, id: i64) -> Result<(), String> {
        self.db
            .execute("DELETE FROM quick_notes WHERE id = ?1", [id])
            .map_err(|error| error.to_string())?;
        self.entries.retain(|note| note.id != id);
        Ok(())
    }

    pub fn results(&self, query: &str) -> Vec<SearchResult> {
        let query = query.trim().to_lowercase();
        let mut matches: Vec<_> = self
            .entries
            .iter()
            .filter_map(|note| {
                let title = note_title(&note.body);
                let title_lower = title.to_lowercase();
                let score = if query.is_empty() {
                    0
                } else if title_lower == query {
                    400
                } else if title_lower.contains(&query) {
                    300
                } else if note.body.to_lowercase().contains(&query) {
                    200
                } else {
                    return None;
                };
                let subtitle = note
                    .body
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .nth(1)
                    .unwrap_or("")
                    .chars()
                    .take(120)
                    .collect();
                let row = result(title, subtitle, score, ResultAction::EditNote(note.id));
                Some((std::cmp::Reverse((score, note.updated_at, note.id)), row))
            })
            .collect();
        matches.sort_by_key(|(rank, _)| *rank);
        let new_note = query.is_empty().then(|| {
            result(
                "New Note".into(),
                "Write a note and save it locally".into(),
                500,
                ResultAction::NewNote,
            )
        });
        new_note
            .into_iter()
            .chain(matches.into_iter().map(|(_, result)| result))
            .collect()
    }
}

fn note_title(body: &str) -> String {
    body.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Untitled Note")
        .chars()
        .take(100)
        .collect()
}

fn result(title: String, subtitle: String, score: u32, action: ResultAction) -> SearchResult {
    SearchResult {
        title,
        subtitle,
        icon: None,
        symbol: Symbol::Snippet,
        kind: if matches!(action, ResultAction::EditNote(_)) {
            "Note"
        } else {
            "Command"
        },
        score,
        usage_id: None,
        usage: Default::default(),
        action,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_edited_multiline_notes_across_restarts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("turan.sqlite3");
        let mut notes = Notes::open(&path).unwrap();
        notes.save(None, "Alışveriş\nEkmek\nSüt").unwrap();
        let results = notes.results("ekmek");
        let ResultAction::EditNote(id) = results[0].action else {
            panic!("Expected saved note")
        };
        notes.save(Some(id), "Alışveriş\nPeynir\nSüt\n").unwrap();
        assert!(notes.save(Some(id), "  ").is_err());
        drop(notes);

        let notes = Notes::open(&path).unwrap();
        assert_eq!(notes.get(id).unwrap().body, "Alışveriş\nPeynir\nSüt\n");
        assert_eq!(notes.results("peynir")[0].title, "Alışveriş");
        assert!(notes.results("ekmek").is_empty());
    }

    #[test]
    fn removes_only_the_selected_note_from_search_and_storage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("turan.sqlite3");
        let mut notes = Notes::open(&path).unwrap();
        notes.save(None, "Shopping").unwrap();
        notes.save(None, "Meeting").unwrap();
        let ResultAction::EditNote(id) = notes.results("shopping")[0].action else {
            panic!("Expected saved note");
        };
        notes.delete(id).unwrap();
        assert!(notes.results("shopping").is_empty());
        drop(notes);

        let notes = Notes::open(&path).unwrap();
        assert!(notes.get(id).is_none());
        assert_eq!(notes.results("meeting")[0].title, "Meeting");
    }

    #[test]
    fn exposes_module_and_inline_capture() {
        let mut results = Vec::new();
        NotesCommand.search("notes", &mut results);
        assert!(matches!(results[0].action, ResultAction::OpenNotes));
        results.clear();
        NotesCommand.search("note alışveriş listesi", &mut results);
        assert!(
            matches!(&results[0].action, ResultAction::CaptureNote(body) if body == "alışveriş listesi")
        );
    }
}
