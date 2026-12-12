use std::{
    collections::HashMap,
    ffi::{CStr, OsStr},
    mem::{MaybeUninit, size_of},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    ptr,
    time::Instant,
};

use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};

pub struct Application {
    pid: libc::pid_t,
    name: String,
    contents: Option<PathBuf>,
}

pub fn running_applications() -> Vec<Application> {
    let mut apps: Vec<_> = NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|app| app.activationPolicy() != NSApplicationActivationPolicy::Prohibited)
        .filter_map(|app| {
            let pid = app.processIdentifier();
            let name = app.localizedName()?.to_string();
            let contents = app
                .bundleURL()
                .and_then(|url| url.path())
                .map(|path| PathBuf::from(path.to_string()).join("Contents"));
            (pid > 0).then_some(Application {
                pid,
                name,
                contents,
            })
        })
        .collect();
    // A separately launched nested app takes precedence over its enclosing bundle.
    apps.sort_by_key(|app| {
        std::cmp::Reverse(
            app.contents
                .as_ref()
                .map_or(0, |path| path.components().count()),
        )
    });
    apps
}

#[derive(Clone, Copy)]
struct Counters {
    started: u64,
    cpu_ns: u64,
    memory: u64,
}

impl Counters {
    fn cpu_since(self, previous: Self, elapsed: f64) -> Option<f64> {
        if self.started != previous.started || elapsed <= 0. {
            return None;
        }
        let delta = self.cpu_ns.checked_sub(previous.cpu_ns)?;
        Some(delta as f64 / 1_000_000_000. / elapsed * 100.)
    }
}

pub struct ApplicationSample {
    at: Instant,
    processes: HashMap<libc::pid_t, (usize, Counters)>,
    apps: Vec<Application>,
}

pub struct AppUsage {
    pub name: String,
    pub cpu: Option<f64>,
    pub memory: u64,
}

#[derive(Default)]
pub struct Rankings {
    pub cpu: Vec<AppUsage>,
    pub memory: Vec<AppUsage>,
}

impl ApplicationSample {
    pub fn read(apps: Vec<Application>) -> Self {
        let at = Instant::now();
        let mut pids = process_ids();
        pids.extend(apps.iter().map(|app| app.pid));
        pids.sort_unstable();
        pids.dedup();
        let processes = pids
            .into_iter()
            .filter_map(|pid| {
                let app_index = apps.iter().position(|app| app.pid == pid).or_else(|| {
                    let path = process_path(pid)?;
                    apps.iter().position(|app| {
                        app.contents
                            .as_ref()
                            .is_some_and(|contents| path.starts_with(contents))
                    })
                })?;
                Some((pid, (app_index, process_usage(pid)?)))
            })
            .collect();
        Self {
            at,
            processes,
            apps,
        }
    }

    pub fn rank(&self, previous: Option<&Self>) -> Rankings {
        const LIMIT: usize = 5;
        let mut totals = vec![(None::<f64>, 0u64); self.apps.len()];
        for (&pid, &(index, current)) in &self.processes {
            let (cpu, memory) = &mut totals[index];
            *memory = memory.saturating_add(current.memory);
            if let Some(previous) = previous
                && let Some(&(_, old)) = previous.processes.get(&pid)
                && let Some(delta) =
                    current.cpu_since(old, self.at.duration_since(previous.at).as_secs_f64())
            {
                *cpu = Some(cpu.unwrap_or_default() + delta);
            }
        }
        let mut cpu: Vec<_> = (0..totals.len())
            .filter(|&i| totals[i].0.is_some())
            .collect();
        let mut memory: Vec<_> = (0..totals.len()).filter(|&i| totals[i].1 > 0).collect();
        cpu.sort_by(|&a, &b| {
            totals[b]
                .0
                .unwrap_or_default()
                .total_cmp(&totals[a].0.unwrap_or_default())
                .then_with(|| self.apps[a].name.cmp(&self.apps[b].name))
                .then_with(|| self.apps[a].pid.cmp(&self.apps[b].pid))
        });
        memory.sort_by(|&a, &b| {
            totals[b]
                .1
                .cmp(&totals[a].1)
                .then_with(|| self.apps[a].name.cmp(&self.apps[b].name))
                .then_with(|| self.apps[a].pid.cmp(&self.apps[b].pid))
        });
        let row = |i: usize| AppUsage {
            name: self.apps[i].name.clone(),
            cpu: totals[i].0,
            memory: totals[i].1,
        };
        Rankings {
            cpu: cpu.into_iter().take(LIMIT).map(row).collect(),
            memory: memory.into_iter().take(LIMIT).map(row).collect(),
        }
    }
}

fn process_ids() -> Vec<libc::pid_t> {
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut pids = vec![0; count as usize + 64];
    let bytes = (pids.len() * size_of::<libc::pid_t>()) as libc::c_int;
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate(count.max(0) as usize);
    pids.retain(|&pid| pid > 0);
    pids
}

fn process_path(pid: libc::pid_t) -> Option<PathBuf> {
    let mut bytes = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let count = unsafe { libc::proc_pidpath(pid, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    if count <= 0 {
        return None;
    }
    let path = CStr::from_bytes_until_nul(&bytes).ok()?;
    Some(PathBuf::from(OsStr::from_bytes(path.to_bytes())))
}

fn process_usage(pid: libc::pid_t) -> Option<Counters> {
    let mut stats = MaybeUninit::<libc::rusage_info_v2>::uninit();
    let status =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, stats.as_mut_ptr().cast()) };
    if status != 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    Some(Counters {
        started: stats.ri_proc_start_abstime,
        cpu_ns: stats.ri_user_time.saturating_add(stats.ri_system_time),
        memory: stats.ri_phys_footprint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn aggregates_helpers_and_excludes_reused_pids_from_cpu_deltas() {
        let app = |pid, name: &str| Application {
            pid,
            name: name.into(),
            contents: None,
        };
        let counters = |started, cpu_ns, memory| Counters {
            started,
            cpu_ns,
            memory,
        };
        let at = Instant::now();
        let previous = ApplicationSample {
            at,
            apps: vec![app(1, "Browser"), app(3, "Editor")],
            processes: HashMap::from([
                (1, (0, counters(1, 1_000_000_000, 100))),
                (2, (0, counters(2, 2_000_000_000, 500))),
                (3, (1, counters(3, 1_000_000_000, 400))),
            ]),
        };
        let current = ApplicationSample {
            at: at + Duration::from_secs(1),
            apps: vec![app(1, "Browser"), app(3, "Editor")],
            processes: HashMap::from([
                (1, (0, counters(1, 1_250_000_000, 100))),
                (2, (0, counters(2, 3_000_000_000, 500))),
                (3, (1, counters(4, 4_000_000_000, 400))),
            ]),
        };
        let rankings = current.rank(Some(&previous));
        assert_eq!(rankings.cpu.len(), 1);
        assert_eq!(rankings.cpu[0].cpu, Some(125.));
        assert_eq!(rankings.memory[0].name, "Browser");
        assert_eq!(rankings.memory[0].memory, 600);
        assert!(current.rank(None).cpu.is_empty());
    }

    #[test]
    fn reads_current_process_counters_on_macos() {
        let sample = process_usage(std::process::id() as libc::pid_t).unwrap();
        assert!(sample.memory > 0);
        assert!(sample.started > 0);
    }
}
