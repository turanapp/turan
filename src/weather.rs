use crate::command_icons::Symbol;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{Datelike, NaiveDate, Weekday};
use gpui::Global;
use serde::{Deserialize, de::DeserializeOwned};

use crate::search::{ResultAction, SearchProvider, SearchResult, title_score};

const DAYS: usize = 4;
const TTL: Duration = Duration::from_secs(600);
const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";
const SEARCH_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
const CITY_HINT: &str = "Try weather İstanbul or weather Paris, France";

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum Query {
    Current,
    City(String),
    Place(i64),
}

pub fn parse(text: &str) -> Option<Query> {
    let mut parts = text.trim().splitn(2, char::is_whitespace);
    if !parts.next()?.eq_ignore_ascii_case("weather") {
        return None;
    }
    match parts.next().map(str::trim).filter(|city| !city.is_empty()) {
        None => Some(Query::Current),
        Some(city) if city.len() <= 120 && !city.starts_with('(') => {
            Some(Query::City(city.to_owned()))
        }
        _ => None,
    }
}

#[derive(Clone, Default)]
pub struct Weather(Rc<RefCell<State>>);
impl Global for Weather {}

#[derive(Default)]
struct State {
    cache: HashMap<Query, (Instant, Conditions)>,
    status: Option<(Query, Status)>,
}

pub enum Status {
    Loading,
    LocationUnavailable,
    Failed(&'static str),
}

pub struct Conditions {
    place: String,
    temperature: f64,
    code: u8,
    days: Arc<[ForecastDay]>,
}

pub struct ForecastDay {
    pub date: NaiveDate,
    pub day_name: &'static str,
    pub code: Option<u8>,
    pub low: Option<f64>,
    pub high: Option<f64>,
}

impl Weather {
    pub fn cached(&self, query: &Query) -> bool {
        self.0
            .borrow()
            .cache
            .get(query)
            .is_some_and(|(time, _)| time.elapsed() < TTL)
    }

    pub fn status(&self, query: Query, status: Status) {
        let mut state = self.0.borrow_mut();
        if matches!(status, Status::LocationUnavailable) {
            state.cache.remove(&Query::Current);
        }
        state.status = Some((query, status));
    }

    pub fn save(&self, query: Query, conditions: Conditions) {
        let mut state = self.0.borrow_mut();
        state.cache.retain(|_, (time, _)| time.elapsed() < TTL);
        if state.cache.len() >= 32 {
            if let Some(oldest) = state
                .cache
                .iter()
                .min_by_key(|(_, (time, _))| *time)
                .map(|(key, _)| key.clone())
            {
                state.cache.remove(&oldest);
            }
        }
        state.cache.insert(query, (Instant::now(), conditions));
        state.status = None;
    }
}

impl SearchProvider for Weather {
    fn search(&self, text: &str, results: &mut Vec<SearchResult>) {
        if let Some(query @ Query::City(_)) = parse(text) {
            results.push(self.result(&query));
            return;
        }

        let query = text.trim().to_lowercase();
        let score =
            title_score("weather", &query).max(title_score("weather (search location)", &query));
        if let Some(score) = score {
            results.push(SearchResult {
                title: "Weather".into(),
                subtitle: "Find a city by name".into(),
                icon: None,
                symbol: Symbol::PartlyCloudy,
                kind: "Command",
                score: score.max(1),
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::OpenWeather,
            });
        }
    }
}

impl Weather {
    pub fn result(&self, query: &Query) -> SearchResult {
        let city_hint = if *query == Query::Current {
            "Type a city name to search without location access"
        } else {
            CITY_HINT
        };
        let state = self.0.borrow();
        let (title, subtitle, action) = if let Some((_, data)) = state
            .cache
            .get(query)
            .filter(|(time, _)| time.elapsed() < TTL)
        {
            let title = format!("{} · {:.1} °C", description(data.code), data.temperature);
            let subtitle = format!("{} · Open-Meteo", data.place);
            (
                title,
                subtitle,
                ResultAction::WeatherForecast {
                    code: data.code,
                    days: data.days.clone(),
                },
            )
        } else {
            let status = state
                .status
                .as_ref()
                .filter(|(active, _)| active == query)
                .map(|(_, status)| status);
            match status {
                Some(Status::LocationUnavailable) => (
                    "Location unavailable".into(),
                    city_hint.into(),
                    ResultAction::Info,
                ),
                Some(Status::Failed(message)) => {
                    ((*message).into(), city_hint.into(), ResultAction::Info)
                }
                _ => (
                    "Loading weather…".into(),
                    "Open-Meteo".into(),
                    ResultAction::Info,
                ),
            }
        };
        SearchResult {
            title,
            subtitle,
            icon: None,
            symbol: match &action {
                ResultAction::WeatherForecast { code, .. } => icon(Some(*code)),
                _ => Symbol::Cloud,
            },
            kind: "Weather",
            score: u32::MAX,
            usage_id: None,
            usage: Default::default(),
            action,
        }
    }
}

#[derive(Deserialize)]
struct Geocoding {
    #[serde(default)]
    results: Vec<Place>,
}

#[derive(Clone, Deserialize)]
pub struct Place {
    pub id: i64,
    name: String,
    admin1: Option<String>,
    country: Option<String>,
    latitude: f64,
    longitude: f64,
}

impl Place {
    pub fn result(&self) -> SearchResult {
        SearchResult {
            title: self.name.clone(),
            subtitle: self.area(),
            icon: None,
            symbol: Symbol::Location,
            kind: "City",
            score: 0,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::WeatherCity(self.clone()),
        }
    }

    fn area(&self) -> String {
        self.admin1
            .iter()
            .filter(|area| *area != &self.name)
            .chain(self.country.iter())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn coordinates(self) -> (String, f64, f64) {
        let area = self.area();
        let label = if area.is_empty() {
            self.name
        } else {
            format!("{}, {area}", self.name)
        };
        (label, self.latitude, self.longitude)
    }
}

#[derive(Deserialize)]
struct Forecast {
    current: Current,
    daily: Option<Daily>,
}

#[derive(Deserialize)]
struct Current {
    time: String,
    temperature_2m: f64,
    weather_code: u8,
}

#[derive(Deserialize)]
struct Daily {
    time: Vec<String>,
    #[serde(default)]
    weather_code: Vec<Option<u8>>,
    #[serde(default)]
    temperature_2m_min: Vec<Option<f64>>,
    #[serde(default)]
    temperature_2m_max: Vec<Option<f64>>,
}

impl Forecast {
    fn conditions(self, place: String) -> Conditions {
        let today = self.current.time.split('T').next().and_then(parse_date);
        let tomorrow = today.and_then(|date| date.succ_opt());
        let days: Vec<_> = self
            .daily
            .into_iter()
            .flat_map(|daily| {
                let Daily {
                    time,
                    weather_code,
                    temperature_2m_min,
                    temperature_2m_max,
                } = daily;
                time.into_iter()
                    .take(DAYS)
                    .enumerate()
                    .filter_map(move |(index, date)| {
                        let date = parse_date(&date)?;
                        let day_name = match Some(date) {
                            day if day == today => "Bugün",
                            day if day == tomorrow => "Yarın",
                            _ => weekday_name(date.weekday()),
                        };
                        Some(ForecastDay {
                            date,
                            day_name,
                            code: weather_code.get(index).copied().flatten(),
                            low: temperature_2m_min.get(index).copied().flatten(),
                            high: temperature_2m_max.get(index).copied().flatten(),
                        })
                    })
            })
            .collect();
        Conditions {
            place,
            temperature: self.current.temperature_2m,
            code: self.current.weather_code,
            days: days.into(),
        }
    }
}

fn parse_date(date: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

fn weekday_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "Pazartesi",
        Weekday::Tue => "Salı",
        Weekday::Wed => "Çarşamba",
        Weekday::Thu => "Perşembe",
        Weekday::Fri => "Cuma",
        Weekday::Sat => "Cumartesi",
        Weekday::Sun => "Pazar",
    }
}

pub fn fetch(
    query: Query,
    coordinates: Option<(f64, f64)>,
    selected_place: Option<Place>,
    language: &str,
) -> Result<Conditions, &'static str> {
    let agent = agent();
    let (place, latitude, longitude) = match query {
        Query::Current => {
            let (latitude, longitude) = coordinates.ok_or("Location unavailable")?;
            ("Current Location".to_owned(), latitude, longitude)
        }
        Query::City(city) => geocode(&agent, &city, language, "1")?
            .into_iter()
            .next()
            .ok_or("City not found")?
            .coordinates(),
        Query::Place(id) => selected_place
            .filter(|place| place.id == id)
            .ok_or("City not found")?
            .coordinates(),
    };
    if !(-90. ..=90.).contains(&latitude) || !(-180. ..=180.).contains(&longitude) {
        return Err("Location unavailable");
    }
    let forecast_days = DAYS.to_string();
    let forecast: Forecast = get(
        &agent,
        FORECAST_URL,
        &[
            ("latitude", &format!("{latitude:.3}")),
            ("longitude", &format!("{longitude:.3}")),
            ("current", "temperature_2m,weather_code"),
            ("temperature_unit", "celsius"),
            (
                "daily",
                "weather_code,temperature_2m_min,temperature_2m_max",
            ),
            ("forecast_days", &forecast_days),
            ("timezone", "auto"),
        ],
    )?;
    Ok(forecast.conditions(place))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into()
}

pub fn find_places(city: &str, language: &str) -> Result<Vec<Place>, &'static str> {
    geocode(&agent(), city, language, "8")
}

fn geocode(
    agent: &ureq::Agent,
    city: &str,
    language: &str,
    count: &str,
) -> Result<Vec<Place>, &'static str> {
    let response: Geocoding = get(
        agent,
        SEARCH_URL,
        &[("name", city), ("count", count), ("language", language)],
    )?;
    Ok(response.results)
}

fn get<T: DeserializeOwned>(
    agent: &ureq::Agent,
    url: &str,
    parameters: &[(&str, &str)],
) -> Result<T, &'static str> {
    let request = parameters
        .iter()
        .fold(agent.get(url), |request, &(key, value)| {
            request.query(key, value)
        });
    let mut response = request.call().map_err(|_| "Weather service unavailable")?;
    let body = response
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .map_err(|_| "Weather response could not be read")?;
    serde_json::from_str(&body).map_err(|_| "Weather response unavailable")
}

pub fn description(code: u8) -> &'static str {
    match code {
        0 => "Clear sky",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51 | 53 | 55 => "Drizzle",
        56 | 57 => "Freezing drizzle",
        61 | 63 | 65 => "Rain",
        66 | 67 => "Freezing rain",
        71 | 73 | 75 | 77 => "Snow",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95 => "Thunderstorm",
        96 | 99 => "Thunderstorm with hail",
        _ => "Unknown conditions",
    }
}

pub fn icon(code: Option<u8>) -> Symbol {
    match code {
        Some(0 | 1) => Symbol::Sun,
        Some(2) => Symbol::PartlyCloudy,
        Some(45 | 48) => Symbol::Fog,
        Some(51 | 53 | 55 | 56 | 57 | 61 | 63 | 65 | 66 | 67 | 80..=82) => Symbol::Rain,
        Some(71 | 73 | 75 | 77 | 85 | 86) => Symbol::Snow,
        Some(95 | 96 | 99) => Symbol::Thunder,
        _ => Symbol::Cloud,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_weather_queries_and_shows_cached_conditions() {
        assert_eq!(parse("Weather"), Some(Query::Current));
        assert_eq!(
            parse("weather İzmir, TR"),
            Some(Query::City("İzmir, TR".into()))
        );
        assert_eq!(parse("weathering"), None);

        let weather = Weather::default();
        weather.save(
            Query::Current,
            Conditions {
                place: "Current Location".into(),
                temperature: 12.5,
                code: 61,
                days: Arc::default(),
            },
        );
        let mut results = Vec::new();
        weather.search("weather", &mut results);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Weather");
        assert!(matches!(results[0].action, ResultAction::OpenWeather));
        results = vec![weather.result(&Query::Current)];
        assert_eq!(results[0].title, "Rain · 12.5 °C");
        assert!(results[0].subtitle.ends_with("Open-Meteo"));

        weather.status(Query::Current, Status::LocationUnavailable);
        results.clear();
        results.push(weather.result(&Query::Current));
        assert_eq!(results[0].title, "Location unavailable");
        assert!(!weather.cached(&Query::Current));
    }

    #[test]
    fn named_commands_and_same_name_cities_remain_distinct() {
        let weather = Weather::default();
        let mut results = Vec::new();
        weather.search("Weather (Search Location)", &mut results);
        assert!(matches!(results[0].action, ResultAction::OpenWeather));
        assert_eq!(results[0].title, "Weather");

        let matches: Geocoding = serde_json::from_str(r#"{"results":[
            {"id":2988507,"name":"Paris","admin1":"Île-de-France","country":"France","latitude":48.85,"longitude":2.35},
            {"id":4717560,"name":"Paris","admin1":"Texas","country":"United States","latitude":33.66,"longitude":-95.55}
        ]}"#).unwrap();
        let results: Vec<_> = matches.results.iter().map(Place::result).collect();
        assert_eq!(results[1].subtitle, "Texas, United States");
        assert!(
            matches!(&results[1].action, ResultAction::WeatherCity(place) if place.id == 4717560)
        );
    }

    #[test]
    fn pairs_forecast_codes_and_temperature_ranges_with_local_dates() {
        let forecast: Forecast = serde_json::from_str(
            r#"{
            "current": {"time": "2026-12-11T16:15", "temperature_2m": 10.5, "weather_code": 61},
            "daily": {
                "time": ["2026-12-11", "2026-12-12", "2026-12-13", "2026-12-14"],
                "weather_code": [61, 0, null, 71],
                "temperature_2m_min": [4.5, 3.3, null, -2.1],
                "temperature_2m_max": [11.6, 12.1, 9.5, 1.2]
            }
        }"#,
        )
        .unwrap();
        let conditions = forecast.conditions("İstanbul".into());
        assert_eq!(conditions.days.len(), 4);
        let names: Vec<_> = conditions.days.iter().map(|day| day.day_name).collect();
        assert_eq!(names, ["Bugün", "Yarın", "Pazar", "Pazartesi"]);
        assert_eq!(conditions.days[0].low, Some(4.5));
        assert_eq!(conditions.days[0].high, Some(11.6));
        assert_eq!(icon(conditions.days[1].code), Symbol::Sun);
        assert_eq!(conditions.days[2].low, None);
        assert_eq!(conditions.days[3].date.format("%d.%m").to_string(), "14.12");
        assert_eq!(icon(conditions.days[3].code), Symbol::Snow);
    }
}
