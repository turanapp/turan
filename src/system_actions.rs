use crate::command_icons::Symbol;
use std::{io, process::Command, sync::Arc};

use crate::search::{ResultAction, SearchProvider, SearchResult, title_score};

pub struct SystemActions;

// Finder.sdef defines the empty command as Apple event fndrempt.
const EMPTY_TRASH_SCRIPT: &str = r#"tell application "Finder" to «event fndrempt»"#;

pub fn empty_trash() -> io::Result<()> {
    execute(EMPTY_TRASH_SCRIPT)
}

pub fn check_shutdown_permission() -> io::Result<()> {
    execute(r#"tell application "Finder" to get name"#)
}

pub fn shutdown() -> io::Result<()> {
    // Finder.sdef exposes fndrshut as the normal, non-forced macOS shutdown request.
    execute(r#"tell application "Finder" to «event fndrshut»"#)
}

impl SearchProvider for SystemActions {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return;
        }
        let group = matches!(query.as_str(), "system" | "system actions");
        for (title, subtitle, script, symbol) in [
            (
                "Lock Screen",
                "Lock the current macOS session",
                r#"tell application "System Events" to keystroke "q" using {control down, command down}"#,
                Symbol::Lock,
            ),
            (
                "Toggle Dark Mode",
                "Switch the macOS appearance",
                r#"tell application "System Events" to tell appearance preferences to set dark mode to not dark mode"#,
                Symbol::Moon,
            ),
            (
                "Empty Trash",
                "Ask before permanently deleting items in Trash",
                EMPTY_TRASH_SCRIPT,
                Symbol::Trash,
            ),
        ] {
            let Some(score) = (if group {
                Some(300)
            } else {
                title_score(&title.to_lowercase(), &query)
            }) else {
                continue;
            };
            results.push(SearchResult {
                title: title.into(),
                subtitle: subtitle.into(),
                icon: None,
                symbol,
                kind: "Command",
                score,
                usage_id: None,
                usage: Default::default(),
                action: if script == EMPTY_TRASH_SCRIPT {
                    ResultAction::EmptyTrash
                } else {
                    ResultAction::Run(Arc::new(move || execute(script)))
                },
            });
        }
    }
}

fn execute(script: &'static str) -> io::Result<()> {
    let output = Command::new("/usr/bin/osascript")
        .args(["-e", script])
        .output()?;
    let error = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        Ok(())
    } else if error.trim_end().ends_with("(-128)") {
        Err(io::Error::new(io::ErrorKind::Interrupted, "Cancelled."))
    } else if error.trim_end().ends_with("(-1743)") || error.trim_end().ends_with("(1002)") {
        Err(io::Error::other(
            "Allow Turan in macOS Privacy & Security → Automation or Accessibility.",
        ))
    } else {
        Err(io::Error::other(error.trim().to_owned()))
    }
}
