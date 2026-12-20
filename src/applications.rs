use crate::command_icons::Symbol;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock},
};

use gpui::{Image, ImageFormat};
use objc2::{AnyThread, rc::autoreleasepool};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
use objc2_foundation::{NSBundle, NSDictionary, NSPoint, NSRect, NSSize, NSString};

use crate::{
    search::{ResultAction, SearchProvider, SearchResult, title_score},
    usage::{UsageStore, now_ms},
};

#[derive(Clone)]
pub struct Applications {
    apps: Arc<[InstalledApp]>,
    usage: Option<Arc<UsageStore>>,
}

struct InstalledApp {
    id: Arc<str>,
    name: String,
    search_name: String,
    location: &'static str,
    path: PathBuf,
    icon: OnceLock<Option<Arc<Image>>>,
}

impl Applications {
    pub fn search_commands(
        &self,
        providers: &[Box<dyn SearchProvider>],
        query: &str,
    ) -> Vec<SearchResult> {
        crate::search::search_with_usage(providers, query, self.usage.as_deref())
    }

    pub fn record_command(&self, result: &SearchResult) {
        if let Some(id) = result.command_usage_id()
            && let Some(store) = &self.usage
            && let Err(error) = store.record_launch(&id, now_ms())
        {
            eprintln!("Couldn't save command usage for {id}: {error}");
        }
    }

    pub fn discover() -> Self {
        let mut apps = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut roots = vec![
            (PathBuf::from("/Applications"), "Applications"),
            (PathBuf::from("/System/Applications"), "System Applications"),
            (
                PathBuf::from("/System/Library/CoreServices/Applications"),
                "System Utilities",
            ),
        ];
        if let Some(home) = std::env::var_os("HOME") {
            roots.insert(
                0,
                (
                    PathBuf::from(home).join("Applications"),
                    "Personal Applications",
                ),
            );
        }
        for (root, location) in roots {
            scan(&root, location, 3, &mut seen, &mut apps);
        }
        let usage = match UsageStore::open_local() {
            Ok(store) => Some(Arc::new(store)),
            Err(error) => {
                eprintln!("Couldn't open Turan's usage database: {error}");
                None
            }
        };
        Self {
            apps: apps.into(),
            usage,
        }
    }

    pub fn cached_icon(&self, bundle_id: &str) -> Option<Arc<Image>> {
        self.apps
            .iter()
            .find(|app| app.id.strip_prefix("bundle:") == Some(bundle_id))
            .and_then(|app| app.icon.get())
            .cloned()
            .flatten()
    }

    pub fn load_icons(&self) {
        for app in self.apps.iter() {
            app.icon
                .get_or_init(|| autoreleasepool(|_| load_icon(&app.path)));
        }
    }
}

fn load_icon(path: &Path) -> Option<Arc<Image>> {
    let path = NSString::from_str(path.to_str()?);
    let icon = NSWorkspace::sharedWorkspace().iconForFile(&path);
    let mut bounds = NSRect::new(NSPoint::new(0., 0.), NSSize::new(64., 64.));
    // AppKit writes into the supplied rectangle. No drawing context or hints are needed.
    let raster = unsafe { icon.CGImageForProposedRect_context_hints(&mut bounds, None, None) }?;
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &raster);
    // PNG encoding needs no custom properties.
    let png = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(Arc::new(Image::from_bytes(ImageFormat::Png, png.to_vec())))
}

fn scan(
    directory: &Path,
    location: &'static str,
    depth: usize,
    seen: &mut std::collections::HashSet<PathBuf>,
    apps: &mut Vec<InstalledApp>,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
        {
            if let Ok(canonical) = path.canonicalize() {
                if canonical.is_dir() && seen.insert(canonical.clone()) {
                    let name = path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned();
                    let search_name = name.to_lowercase();
                    apps.push(InstalledApp {
                        id: app_identity(&canonical).into(),
                        name,
                        search_name,
                        location,
                        path,
                        icon: OnceLock::new(),
                    });
                }
            }
        } else if depth > 0 && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            scan(&path, location, depth - 1, seen, apps);
        }
    }
}

fn app_identity(path: &Path) -> String {
    let bundle_id = autoreleasepool(|_| {
        let path = NSString::from_str(path.to_str()?);
        NSBundle::bundleWithPath(&path)?
            .bundleIdentifier()
            .map(|id| id.to_string())
            .filter(|id| !id.is_empty())
    });
    bundle_id.map_or_else(
        || format!("path:{}", path.display()),
        |id| format!("bundle:{id}"),
    )
}

impl SearchProvider for Applications {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        let usage_snapshot = self.usage.as_ref().map(|store| store.snapshot());
        results.extend(self.apps.iter().filter_map(|app| {
            let score = title_score(&app.search_name, &query)?;
            let path = app.path.clone();
            let id = app.id.clone();
            let store = self.usage.clone();
            Some(SearchResult {
                title: app.name.clone(),
                subtitle: app.location.into(),
                icon: app.icon.get().cloned().flatten(),
                symbol: Symbol::App,
                kind: "Application",
                score,
                usage_id: None,
                usage: usage_snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.get(app.id.as_ref()))
                    .copied()
                    .unwrap_or_default(),
                action: ResultAction::Run(Arc::new(move || {
                    open_target(&path, false)?;
                    if let Some(store) = &store {
                        if let Err(error) = store.record_launch(&id, now_ms()) {
                            eprintln!("Couldn't save Turan usage for {id}: {error}");
                        }
                    }
                    Ok(())
                })),
            })
        }));
    }
}

pub fn open_target(target: impl AsRef<std::ffi::OsStr>, reveal: bool) -> io::Result<()> {
    let mut command = Command::new("/usr/bin/open");
    if reveal {
        command.arg("-R");
    }
    let output = command.arg("--").arg(target).output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}
