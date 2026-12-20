use std::{env, fs, path::PathBuf};

use crate::{
    command_icons::Symbol,
    search::{ResultAction, SearchResult},
};

pub struct PathCompletion {
    root: PathBuf,
    embedded: bool,
}

impl PathCompletion {
    pub fn new(prefix: &str) -> Option<Self> {
        let home = PathBuf::from(env::var_os("HOME")?);
        let root = if let Some(relative) = prefix.strip_prefix("~/") {
            home.join(relative)
        } else {
            home.join(prefix)
        };
        Some(Self {
            root,
            embedded: !prefix.is_empty(),
        })
    }

    pub fn results(&self, input: &str) -> Vec<SearchResult> {
        const LIMIT: usize = 8;
        let input = input.trim_start();
        let input = if input == "~" && !self.embedded {
            "~/"
        } else {
            input
        };
        if self.embedded && (input.starts_with('/') || input.starts_with("~/")) {
            return Vec::new();
        }

        let (parent, partial) = input
            .rfind('/')
            .map_or(("", input), |index| input.split_at(index + 1));
        let ensure_absolute = !self.embedded && !input.starts_with('/') && !input.starts_with("~/");
        let directory = if let Some(relative) = parent.strip_prefix("~/") {
            self.root.join(relative)
        } else {
            self.root.join(parent)
        };
        let needle = partial.to_lowercase();
        let mut matches = Vec::new();
        for file in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let name = file.file_name();
            let Some(name) = name.to_str() else { continue };
            let normalized_name = name.to_lowercase();
            if name.contains(['\n', '\r'])
                || (!partial.starts_with('.') && name.starts_with('.'))
                || !normalized_name.starts_with(&needle)
            {
                continue;
            }
            let full_path = file.path();
            let directory = file
                .file_type()
                .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && full_path.is_dir()));
            let mut completion = if ensure_absolute {
                full_path.to_string_lossy().into_owned()
            } else {
                format!("{parent}{name}")
            };
            if directory {
                completion.push('/');
            } else if completion == input {
                continue;
            }
            matches.push((
                !directory,
                normalized_name,
                name.to_owned(),
                full_path,
                completion,
            ));
        }
        matches.sort_unstable();
        matches
            .into_iter()
            .take(LIMIT)
            .map(|(is_file, _, name, path, completion)| SearchResult {
                title: name,
                subtitle: path.display().to_string(),
                icon: None,
                symbol: if is_file {
                    Symbol::File
                } else {
                    Symbol::Folder
                },
                kind: if is_file { "File" } else { "Folder" },
                score: 0,
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::CompleteCommandPath(completion),
            })
            .collect()
    }
}

pub fn for_template(prefix: &str) -> Option<PathCompletion> {
    let prefix = prefix.rsplit_once('=').map_or(prefix, |(_, value)| value);
    if prefix.is_empty()
        || (prefix.ends_with('/') && (prefix.starts_with('/') || prefix.starts_with("~/")))
    {
        PathCompletion::new(prefix)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_nested_directories_and_files_with_spaces() {
        let temp = tempfile::tempdir().unwrap();
        let projects = temp.path().join("Projects");
        fs::create_dir(&projects).unwrap();
        fs::create_dir(projects.join("Sample Folder")).unwrap();
        fs::write(projects.join("Sample File.txt"), "").unwrap();
        fs::write(projects.join(".hidden"), "").unwrap();

        let completion = PathCompletion {
            root: temp.path().to_owned(),
            embedded: false,
        };
        let results = completion.results("Projects/Sam");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "Sample Folder");
        assert!(
            matches!(&results[0].action, ResultAction::CompleteCommandPath(value)
            if value == &format!("{}/Sample Folder/", projects.display()))
        );
        assert_eq!(results[1].title, "Sample File.txt");
        assert_eq!(completion.results("Projects/").len(), 2);
        assert_eq!(completion.results("Projects/.")[0].title, ".hidden");

        let embedded = for_template(&format!("{}/", projects.display())).unwrap();
        assert!(
            matches!(&embedded.results("sam")[0].action, ResultAction::CompleteCommandPath(value)
            if value == "Sample Folder/")
        );
    }
}
