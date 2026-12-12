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
    pub usage: Usage,
    pub action: ResultAction,
}

pub enum ResultAction {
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

pub fn search(providers: &[Box<dyn SearchProvider>], query: &str) -> Vec<SearchResult> {
    let mut results = Vec::new();
    for provider in providers {
        provider.search(query, &mut results);
    }
    let now = crate::usage::now_ms();
    results.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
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
