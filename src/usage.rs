use std::{
    collections::HashMap,
    path::Path,
    sync::{Mutex, RwLock, RwLockReadGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

const HALF_LIFE_MS: f64 = 7. * 24. * 60. * 60. * 1000.;

#[derive(Clone, Copy, Default)]
pub struct Usage {
    count: i64,
    pub last_opened_at: i64,
    score_at_last_open: f64,
}

impl Usage {
    pub fn score_at(self, at: i64) -> f64 {
        let age = at.saturating_sub(self.last_opened_at).max(0) as f64;
        self.score_at_last_open * decay(age)
    }
}

pub struct UsageStore {
    connection: Mutex<Connection>,
    snapshot: RwLock<HashMap<String, Usage>>,
}

impl UsageStore {
    pub fn open_local() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self::open(&crate::storage::database_path()?)?)
    }

    pub(crate) fn open(path: &Path) -> rusqlite::Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_millis(500))?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS app_usage (
                app_id TEXT NOT NULL PRIMARY KEY,
                launch_count INTEGER NOT NULL,
                last_opened_at INTEGER NOT NULL,
                score_at_last_open REAL NOT NULL
            )",
        )?;
        let snapshot = {
            let mut statement = connection.prepare(
                "SELECT app_id, launch_count, last_opened_at, score_at_last_open FROM app_usage",
            )?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        Usage {
                            count: row.get(1)?,
                            last_opened_at: row.get(2)?,
                            score_at_last_open: row.get(3)?,
                        },
                    ))
                })?
                .collect::<rusqlite::Result<HashMap<_, _>>>()?
        };
        Ok(Self {
            connection: Mutex::new(connection),
            snapshot: RwLock::new(snapshot),
        })
    }

    pub fn snapshot(&self) -> RwLockReadGuard<'_, HashMap<String, Usage>> {
        self.snapshot.read().unwrap_or_else(|err| err.into_inner())
    }

    pub fn record_launch(&self, app_id: &str, opened_at: i64) -> rusqlite::Result<()> {
        let mut connection = self
            .connection
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        // Read and update under the same write transaction, including across Turan processes.
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let previous = transaction
            .query_row(
                "SELECT launch_count, last_opened_at, score_at_last_open FROM app_usage WHERE app_id = ?1",
                [app_id],
                |row| {
                    Ok(Usage {
                        count: row.get(0)?,
                        last_opened_at: row.get(1)?,
                        score_at_last_open: row.get(2)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default();
        let last_opened_at = previous.last_opened_at.max(opened_at);
        let new_usage = Usage {
            count: previous.count.saturating_add(1),
            last_opened_at,
            score_at_last_open: previous.score_at(last_opened_at)
                + decay(last_opened_at.saturating_sub(opened_at) as f64),
        };
        transaction.execute(
            "INSERT INTO app_usage (app_id, launch_count, last_opened_at, score_at_last_open)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(app_id) DO UPDATE SET
                 launch_count = excluded.launch_count,
                 last_opened_at = excluded.last_opened_at,
                 score_at_last_open = excluded.score_at_last_open",
            params![
                app_id,
                new_usage.count,
                new_usage.last_opened_at,
                new_usage.score_at_last_open
            ],
        )?;
        transaction.commit()?;
        self.snapshot
            .write()
            .unwrap_or_else(|err| err.into_inner())
            .insert(app_id.to_owned(), new_usage);
        Ok(())
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn decay(age_ms: f64) -> f64 {
    (-age_ms / HALF_LIFE_MS).exp2()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_frequency_survives_restart_and_overrides_home_screen_bonuses() {
        use crate::search::{SearchProvider, search_with_usage};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("usage.sqlite3");
        let providers: Vec<Box<dyn SearchProvider>> = vec![
            Box::new(crate::calendar::CalendarCommand),
            Box::new(crate::clipboard::ClipboardCommand),
        ];
        let store = UsageStore::open(&path).unwrap();
        let results = search_with_usage(&providers, "", Some(&store));
        let clipboard_id = results
            .iter()
            .find(|r| r.title == "Clipboard History")
            .unwrap()
            .command_usage_id()
            .unwrap();
        let calendar_id = results
            .iter()
            .find(|r| r.title == "Calendar")
            .unwrap()
            .command_usage_id()
            .unwrap();
        let now = now_ms();
        for _ in 0..5 {
            store.record_launch(&clipboard_id, now - 1000).unwrap();
        }
        store.record_launch(&calendar_id, now).unwrap();
        drop(store);
        let reopened = UsageStore::open(&path).unwrap();
        assert_eq!(
            search_with_usage(&providers, "", Some(&reopened))[0].title,
            "Clipboard History"
        );
        // Explicit query relevance still wins over frequency.
        assert_eq!(
            search_with_usage(&providers, "calendar", Some(&reopened))[0].title,
            "Calendar"
        );
    }

    #[test]
    fn stores_counts_and_decayed_scores_across_connections_and_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("usage.sqlite3");
        let first = UsageStore::open(&path).unwrap();
        let second = UsageStore::open(&path).unwrap();
        let one_week = HALF_LIFE_MS as i64;
        let now = one_week * 3;

        first
            .record_launch("bundle:frequent", now - one_week)
            .unwrap();
        second
            .record_launch("bundle:frequent", now - one_week)
            .unwrap();
        first
            .record_launch("bundle:frequent", now - one_week)
            .unwrap();
        second.record_launch("bundle:recent", now).unwrap();
        first
            .record_launch("bundle:old", now - 2 * one_week)
            .unwrap();
        drop(first);
        drop(second);

        let reopened = UsageStore::open(&path).unwrap();
        let usage = reopened.snapshot();
        assert_eq!(usage["bundle:frequent"].count, 3);
        assert_eq!(usage["bundle:frequent"].last_opened_at, now - one_week);
        assert_eq!(usage["bundle:frequent"].score_at(now), 1.5);
        assert_eq!(usage["bundle:recent"].score_at(now), 1.);
        assert_eq!(usage["bundle:old"].score_at(now), 0.25);
    }
}
