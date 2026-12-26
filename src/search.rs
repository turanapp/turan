use std::{io, sync::Arc};

use gpui::Image;

use crate::usage::Usage;

pub trait SearchProvider {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>);
}

pub struct SearchResult {
    pub title: String,
    pub subtitle: String,
    pub icon: Option<Arc<Image>>,
    pub symbol: crate::command_icons::Symbol,
    pub kind: &'static str,
    pub score: u32,
    /// Stable provider identity; never derive plugin history from display text or query input.
    pub usage_id: Option<String>,
    pub usage: Usage,
    pub action: ResultAction,
}

pub enum ResultAction {
    SecureCopy(
        Arc<dyn Fn() -> Result<crate::plugin_security::GrantedSecret, String> + Send + Sync>,
    ),
    RevealSecret(
        Arc<dyn Fn() -> Result<crate::plugin_security::GrantedSecret, String> + Send + Sync>,
    ),
    Run(Arc<dyn Fn() -> io::Result<()> + Send + Sync>),
    Copy(String),
    CopyImage(Arc<Image>),
    OpenClipboard,
    OpenEmoji,
    OpenNotes,
    NewNote,
    EditNote(i64),
    CaptureNote(String),
    OpenPerformance,
    OpenShutdown,
    ScheduleShutdown(std::time::Duration),
    CancelShutdown,
    EmptyTrash,
    OpenSettings(crate::settings::Tab),
    OpenLibraryEntry(String),
    CompleteCommandPath(String),
    CompletePluginCommand(String),
    OpenPluginView(crate::plugins::PluginQuery),
    OpenFileSearch,
    File(std::path::PathBuf),
    OpenCalendar,
    OpenCalendarEvents,
    OpenForceQuit,
    CenterTuran,
    ForceQuit(crate::force_quit::RunningApp),
    CalendarEvent(Arc<crate::calendar::EventDetails>),
    Info,
    OpenWeather,
    WeatherCity(crate::weather::Place),
    WeatherForecast {
        code: u8,
        days: Arc<[crate::weather::ForecastDay]>,
    },
}

#[cfg(test)]
pub fn search(providers: &[Box<dyn SearchProvider>], query: &str) -> Vec<SearchResult> {
    search_with_usage(providers, query, None)
}

pub fn search_with_usage(
    providers: &[Box<dyn SearchProvider>],
    query: &str,
    usage: Option<&crate::usage::UsageStore>,
) -> Vec<SearchResult> {
    let mut results = Vec::new();
    for provider in providers {
        provider.search(query, &mut results);
    }
    if let Some(store) = usage {
        let snapshot = store.snapshot();
        for result in &mut results {
            if let Some(id) = result.command_usage_id() {
                result.usage = snapshot.get(&id).copied().unwrap_or_default();
            }
        }
    }
    let now = crate::usage::now_ms();
    results.sort_by(|left, right| {
        // Providers use small score bonuses for query matching. On the home
        // screen those bonuses must not override learned usage.
        (if query.trim().is_empty() {
            std::cmp::Ordering::Equal
        } else {
            right.score.cmp(&left.score)
        })
        .then_with(|| {
            right
                .usage
                .score_at(now)
                .total_cmp(&left.usage.score_at(now))
        })
        .then_with(|| right.usage.last_opened_at.cmp(&left.usage.last_opened_at))
        .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
    });
    results
}

impl SearchResult {
    pub fn with_usage_id(mut self, id: String) -> Self {
        self.usage_id = Some(id);
        self
    }
    pub fn command_usage_id(&self) -> Option<String> {
        if matches!(self.action, ResultAction::Info) {
            return None;
        }
        self.usage_id
            .clone()
            .or_else(|| (self.kind == "Command").then(|| format!("command:{}", self.title)))
    }
}

pub fn title_score(title: &str, query: &str) -> Option<u32> {
    if query.is_empty() {
        return Some(0);
    }
    if title == query {
        return Some(400);
    }
    if title.starts_with(query) {
        return Some(300);
    }
    if title.contains(query) {
        return Some(200);
    }

    let mut letters = title.chars();
    let mut gaps = 0usize;
    for wanted in query.chars().filter(|letter| !letter.is_whitespace()) {
        gaps += letters.position(|letter| letter == wanted)?;
    }
    Some(100 - gaps.min(99) as u32)
}
