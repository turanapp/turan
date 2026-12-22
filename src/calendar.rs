use crate::command_icons::Symbol;
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use chrono::{DateTime, Datelike, Days, Local, Months, NaiveDate, TimeZone};
use futures::channel::oneshot;
use objc2::{
    msg_send,
    rc::{Retained, autoreleasepool},
    runtime::Bool,
    sel,
};
use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEvent, EKEventStore};
use objc2_foundation::{NSArray, NSBundle, NSDate, NSError, NSObjectProtocol, NSString};
use url::Url;

use crate::search::{ResultAction, SearchProvider, SearchResult, title_score};

pub const ACCESS_DENIED: &str =
    "Allow Turan to read Calendar in System Settings → Privacy & Security → Calendars.";
pub const SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars";

pub fn needs_settings() -> bool {
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    matches!(
        status,
        EKAuthorizationStatus::Denied | EKAuthorizationStatus::Restricted
    )
}

pub struct CalendarCommand;

impl SearchProvider for CalendarCommand {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        for (title, name, description, action) in [
            (
                "Calendar",
                "calendar",
                "Open the monthly calendar",
                ResultAction::OpenCalendar,
            ),
            (
                "Calendar Events",
                "calendar events",
                "See upcoming events",
                ResultAction::OpenCalendarEvents,
            ),
        ] {
            let Some(score) = title_score(name, &query) else {
                continue;
            };
            results.push(SearchResult {
                title: title.into(),
                subtitle: description.into(),
                icon: None,
                symbol: if matches!(action, ResultAction::OpenCalendar) {
                    Symbol::Calendar
                } else {
                    Symbol::Agenda
                },
                kind: "Command",
                score: if query == "calendar" { 401 } else { score + 1 },
                usage_id: None,
                usage: Default::default(),
                action,
            });
        }
    }
}

pub struct MonthCalendar {
    pub selected: NaiveDate,
}

impl MonthCalendar {
    pub fn weeks(&self) -> Vec<[Option<NaiveDate>; 7]> {
        let Some(first) = self.selected.with_day(1) else {
            return Vec::new();
        };
        let first_column = u64::from(first.weekday().num_days_from_monday());
        (0..6)
            .map(|week| {
                std::array::from_fn(|column| {
                    let offset = week * 7 + column as u64;
                    if offset < first_column {
                        first.checked_sub_days(Days::new(first_column - offset))
                    } else {
                        first.checked_add_days(Days::new(offset - first_column))
                    }
                })
            })
            .collect()
    }

    pub fn step_month(&mut self, forward: bool) {
        let target = if forward {
            self.selected.checked_add_months(Months::new(1))
        } else {
            self.selected.checked_sub_months(Months::new(1))
        };
        if let Some(target) = target {
            self.selected = target;
        }
    }

    pub fn step_day(&mut self, days: i32) {
        if let Some(target) = self
            .selected
            .checked_add_signed(chrono::Duration::days(i64::from(days)))
        {
            self.selected = target;
        }
    }
}

type PermissionRequest = (Retained<EKEventStore>, oneshot::Receiver<bool>);

pub fn request_access() -> Result<Option<PermissionRequest>, &'static str> {
    if NSBundle::mainBundle()
        .objectForInfoDictionaryKey(&NSString::from_str("NSCalendarsFullAccessUsageDescription"))
        .is_none()
    {
        return Err("Launch Turan with cargo run to enable Calendar access.");
    }
    match unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) } {
        EKAuthorizationStatus::FullAccess => return Ok(None),
        EKAuthorizationStatus::NotDetermined | EKAuthorizationStatus::WriteOnly => {}
        _ => return Err(ACCESS_DENIED),
    }
    let store = unsafe { EKEventStore::new() };
    let (sender, receiver) = oneshot::channel();
    let sender = Mutex::new(Some(sender));
    // EventKit may call this completion handler off the main thread.
    let completion = RcBlock::new(move |granted: Bool, _: *mut NSError| {
        if let Ok(mut sender) = sender.lock() {
            if let Some(sender) = sender.take() {
                let _ = sender.send(granted.as_bool());
            }
        }
    });
    unsafe {
        if store.respondsToSelector(sel!(requestFullAccessToEventsWithCompletion:)) {
            store.requestFullAccessToEventsWithCompletion(RcBlock::as_ptr(&completion));
        } else {
            #[allow(deprecated)]
            store.requestAccessToEntityType_completion(
                EKEntityType::Event,
                RcBlock::as_ptr(&completion),
            );
        }
    }
    Ok(Some((store, receiver)))
}

pub struct CalendarEvent {
    pub title: String,
    from: DateTime<Local>,
    to: DateTime<Local>,
    all_day: bool,
    schedule: String,
    calendar: Option<String>,
    details: Arc<EventDetails>,
}

pub struct EventDetails {
    pub title: String,
    pub start: String,
    pub end: String,
    pub location: Option<String>,
    pub notes: Option<String>,
    pub link: Option<EventLink>,
}

pub struct EventLink {
    pub url: Url,
    pub is_meeting: bool,
}

impl CalendarEvent {
    pub fn occurs_on(&self, day: NaiveDate) -> bool {
        let first = self.from.date_naive();
        day == first
            || (day > first
                && (day < self.to.date_naive()
                    || (day == self.to.date_naive() && self.to.time() != chrono::NaiveTime::MIN)))
    }

    pub fn time_on(&self, day: NaiveDate) -> String {
        if self.all_day {
            return "All day".into();
        }
        let start = if self.from.date_naive() < day {
            "00:00".into()
        } else {
            self.from.format("%H:%M").to_string()
        };
        let end = if self.to.date_naive() > day {
            "24:00".into()
        } else {
            self.to.format("%H:%M").to_string()
        };
        format!("{start}–{end}")
    }

    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.title.to_lowercase().contains(&query)
            || self.schedule.to_lowercase().contains(&query)
            || self
                .calendar
                .as_ref()
                .is_some_and(|name| name.to_lowercase().contains(&query))
    }

    pub fn result(&self) -> SearchResult {
        let subtitle = match &self.calendar {
            Some(calendar) => format!("{} · {calendar}", self.schedule),
            None => self.schedule.clone(),
        };
        SearchResult {
            title: self.title.clone(),
            subtitle,
            icon: None,
            symbol: Symbol::Agenda,
            kind: "Event",
            score: 0,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::CalendarEvent(self.details.clone()),
        }
    }
}

pub fn events() -> Result<Vec<CalendarEvent>, &'static str> {
    let today = Local::now().date_naive();
    let next_week = today
        .checked_add_days(Days::new(7))
        .ok_or("Couldn't calculate the calendar dates.")?;
    events_between(today, next_week)
}

pub fn has_read_access() -> bool {
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    status == EKAuthorizationStatus::FullAccess
}

pub fn events_between(
    first: NaiveDate,
    end_exclusive: NaiveDate,
) -> Result<Vec<CalendarEvent>, &'static str> {
    if !has_read_access() {
        return Err(ACCESS_DENIED);
    }
    let boundary = |date: chrono::NaiveDate| {
        // A few time zones skip midnight on clock-change dates.
        (0..24).find_map(|hour| {
            Local
                .from_local_datetime(&date.and_hms_opt(hour, 0, 0)?)
                .earliest()
        })
    };
    let start = boundary(first).ok_or("Couldn't calculate the start of the calendar range.")?;
    let end = boundary(end_exclusive).ok_or("Couldn't calculate the end of the calendar range.")?;

    autoreleasepool(|_| {
        // The store and all fetched objects stay on this worker thread.
        let store = unsafe { EKEventStore::new() };
        let start_date = NSDate::dateWithTimeIntervalSince1970(start.timestamp() as f64);
        let end_date = NSDate::dateWithTimeIntervalSince1970(end.timestamp() as f64);
        let predicate = unsafe {
            store.predicateForEventsWithStartDate_endDate_calendars(&start_date, &end_date, None)
        };
        // EventKit permits nil if the predicate has no matches.
        let found: Option<Retained<NSArray<EKEvent>>> =
            unsafe { msg_send![&*store, eventsMatchingPredicate: &*predicate] };
        let Some(found) = found else {
            return Ok(Vec::new());
        };
        let mut events: Vec<_> = found
            .iter()
            .filter_map(|event| {
                let from = local_date(&*unsafe { event.startDate() })?;
                let to = local_date(&*unsafe { event.endDate() })?;
                let title = unsafe { event.title() }.to_string();
                let all_day = unsafe { event.isAllDay() };
                let calendar = unsafe { event.calendar() }
                    .map(|calendar| unsafe { calendar.title() }.to_string());
                let location =
                    non_empty(unsafe { event.location() }.map(|value| value.to_string()));
                let notes = non_empty(unsafe { event.notes() }.map(|value| value.to_string()));
                let event_url = unsafe { event.URL() }
                    .and_then(|url| url.absoluteString())
                    .map(|value| value.to_string());
                let link = event_link(event_url.as_deref(), location.as_deref(), notes.as_deref());
                let title = if title.trim().is_empty() {
                    "Untitled event".into()
                } else {
                    title
                };
                let (start, end) = detail_dates(from, to, all_day);
                Some((
                    from,
                    CalendarEvent {
                        title: title.clone(),
                        from,
                        to,
                        all_day,
                        schedule: schedule(from, to, all_day),
                        calendar,
                        details: Arc::new(EventDetails {
                            title,
                            start,
                            end,
                            location,
                            notes,
                            link,
                        }),
                    },
                ))
            })
            .collect();
        events.sort_by_key(|(start, _)| *start);
        Ok(events.into_iter().map(|(_, event)| event).collect())
    })
}

fn local_date(date: &NSDate) -> Option<DateTime<Local>> {
    let seconds = date.timeIntervalSince1970();
    if !seconds.is_finite() {
        return None;
    }
    DateTime::from_timestamp(seconds.floor() as i64, 0).map(|date| date.with_timezone(&Local))
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn detail_dates(from: DateTime<Local>, to: DateTime<Local>, all_day: bool) -> (String, String) {
    if all_day {
        // EventKit's end date is exclusive for all-day events.
        let last_day = to
            .date_naive()
            .pred_opt()
            .unwrap_or_else(|| from.date_naive())
            .max(from.date_naive());
        (
            format!("{} · All day", from.format("%d.%m.%Y")),
            format!("{} · All day", last_day.format("%d.%m.%Y")),
        )
    } else {
        (
            from.format("%d.%m.%Y · %H:%M").to_string(),
            to.format("%d.%m.%Y · %H:%M").to_string(),
        )
    }
}

fn web_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some()).then_some(url)
}

fn is_meeting_url(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    [
        "meet.google.com",
        "zoom.us",
        "zoom.com",
        "teams.microsoft.com",
        "teams.live.com",
        "webex.com",
        "meet.jit.si",
        "whereby.com",
        "meet.goto.com",
    ]
    .iter()
    .any(|domain| {
        host == *domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn event_link(
    event_url: Option<&str>,
    location: Option<&str>,
    notes: Option<&str>,
) -> Option<EventLink> {
    let explicit = event_url.and_then(web_url);
    let embedded = location
        .into_iter()
        .chain(notes)
        .flat_map(|text| {
            text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\''))
        })
        .filter_map(|part| {
            let start = part.find("https://").or_else(|| part.find("http://"))?;
            web_url(part[start..].trim_end_matches([')', ']', '}', '.', ',', ';']))
        });
    explicit
        .iter()
        .cloned()
        .chain(embedded)
        .find(is_meeting_url)
        .map(|url| EventLink {
            url,
            is_meeting: true,
        })
        .or_else(|| {
            explicit.map(|url| EventLink {
                url,
                is_meeting: false,
            })
        })
}

fn schedule(from: DateTime<Local>, to: DateTime<Local>, all_day: bool) -> String {
    if all_day {
        let last = to
            .date_naive()
            .pred_opt()
            .unwrap_or_else(|| from.date_naive());
        if last > from.date_naive() {
            format!(
                "{} – {} · All day",
                from.format("%d.%m"),
                last.format("%d.%m")
            )
        } else {
            format!("{} · All day", from.format("%d.%m"))
        }
    } else if from.date_naive() == to.date_naive() {
        format!("{}–{}", from.format("%d.%m · %H:%M"), to.format("%H:%M"))
    } else {
        format!(
            "{} – {}",
            from.format("%d.%m · %H:%M"),
            to.format("%d.%m · %H:%M")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_month_days_under_monday_first_headers() {
        let date = |year, month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
        let mut calendar = MonthCalendar {
            selected: date(2028, 1, 31),
        };
        calendar.step_month(true);
        assert_eq!(calendar.selected, date(2028, 2, 29));
        let weeks = calendar.weeks();
        assert_eq!(weeks[0][0], Some(date(2028, 1, 31)));
        assert_eq!(weeks[0][1], Some(date(2028, 2, 1)));
        assert_eq!(weeks[4][2], Some(date(2028, 3, 1)));
        calendar.step_day(1);
        assert_eq!(calendar.selected, date(2028, 3, 1));
    }

    #[test]
    fn exposes_calendar_command_and_filters_agenda() {
        let mut results = Vec::new();
        CalendarCommand.search("cal", &mut results);
        assert_eq!(results[0].title, "Calendar");
        assert!(matches!(results[0].action, ResultAction::OpenCalendar));
        assert_eq!(results[1].title, "Calendar Events");
        assert!(matches!(
            results[1].action,
            ResultAction::OpenCalendarEvents
        ));
        let at = |hour| Local.with_ymd_and_hms(2026, 12, 11, hour, 30, 0).unwrap();
        let event = CalendarEvent {
            from: at(9),
            to: at(10),
            all_day: false,
            title: "Team planning".into(),
            schedule: "11.12 · 09:30–10:30".into(),
            calendar: Some("Work".into()),
            details: Arc::new(EventDetails {
                title: "Team planning".into(),
                start: "11.12.2026 · 09:30".into(),
                end: "11.12.2026 · 10:30".into(),
                location: Some("Room A".into()),
                notes: Some(
                    "Agenda
Next steps"
                        .into(),
                ),
                link: None,
            }),
        };
        let day = event.from.date_naive();
        assert!(event.occurs_on(day));
        assert_eq!(event.time_on(day), "09:30–10:30");
        assert!(!event.occurs_on(day.succ_opt().unwrap()));
        assert!(event.matches("PLANNING"));
        assert!(event.matches("09:30"));
        assert!(event.matches("work"));
        assert!(!event.matches("Lunch"));
        let result = event.result();
        assert_eq!(result.subtitle, "11.12 · 09:30–10:30 · Work");
        let ResultAction::CalendarEvent(details) = result.action else {
            panic!("Missing event details");
        };
        assert_eq!(
            details.notes.as_deref(),
            Some(
                "Agenda
Next steps"
            )
        );
        assert_eq!(details.location.as_deref(), Some("Room A"));
        assert_eq!(details.start, "11.12.2026 · 09:30");
        assert_eq!(details.end, "11.12.2026 · 10:30");
    }

    #[test]
    fn marks_only_days_overlapped_by_an_event() {
        let at = |day, hour| Local.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap();
        let mut event = CalendarEvent {
            from: at(11, 21),
            to: at(12, 0),
            all_day: false,
            title: "Event".into(),
            schedule: String::new(),
            calendar: None,
            details: Arc::new(EventDetails {
                title: "Event".into(),
                start: String::new(),
                end: String::new(),
                location: None,
                notes: None,
                link: None,
            }),
        };
        let first = event.from.date_naive();
        let next = event.to.date_naive();
        assert!(event.occurs_on(first));
        assert!(!event.occurs_on(next));
        assert_eq!(event.time_on(first), "21:00–24:00");

        event.to = at(12, 2);
        assert!(event.occurs_on(next));
        assert_eq!(event.time_on(next), "00:00–02:00");

        event.all_day = true;
        assert_eq!(event.time_on(next), "All day");
    }

    #[test]
    fn finds_a_meeting_url_in_notes_and_preserves_other_event_links() {
        let link = event_link(
            Some("https://example.org/agenda"),
            Some("Room C"),
            Some("Join at (https://us02web.zoom.us/j/123?pwd=abc)."),
        )
        .unwrap();
        assert!(link.is_meeting);
        assert_eq!(link.url.as_str(), "https://us02web.zoom.us/j/123?pwd=abc");

        let link = event_link(Some("https://example.org/agenda"), None, None).unwrap();
        assert!(!link.is_meeting);
        assert!(
            event_link(
                Some("file:///tmp/agenda"),
                None,
                Some("https://zoom.us.example.org/")
            )
            .is_none()
        );
    }
}
