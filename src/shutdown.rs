use std::{cell::RefCell, rc::Rc, time::Duration};

use chrono::{DateTime, Local};
use gpui::{App, AppContext, Context, Entity, Global, Task};

use crate::{
    command_icons::Symbol,
    search::{ResultAction, SearchProvider, SearchResult, title_score},
    system_actions,
};

pub const TITLE: &str = "Schedule Shutdown";

#[derive(Default)]
enum State {
    #[default]
    Idle,
    CheckingPermission,
    Scheduled(DateTime<Local>),
    ShuttingDown,
    Failed(String),
}

#[derive(Default, Clone)]
pub struct ShutdownSearch(Rc<RefCell<State>>);

#[derive(Default)]
pub struct ShutdownSchedule {
    search: ShutdownSearch,
    task: Option<Task<()>>,
}

struct GlobalShutdown(Entity<ShutdownSchedule>);
impl Global for GlobalShutdown {}

impl ShutdownSchedule {
    pub fn init(cx: &mut App) {
        let schedule = cx.new(|_| Self::default());
        cx.set_global(GlobalShutdown(schedule));
    }

    pub fn entity(cx: &App) -> Entity<Self> {
        cx.global::<GlobalShutdown>().0.clone()
    }

    pub fn provider(&self) -> ShutdownSearch {
        self.search.clone()
    }

    fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        *self.search.0.borrow_mut() = state;
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if matches!(*self.search.0.borrow(), State::ShuttingDown) {
            return;
        }
        self.task.take();
        self.set_state(State::Idle, cx);
    }

    pub fn schedule(&mut self, delay: Duration, cx: &mut Context<Self>) {
        if matches!(
            *self.search.0.borrow(),
            State::CheckingPermission | State::ShuttingDown
        ) {
            return;
        }
        self.task.take();
        let needs_permission = !matches!(*self.search.0.borrow(), State::Scheduled(_));
        if needs_permission {
            self.set_state(State::CheckingPermission, cx);
        }
        self.task = Some(cx.spawn(async move |this, cx| {
            if needs_permission {
                let permission = cx
                    .background_executor()
                    .spawn(async { system_actions::check_shutdown_permission() })
                    .await;
                if let Err(error) = permission {
                    let _ = this.update(cx, |this, cx| {
                        this.set_state(State::Failed(error.to_string()), cx)
                    });
                    return;
                }
            }
            let Some(deadline) = chrono::TimeDelta::from_std(delay)
                .ok()
                .and_then(|delay| Local::now().checked_add_signed(delay))
            else {
                let _ = this.update(cx, |this, cx| {
                    this.set_state(State::Failed("Choose a shorter delay.".into()), cx)
                });
                return;
            };
            if this
                .update(cx, |this, cx| {
                    this.set_state(State::Scheduled(deadline), cx)
                })
                .is_err()
            {
                return;
            }

            // Recheck the clock after wake and wait only while the schedule is active.
            while let Ok(remaining) = (deadline - Local::now()).to_std() {
                if remaining.is_zero() {
                    break;
                }
                cx.background_executor()
                    .timer(remaining.min(Duration::from_secs(30)))
                    .await;
            }
            if this
                .update(cx, |this, cx| this.set_state(State::ShuttingDown, cx))
                .is_err()
            {
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async { system_actions::shutdown() })
                .await;
            let _ = this.update(cx, |this, cx| {
                let state = match result {
                    Ok(()) => State::Idle,
                    Err(error) => State::Failed(error.to_string()),
                };
                this.set_state(state, cx);
            });
        }));
    }
}

impl ShutdownSearch {
    pub fn options(&self, query: &str) -> Vec<SearchResult> {
        let mut results = Vec::new();
        self.status_result(&mut results, true);
        let query = query.trim().to_lowercase();
        if let Some(delay) = parse_delay(&query) {
            results.push(schedule_result(delay));
        } else if query.is_empty() {
            results.extend(
                [15, 30, 60, 120, 180]
                    .map(|minutes| schedule_result(Duration::from_secs(minutes * 60))),
            );
        }
        results
    }

    fn status_result(&self, results: &mut Vec<SearchResult>, show_error: bool) {
        let (title, subtitle, action) = match &*self.0.borrow() {
            State::Idle => return,
            State::CheckingPermission => (
                "Cancel Scheduled Shutdown",
                "Waiting for macOS Automation permission".into(),
                ResultAction::CancelShutdown,
            ),
            State::Scheduled(deadline) => (
                "Cancel Scheduled Shutdown",
                format!("Scheduled for {}", deadline.format("%d %b · %H:%M:%S")),
                ResultAction::CancelShutdown,
            ),
            State::ShuttingDown => (
                "Shutdown requested",
                "Waiting for macOS".into(),
                ResultAction::Info,
            ),
            State::Failed(message) if show_error => (
                "Couldn't schedule or complete shutdown",
                message.clone(),
                ResultAction::Info,
            ),
            State::Failed(_) => return,
        };
        results.push(result(title.into(), subtitle, 480, action));
    }
}

impl SearchProvider for ShutdownSearch {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        let group = matches!(query.as_str(), "system" | "system actions");
        let score = [
            TITLE.to_lowercase().as_str(),
            "zamanlı kapatma",
            "bilgisayarı kapat",
        ]
        .into_iter()
        .filter_map(|title| title_score(title, &query))
        .max();
        let delay = shutdown_query(&query);
        let cancellation = !query.is_empty()
            && title_score("cancel scheduled shutdown", &query)
                .or_else(|| title_score("kapatmayı iptal et", &query))
                .is_some_and(|score| score >= 200);
        if query.is_empty()
            || group
            || delay.is_some()
            || cancellation
            || matches!(query.as_str(), "cancel shutdown" | "iptal kapatma")
            || score.is_some_and(|score| score >= 200)
        {
            self.status_result(results, !query.is_empty());
        }
        if let Some(delay) = delay {
            results.push(schedule_result(delay));
        } else if group || score.is_some() {
            results.push(result(
                TITLE.into(),
                "Choose a delay or enter a time such as 1h 30m".into(),
                if group {
                    280
                } else {
                    score.unwrap_or_default()
                },
                ResultAction::OpenShutdown,
            ));
        }
    }
}

fn result(title: String, subtitle: String, score: u32, action: ResultAction) -> SearchResult {
    SearchResult {
        title,
        subtitle,
        icon: None,
        symbol: Symbol::Timer,
        kind: "Command",
        score,
        usage_id: None,
        usage: Default::default(),
        action,
    }
}

fn schedule_result(delay: Duration) -> SearchResult {
    let seconds = delay.as_secs();
    let units = [
        (seconds / 3600, "h"),
        (seconds / 60 % 60, "m"),
        (seconds % 60, "s"),
    ];
    let label = units
        .into_iter()
        .filter(|(value, _)| *value > 0)
        .map(|(value, unit)| format!("{value}{unit}"))
        .collect::<Vec<_>>()
        .join(" ");
    result(
        format!("Shut Down in {label}"),
        "Keep Turan running until the scheduled time".into(),
        500,
        ResultAction::ScheduleShutdown(delay),
    )
}

fn shutdown_query(query: &str) -> Option<Duration> {
    if let Some(rest) = query
        .strip_prefix("shutdown ")
        .or_else(|| query.strip_prefix("shut down "))
    {
        return parse_delay(rest.strip_prefix("in ").unwrap_or(rest));
    }
    let delay = query
        .strip_suffix(" sonra bilgisayarı kapat")
        .or_else(|| query.strip_suffix(" sonra kapat"))?;
    parse_delay(delay)
}

fn parse_delay(mut value: &str) -> Option<Duration> {
    let mut seconds = 0u64;
    loop {
        value = value.trim_start();
        if value.is_empty() {
            return (seconds > 0).then(|| Duration::from_secs(seconds));
        }
        let end = value.bytes().take_while(u8::is_ascii_digit).count();
        let amount: u64 = value[..end].parse().ok()?;
        value = value[end..].trim_start();
        let unit_end = value
            .char_indices()
            .find_map(|(index, character)| (!character.is_alphabetic()).then_some(index))
            .unwrap_or(value.len());
        let multiplier = match &value[..unit_end] {
            "h" | "hr" | "hour" | "hours" | "saat" => 3600,
            "m" | "min" | "minute" | "minutes" | "dk" | "dakika" => 60,
            "s" | "sec" | "second" | "seconds" | "sn" | "saniye" => 1,
            _ => return None,
        };
        seconds = seconds.checked_add(amount.checked_mul(multiplier)?)?;
        value = &value[unit_end..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_direct_and_custom_durations_without_defaulting_invalid_input() {
        assert_eq!(
            shutdown_query("shutdown 1h"),
            Some(Duration::from_secs(3600))
        );
        assert_eq!(
            shutdown_query("3 saat sonra bilgisayarı kapat"),
            Some(Duration::from_secs(10800))
        );
        assert_eq!(parse_delay("1h30m"), Some(Duration::from_secs(5400)));
        for value in ["0m", "2", "soon", "1h nonsense", "999999999999999999999h"] {
            assert_eq!(parse_delay(value), None, "{value}");
        }
    }

    #[test]
    fn lists_presets_and_an_active_plan_can_be_cancelled_from_search() {
        let search = ShutdownSearch::default();
        assert!(search.options("").iter().any(|row| matches!(row.action, ResultAction::ScheduleShutdown(delay) if delay == Duration::from_secs(10800))));
        *search.0.borrow_mut() = State::Scheduled(Local::now());
        assert!(matches!(
            search.options("30m")[0].action,
            ResultAction::CancelShutdown
        ));
        let mut results = Vec::new();
        search.search("cancel shutdown", &mut results);
        assert!(
            results
                .iter()
                .any(|row| matches!(row.action, ResultAction::CancelShutdown))
        );
    }
}
