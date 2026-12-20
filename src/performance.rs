use std::{
    mem::{MaybeUninit, size_of},
    ptr,
};

use crate::{
    command_icons::Symbol,
    search::{ResultAction, SearchProvider, SearchResult, title_score},
};

pub const TITLE: &str = "System Performance";

pub struct PerformanceCommand;

impl SearchProvider for PerformanceCommand {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim().to_lowercase();
        let score = [
            TITLE.to_lowercase().as_str(),
            "cpu",
            "ram",
            "memory usage",
            "disk usage",
            "sistem performansı",
        ]
        .into_iter()
        .filter_map(|name| title_score(name, &query))
        .max();
        if let Some(score) = score {
            results.push(SearchResult {
                title: TITLE.into(),
                subtitle: "Live CPU, memory and disk usage".into(),
                icon: None,
                symbol: Symbol::Performance,
                kind: "Command",
                score,
                usage_id: None,
                usage: Default::default(),
                action: ResultAction::OpenPerformance,
            });
        }
    }
}

#[derive(Clone, Copy)]
pub struct Capacity {
    pub used: u64,
    pub total: u64,
}

impl Capacity {
    pub fn percent(self) -> f64 {
        percent(self.used, self.total).unwrap_or_default()
    }
}

#[derive(Clone, Copy, Default)]
pub struct Sample {
    pub cpu: Option<[u32; 4]>,
    pub memory: Option<Capacity>,
    pub disk: Option<Capacity>,
}

unsafe extern "C" {
    fn mach_port_deallocate(
        task: libc::mach_port_t,
        name: libc::mach_port_t,
    ) -> libc::kern_return_t;
}

#[allow(deprecated)] // libc still exposes the Darwin entry points used here.
pub fn sample() -> Sample {
    // The host send right belongs to this call and is released after both reads.
    let host = unsafe { libc::mach_host_self() };
    let cpu = cpu_ticks(host);
    let memory = memory(host);
    unsafe { mach_port_deallocate(libc::mach_task_self(), host) };
    Sample {
        cpu,
        memory,
        disk: disk(),
    }
}

fn cpu_ticks(host: libc::mach_port_t) -> Option<[u32; 4]> {
    let mut stats = MaybeUninit::<libc::host_cpu_load_info>::uninit();
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // HOST_CPU_LOAD_INFO writes at most `count` integers into this structure.
    let status = unsafe {
        libc::host_statistics(
            host,
            libc::HOST_CPU_LOAD_INFO,
            stats.as_mut_ptr().cast(),
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS || count != libc::HOST_CPU_LOAD_INFO_COUNT {
        return None;
    }
    Some(unsafe { stats.assume_init() }.cpu_ticks)
}

fn memory(host: libc::mach_port_t) -> Option<Capacity> {
    // Zero the buffer because older kernels can return a shorter structure.
    let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    let status = unsafe {
        libc::host_statistics64(
            host,
            libc::HOST_VM_INFO64,
            (&mut stats as *mut libc::vm_statistics64).cast(),
            &mut count,
        )
    };
    let needed = (std::mem::offset_of!(libc::vm_statistics64, internal_page_count)
        + size_of::<libc::natural_t>())
        / size_of::<libc::integer_t>();
    if status != libc::KERN_SUCCESS || (count as usize) < needed {
        return None;
    }

    let mut total = 0u64;
    let mut size = size_of::<u64>();
    let status = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&mut total as *mut u64).cast(),
            &mut size,
            ptr::null_mut(),
            0,
        )
    };
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if status != 0 || size != size_of::<u64>() || total == 0 || page_size <= 0 {
        return None;
    }
    // Approximate physical memory in use without reclaimable file cache.
    let used_pages = u64::from(
        stats
            .internal_page_count
            .saturating_sub(stats.purgeable_count),
    ) + u64::from(stats.wire_count)
        + u64::from(stats.compressor_page_count);
    Some(Capacity {
        used: (used_pages * page_size as u64).min(total),
        total,
    })
}

fn disk() -> Option<Capacity> {
    let mut stats = MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::statfs(c"/".as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    let total = stats.f_blocks.saturating_mul(u64::from(stats.f_bsize));
    let free = stats.f_bfree.saturating_mul(u64::from(stats.f_bsize));
    (total > 0).then_some(Capacity {
        used: total.saturating_sub(free),
        total,
    })
}

pub fn cpu_usage(previous: [u32; 4], current: [u32; 4]) -> Option<f64> {
    let delta: [u64; 4] =
        std::array::from_fn(|index| u64::from(current[index].wrapping_sub(previous[index])));
    let total: u64 = delta.iter().sum();
    percent(total - delta[libc::CPU_STATE_IDLE as usize], total)
}

fn percent(used: u64, total: u64) -> Option<f64> {
    (total > 0).then(|| used as f64 * 100. / total as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_cpu_usage_across_counter_rollover_and_ignores_empty_samples() {
        let previous = [u32::MAX - 1, 5, 20, 3];
        assert_eq!(cpu_usage(previous, previous), None);
        assert_eq!(cpu_usage(previous, [2, 7, 29, 3]), Some(40.));
    }

    #[test]
    fn reads_cpu_and_capacities_from_macos() {
        let sample = sample();
        assert!(sample.cpu.is_some());
        for capacity in [sample.memory.unwrap(), sample.disk.unwrap()] {
            assert!(capacity.total > 0);
            assert!(capacity.used <= capacity.total);
        }
    }
}
