use crate::command_icons::Symbol;
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

use gpui::{App, AppContext, Entity, Global};
use objc2_foundation::{NSLocale, NSString};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;

use crate::{
    search::{ResultAction, SearchProvider, SearchResult},
    storage::database_path,
    usage::now_ms,
};

const TTL_MS: i64 = 3_600_000;
const RETRY: Duration = Duration::from_secs(60);
const RATES_URL: &str = "https://api.frankfurter.dev/v2/rates?base=EUR";
type Error = Box<dyn std::error::Error + Send + Sync>;

pub struct Currency {
    local: Option<PathBuf>,
    data: CurrencySearch,
}

#[derive(Clone)]
pub struct CurrencySearch(Rc<RefCell<State>>);

struct State {
    default_code: String,
    rates: Option<Snapshot>,
    refreshing: bool,
}

struct Snapshot {
    fetched_at: i64,
    quotes: HashMap<String, Quote>,
}

#[derive(Deserialize)]
struct Quote {
    date: String,
    base: String,
    quote: String,
    rate: f64,
}

struct CurrencyEntity(Entity<Currency>);
impl Global for CurrencyEntity {}

impl Currency {
    pub fn start(cx: &mut App) {
        let local = database_path()
            .map_err(|error| eprintln!("Couldn't open currency storage: {error}"))
            .ok();
        let (saved_code, rates) = local
            .as_deref()
            .and_then(|path| match load(path) {
                Ok(data) => Some(data),
                Err(error) => {
                    eprintln!("Couldn't load currency storage: {error}");
                    None
                }
            })
            .unwrap_or_default();
        let default_code = saved_code.unwrap_or_else(system_currency);
        let history = cx.new(|_| Self {
            local: local.clone(),
            data: CurrencySearch(Rc::new(RefCell::new(State {
                default_code,
                rates,
                refreshing: false,
            }))),
        });
        cx.set_global(CurrencyEntity(history.clone()));
        cx.spawn(async move |cx| {
            loop {
                let Ok(remaining) = history.update(cx, |history, _| {
                    history
                        .data
                        .0
                        .borrow()
                        .rates
                        .as_ref()
                        .map_or(0, |rates| rates.remaining(now_ms()))
                }) else {
                    break;
                };
                if remaining > 0 {
                    cx.background_executor()
                        .timer(Duration::from_millis(remaining as u64))
                        .await;
                    continue;
                }

                if history
                    .update(cx, |history, cx| {
                        history.data.0.borrow_mut().refreshing = true;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                let path = local.clone();
                let fetched = cx
                    .background_executor()
                    .spawn(async move { fetch(path.as_deref()) })
                    .await;
                let retry = fetched.is_err();
                if history
                    .update(cx, |history, cx| {
                        let mut state = history.data.0.borrow_mut();
                        state.refreshing = false;
                        match fetched {
                            Ok(snapshot) => state.rates = Some(snapshot),
                            Err(error) => eprintln!("Couldn't refresh exchange rates: {error}"),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                if retry {
                    cx.background_executor().timer(RETRY).await;
                }
            }
        })
        .detach();
    }

    pub fn entity(cx: &App) -> Entity<Self> {
        cx.global::<CurrencyEntity>().0.clone()
    }

    pub fn provider(&self) -> CurrencySearch {
        self.data.clone()
    }

    pub fn default_code(&self) -> String {
        self.data.0.borrow().default_code.clone()
    }

    pub fn available_codes(&self) -> Vec<String> {
        let state = self.data.0.borrow();
        // The catalogue stays useful even after the numeric rates have expired.
        let mut codes: Vec<_> = match &state.rates {
            Some(snapshot) => snapshot.quotes.keys().cloned().collect(),
            None => NSLocale::commonISOCurrencyCodes()
                .iter()
                .map(|code| code.to_string())
                .collect(),
        };
        codes.extend(["EUR".into(), state.default_code.clone()]);
        codes.sort_unstable();
        codes.dedup();
        codes
    }

    pub fn save_default(&mut self, input: &str) -> Result<String, String> {
        let code = currency_code(input.trim()).ok_or("Enter a three-letter currency code.")?;
        let supported_by_provider = self
            .data
            .0
            .borrow()
            .rates
            .as_ref()
            .is_some_and(|snapshot| snapshot.quotes.contains_key(&code));
        if !supported_by_provider
            && !NSLocale::ISOCurrencyCodes().containsObject(&NSString::from_str(&code))
        {
            return Err("Enter a valid currency code, such as TRY, USD, or EUR.".into());
        }
        let path = self
            .local
            .as_deref()
            .ok_or("Local settings are unavailable.")?;
        let connection = connect(path).map_err(|error| error.to_string())?;
        connection
            .execute(
                "INSERT INTO currency_preferences (id, code) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET code = excluded.code",
                [&code],
            )
            .map_err(|error| error.to_string())?;
        self.data.0.borrow_mut().default_code = code.clone();
        Ok(code)
    }
}

impl SearchProvider for CurrencySearch {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let Some((amount, source, target)) = parse(query) else {
            return;
        };
        let state = self.0.borrow();
        let target = target.as_deref().unwrap_or(&state.default_code);
        let unavailable = |message: &str| SearchResult {
            title: message.into(),
            subtitle: "Frankfurter".into(),
            icon: None,
            symbol: Symbol::Currency,
            kind: "Currency",
            score: u32::MAX,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::Info,
        };
        let Some(snapshot) = state
            .rates
            .as_ref()
            .filter(|rates| rates.remaining(now_ms()) > 0)
        else {
            results.push(unavailable(if state.refreshing {
                "Updating exchange rates…"
            } else {
                "Exchange rates unavailable"
            }));
            return;
        };
        let Some((converted, rate, date)) = snapshot.convert(amount, &source, target) else {
            results.push(unavailable("Currency pair unavailable"));
            return;
        };
        let rounded = format!("{converted:.6}");
        let value = rounded.trim_end_matches('0').trim_end_matches('.');
        let title = format!("{value} {target}");
        results.push(SearchResult {
            title: title.clone(),
            subtitle: format!(
                "1 {source} = {} {target} · Frankfurter · {date}",
                format_rate(rate),
            ),
            icon: None,
            symbol: Symbol::Currency,
            kind: "Currency",
            score: u32::MAX,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::Copy(title),
        });
    }
}

fn format_rate(rate: f64) -> String {
    if !(1e-8..1e9).contains(&rate) {
        return format!("{rate:.6e}");
    }
    format!("{rate:.8}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn system_currency() -> String {
    NSLocale::currentLocale()
        .currencyCode()
        .and_then(|code| currency_code(&code.to_string()))
        .unwrap_or_else(|| "USD".into())
}

fn currency_code(code: &str) -> Option<String> {
    (code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_alphabetic()))
        .then(|| code.to_ascii_uppercase())
}

pub fn is_query(query: &str) -> bool {
    parse(query).is_some()
}

fn parse(query: &str) -> Option<(f64, String, Option<String>)> {
    let mut parts = query.split_whitespace();
    let amount: f64 = parts.next()?.replace(',', ".").parse().ok()?;
    if !amount.is_finite() {
        return None;
    }
    let source = currency_code(parts.next()?)?;
    let target = match parts.next() {
        None => None,
        Some(to) if to.eq_ignore_ascii_case("to") => Some(currency_code(parts.next()?)?),
        _ => return None,
    };
    parts.next().is_none().then_some((amount, source, target))
}

impl Snapshot {
    fn decode(body: &str, fetched_at: i64) -> Result<Self, Error> {
        let quotes: HashMap<_, _> = serde_json::from_str::<Vec<Quote>>(body)?
            .into_iter()
            .filter(|quote| {
                quote.base == "EUR"
                    && currency_code(&quote.quote).as_deref() == Some(&quote.quote)
                    && quote.rate.is_finite()
                    && quote.rate > 0.
                    && !quote.date.is_empty()
            })
            .map(|quote| (quote.quote.clone(), quote))
            .collect();
        if !quotes.contains_key("USD") {
            return Err("The response did not include EUR/USD.".into());
        }
        Ok(Self { fetched_at, quotes })
    }

    fn remaining(&self, now: i64) -> i64 {
        if now < self.fetched_at {
            0
        } else {
            TTL_MS
                .saturating_sub(now.saturating_sub(self.fetched_at))
                .max(0)
        }
    }

    fn convert(&self, amount: f64, source: &str, target: &str) -> Option<(f64, f64, &str)> {
        let eur = self.quotes.get("USD")?;
        let rate = |code| {
            if code == "EUR" {
                Some((1., None))
            } else {
                self.quotes
                    .get(code)
                    .map(|quote| (quote.rate, Some(quote.date.as_str())))
            }
        };
        let (from, from_date) = rate(source)?;
        let (to, to_date) = rate(target)?;
        let rate = to / from;
        let value = amount * rate;
        let date = from_date
            .into_iter()
            .chain(to_date)
            .min()
            .unwrap_or(&eur.date);
        (rate.is_finite() && rate > 0. && value.is_finite()).then_some((value, rate, date))
    }
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_millis(500))?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS currency_preferences (
             id INTEGER PRIMARY KEY CHECK(id = 1), code TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS currency_cache (
             id INTEGER PRIMARY KEY CHECK(id = 1), fetched_at INTEGER NOT NULL, body TEXT NOT NULL
         );",
    )?;
    Ok(connection)
}

fn load(path: &Path) -> rusqlite::Result<(Option<String>, Option<Snapshot>)> {
    let connection = connect(path)?;
    let code: Option<String> = connection
        .query_row(
            "SELECT code FROM currency_preferences WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let snapshot: Option<(i64, String)> = connection
        .query_row(
            "SELECT fetched_at, body FROM currency_cache WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok((
        code.and_then(|code| currency_code(&code)),
        snapshot.and_then(|(time, body)| Snapshot::decode(&body, time).ok()),
    ))
}

fn fetch(path: Option<&Path>) -> Result<Snapshot, Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .into();
    let body = agent
        .get(RATES_URL)
        .call()?
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_string()?;
    let snapshot = Snapshot::decode(&body, now_ms())?;
    if let Some(path) = path {
        let save = connect(path).and_then(|connection| {
            connection.execute(
                "INSERT INTO currency_cache (id, fetched_at, body) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET fetched_at = excluded.fetched_at, body = excluded.body
             WHERE currency_cache.fetched_at <= excluded.fetched_at",
                params![snapshot.fetched_at, body],
            )
        });
        if let Err(error) = save {
            eprintln!("Couldn't save the exchange-rate cache: {error}");
        }
    }
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATES: &str = r#"[
      {"base":"EUR","quote":"USD","rate":1.2,"date":"2026-12-10"},
      {"base":"EUR","quote":"TRY","rate":48,"date":"2026-12-09"}
    ]"#;

    #[test]
    fn converts_default_and_explicit_targets_and_expires_after_one_hour() {
        let time = now_ms();
        let snapshot = Snapshot::decode(RATES, time).unwrap();
        assert_eq!(snapshot.remaining(time + TTL_MS - 1), 1);
        assert_eq!(snapshot.remaining(time + TTL_MS), 0);
        let provider = CurrencySearch(Rc::new(RefCell::new(State {
            default_code: "TRY".into(),
            rates: Some(snapshot),
            refreshing: false,
        })));
        for (query, expected) in [
            ("3 usd", "120 TRY"),
            ("3 USD to eur", "2.5 EUR"),
            ("1,5 usd", "60 TRY"),
        ] {
            let mut results = Vec::new();
            provider.search(query, &mut results);
            assert!(matches!(&results[0].action, ResultAction::Copy(value) if value == expected));
        }
        let mut results = Vec::new();
        provider.search("1000 try to usd", &mut results);
        assert_eq!(results[0].title, "25 USD");
        assert_eq!(
            results[0].subtitle,
            "1 TRY = 0.025 USD · Frankfurter · 2026-12-09"
        );
        assert_eq!(format_rate(1e-10), "1.000000e-10");
        assert!(parse("3 usd to").is_none());
        assert!(parse("2+2").is_none());
    }

    #[test]
    fn reopens_saved_currency_and_quote_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("turan.sqlite3");
        let provider = CurrencySearch(Rc::new(RefCell::new(State {
            default_code: "USD".into(),
            rates: None,
            refreshing: false,
        })));
        let mut currencies = Currency {
            local: Some(path.clone()),
            data: provider,
        };
        assert_eq!(currencies.save_default("try").unwrap(), "TRY");
        assert!(currencies.save_default("ZZZ").is_err());
        let time = now_ms();
        connect(&path)
            .unwrap()
            .execute(
                "INSERT INTO currency_cache (id, fetched_at, body) VALUES (1, ?1, ?2)",
                params![time, RATES],
            )
            .unwrap();
        let (saved, snapshot) = load(&path).unwrap();
        assert_eq!(saved.as_deref(), Some("TRY"));
        assert_eq!(snapshot.unwrap().remaining(time), TTL_MS);
    }
}
