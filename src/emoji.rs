use std::{collections::HashMap, path::Path, sync::LazyLock, time::Duration};

use rusqlite::{Connection, params};

use crate::{
    command_icons::Symbol,
    search::{ResultAction, SearchProvider, SearchResult, title_score},
};

const CATALOG: &str = include_str!("../assets/emoji/catalog.tsv");
pub const TITLE: &str = "Emoji & Symbols";

pub struct EmojiCommand;

impl SearchProvider for EmojiCommand {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = normalize(query.trim());
        let score = title_score("emoji & symbols", &query)
            .max(title_score("emojiler", &query))
            .max(title_score("symbols", &query));
        if let Some(score) = score {
            results.push(SearchResult {
                title: TITLE.into(),
                subtitle: "Browse, search and copy emoji".into(),
                icon: None,
                symbol: Symbol::Emoji,
                kind: "Command",
                score,
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::OpenEmoji,
            });
        }
    }
}

// Usage is keyed by the full Unicode sequence so variants keep separate counts.
pub struct EmojiUsage {
    db: Connection,
    ranks: HashMap<String, (i64, i64)>,
}

impl EmojiUsage {
    pub fn open_local() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self::open(&crate::storage::database_path()?)?)
    }

    fn open(path: &Path) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_millis(250))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS emoji_usage (
                glyph TEXT NOT NULL PRIMARY KEY,
                copy_count INTEGER NOT NULL,
                last_copied_at INTEGER NOT NULL
            )",
        )?;
        let ranks = {
            let mut statement =
                db.prepare("SELECT glyph, copy_count, last_copied_at FROM emoji_usage")?;
            statement
                .query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?
        };
        Ok(Self { db, ranks })
    }

    pub fn record_copy(&mut self, glyph: &str, copied_at: i64) -> rusqlite::Result<()> {
        let rank = self.db.query_row(
            "INSERT INTO emoji_usage (glyph, copy_count, last_copied_at)
             VALUES (?1, 1, ?2)
             ON CONFLICT(glyph) DO UPDATE SET
                 copy_count = emoji_usage.copy_count + 1,
                 last_copied_at = MAX(emoji_usage.last_copied_at, excluded.last_copied_at)
             RETURNING copy_count, last_copied_at",
            params![glyph, copied_at],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        self.ranks.insert(glyph.to_owned(), rank);
        Ok(())
    }
}

struct Emoji {
    glyph: &'static str,
    name: &'static str,
    group: &'static str,
    turkish: &'static str,
    keywords: String,
}

static EMOJIS: LazyLock<Vec<Emoji>> = LazyLock::new(|| {
    CATALOG
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let glyph = fields.next()?;
            let name = fields.next()?;
            let group = fields.next()?;
            let turkish = fields.next()?;
            let keywords = normalize(&format!("{name} {group} {turkish} {}", fields.next()?));
            Some(Emoji {
                glyph,
                name,
                group,
                turkish,
                keywords,
            })
        })
        .collect()
});

fn normalize(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|character| match character {
            'ç' => 'c',
            'ğ' => 'g',
            'ı' => 'i',
            'ö' => 'o',
            'ş' => 's',
            'ü' => 'u',
            other => other,
        })
        .filter(|&character| character != '\u{307}')
        .collect()
}

pub fn results(query: &str, usage: Option<&EmojiUsage>) -> Vec<SearchResult> {
    let query = normalize(query.trim());
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut results = Vec::new();
    for emoji in EMOJIS.iter() {
        let score = if query == emoji.glyph {
            500
        } else if terms.is_empty() {
            0
        } else if terms.iter().all(|term| emoji.keywords.contains(term)) {
            let name = normalize(emoji.name);
            let turkish = normalize(emoji.turkish);
            if name == query || turkish == query {
                400
            } else if name.starts_with(&query) || turkish.starts_with(&query) {
                300
            } else {
                200
            }
        } else {
            continue;
        };
        results.push(SearchResult {
            title: emoji.name.into(),
            subtitle: if emoji.turkish.is_empty() {
                emoji.group.into()
            } else {
                format!("{} · {}", emoji.turkish, emoji.group)
            },
            icon: None,
            symbol: Symbol::Emoji,
            kind: "Emoji",
            score,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::Copy(emoji.glyph.into()),
        });
    }
    results.sort_by_key(|result| {
        let rank = match &result.action {
            ResultAction::Copy(glyph) => usage
                .and_then(|usage| usage.ranks.get(glyph))
                .copied()
                .unwrap_or_default(),
            _ => (0, 0),
        };
        std::cmp::Reverse((result.score, rank))
    });
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_emoji_by_turkish_and_english_names_and_copies_full_sequences() {
        for (query, expected) in [
            ("roket", "🚀"),
            ("rocket", "🚀"),
            ("Türkİye", "🇹🇷"),
            ("👩‍🚀", "👩‍🚀"),
        ] {
            let results = results(query, None);
            assert!(
                matches!(&results[0].action, ResultAction::Copy(glyph) if glyph == expected),
                "{query}"
            );
        }
        assert!(results("", None).len() > 3_000);
    }

    #[test]
    fn persists_copy_counts_and_sorts_by_frequency_then_recency() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("turan.sqlite3");
        let mut usage = EmojiUsage::open(&path).unwrap();
        usage.record_copy("🚀", 10).unwrap();
        usage.record_copy("🌙", 20).unwrap();
        usage.record_copy("🚀", 30).unwrap();
        usage.record_copy("🪐", 40).unwrap();
        drop(usage);

        let usage = EmojiUsage::open(&path).unwrap();
        let ranked = results("", Some(&usage));
        let top: Vec<_> = ranked
            .iter()
            .take(3)
            .filter_map(|result| match &result.action {
                ResultAction::Copy(glyph) => Some(glyph.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(top, ["🚀", "🪐", "🌙"]);
        assert!(matches!(&results("crescent moon", Some(&usage))[0].action,
            ResultAction::Copy(glyph) if glyph == "🌙"));
    }
}
