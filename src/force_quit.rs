use crate::command_icons::Symbol;
use std::{io, process};

use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};

use crate::{
    applications::Applications,
    search::{ResultAction, SearchProvider, SearchResult, title_score},
};

pub const TITLE: &str = "Force Quit";

pub struct ForceQuitCommand;

impl SearchProvider for ForceQuitCommand {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        let Some(score) = title_score("force quit", &query) else {
            return;
        };
        results.push(SearchResult {
            title: TITLE.into(),
            subtitle: "Close an unresponsive application".into(),
            icon: None,
            symbol: Symbol::Stop,
            kind: "Command",
            score: score + 1,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::OpenForceQuit,
        });
    }
}

#[derive(Clone)]
pub struct RunningApp {
    app: Retained<NSRunningApplication>,
    pub name: String,
    pub pid: i32,
}

impl RunningApp {
    pub fn terminated(&self) -> bool {
        self.app.isTerminated()
    }

    pub fn terminate(&self) -> io::Result<()> {
        if self.terminated() {
            return Ok(());
        }
        if !eligible(&self.app) {
            return Err(io::Error::other(
                "This application is no longer eligible for Force Quit.",
            ));
        }
        if self.app.forceTerminate() || self.terminated() {
            Ok(())
        } else {
            Err(io::Error::other(
                "macOS could not force this application to quit.",
            ))
        }
    }
}

pub fn running_results(query: &str, applications: &Applications) -> Vec<SearchResult> {
    let query = query.trim().to_lowercase();
    let running = NSWorkspace::sharedWorkspace().runningApplications();
    let mut matches: Vec<_> = running
        .iter()
        .filter_map(|app| {
            if !eligible(&app) {
                return None;
            }
            let bundle_id = app.bundleIdentifier().map(|id| id.to_string());
            let name = app
                .localizedName()
                .map(|name| name.to_string())
                .or_else(|| bundle_id.clone())?;
            let pid = app.processIdentifier();
            let score = title_score(&name.to_lowercase(), &query).or_else(|| {
                bundle_id
                    .as_deref()
                    .filter(|id| id.to_lowercase().contains(&query))
                    .map(|_| 1)
            })?;
            let icon = bundle_id
                .as_deref()
                .and_then(|id| applications.cached_icon(id));
            Some(SearchResult {
                title: name.clone(),
                subtitle: format!("PID {pid}"),
                icon,
                symbol: Symbol::App,
                kind: "Running App",
                score,
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::ForceQuit(RunningApp { app, name, pid }),
            })
        })
        .collect();
    matches.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| left.title.to_lowercase().cmp(&right.title.to_lowercase()))
            .then_with(|| left.subtitle.cmp(&right.subtitle))
    });
    matches
}

fn eligible(app: &NSRunningApplication) -> bool {
    let pid = app.processIdentifier();
    pid > 0
        && pid as u32 != process::id()
        && app.activationPolicy() == NSApplicationActivationPolicy::Regular
        && !app.isTerminated()
}

#[derive(Default)]
pub struct EnterKey(bool);

impl EnterKey {
    pub fn is_down(&self) -> bool {
        self.0
    }

    pub fn press(&mut self) {
        self.0 = true;
    }

    pub fn release(&mut self) {
        self.0 = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_enter_before_the_next_force_quit_step() {
        let mut enter = EnterKey::default();
        assert!(!enter.is_down());
        enter.press();
        assert!(enter.is_down());
        enter.release();
        assert!(!enter.is_down());
    }

    #[test]
    fn exposes_force_quit_as_a_separate_command() {
        let mut results = Vec::new();
        ForceQuitCommand.search("force", &mut results);
        assert_eq!(results[0].title, TITLE);
        assert!(matches!(results[0].action, ResultAction::OpenForceQuit));
        results.clear();
        ForceQuitCommand.search("calendar", &mut results);
        assert!(results.is_empty());
    }
}
