use crate::command_icons::Symbol;
use std::{
    ffi::OsString,
    io::{self, BufRead, BufReader},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    process::{Command, Stdio},
};

use crate::search::{ResultAction, SearchProvider, SearchResult, title_score};

pub struct FileSearch;

impl SearchProvider for FileSearch {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        if let Some(score) = title_score("file search", &query) {
            results.push(SearchResult {
                title: "File Search".into(),
                subtitle: "Search indexed files and folders".into(),
                icon: None,
                symbol: Symbol::FileSearch,
                kind: "Command",
                score,
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::OpenFileSearch,
            });
        }
    }
}

pub fn find(query: &str) -> io::Result<Vec<SearchResult>> {
    const LIMIT: usize = 100;
    let escaped = query
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('*', "\\*")
        .replace('?', "\\?");
    let predicate = format!(r#"kMDItemFSName == "*{escaped}*"cd"#);
    let mut child = Command::new("/usr/bin/mdfind")
        .args(["-0", &predicate])
        .stdout(Stdio::piped())
        .spawn()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(io::Error::other("Couldn't read Spotlight results."));
    };
    let mut reader = BufReader::new(stdout);
    let mut paths = Vec::new();
    let mut record = Vec::new();
    let read = (|| -> io::Result<()> {
        while paths.len() < LIMIT {
            record.clear();
            if reader.read_until(0, &mut record)? == 0 {
                break;
            }
            if record.last() == Some(&0) {
                record.pop();
            }
            let path = PathBuf::from(OsString::from_vec(record.clone()));
            if path.is_absolute() {
                paths.push(path);
            }
        }
        Ok(())
    })();
    let capped = paths.len() == LIMIT;
    drop(reader);
    if read.is_err() || capped {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    if !status.success() && !capped {
        return Err(io::Error::other("Spotlight search failed."));
    }
    let query = query.to_lowercase();
    let mut results: Vec<_> = paths
        .into_iter()
        .filter_map(|path| {
            let title = path.file_name()?.to_string_lossy().into_owned();
            let score = title_score(&title.to_lowercase(), &query).unwrap_or(0);
            Some(SearchResult {
                title,
                subtitle: path.display().to_string(),
                icon: None,
                symbol: if path.is_dir() {
                    Symbol::Folder
                } else {
                    Symbol::File
                },
                kind: "File",
                score,
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::File(path),
            })
        })
        .collect();
    results.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.subtitle.cmp(&b.subtitle))
    });
    Ok(results)
}
