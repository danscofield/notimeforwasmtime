//! FORK: lightweight counters for restore/call profiling. Not part of upstream Hyperlight.
//! `take()` returns and resets (name, count, total nanoseconds) for each probe point.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

pub(crate) struct Probe {
    pub name: &'static str,
    count: AtomicU64,
    ns: AtomicU64,
}

impl Probe {
    pub(crate) const fn new(name: &'static str) -> Self {
        Probe { name, count: AtomicU64::new(0), ns: AtomicU64::new(0) }
    }
    pub(crate) fn add(&self, since: Instant) {
        self.count.fetch_add(1, Relaxed);
        self.ns.fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
    }
}

pub(crate) static VCPU_RUN: Probe = Probe::new("hv_vcpu_run (each VM entry until exit)");
pub(crate) static VCPU_RECREATE: Probe = Probe::new("vCPU destroy + create (after a restore)");
pub(crate) static VCPU_SYNC: Probe = Probe::new("vCPU register sync before run");
pub(crate) static RESTORE_MEMORY: Probe = Probe::new("restore: memory and mappings");
pub(crate) static RESTORE_VCPU: Probe = Probe::new("restore: reset_vcpu + sregs");
pub(crate) static RESTORE_TOTAL: Probe = Probe::new("restore: total");

static ALL: [&Probe; 6] = [&VCPU_RUN, &VCPU_RECREATE, &VCPU_SYNC, &RESTORE_MEMORY, &RESTORE_VCPU, &RESTORE_TOTAL];

/// Returns (name, count, total ns) for every probe and resets them.
pub fn take() -> Vec<(&'static str, u64, u64)> {
    ALL.iter()
        .map(|p| (p.name, p.count.swap(0, Relaxed), p.ns.swap(0, Relaxed)))
        .collect()
}

/// FORK: what the in-place vCPU reset covers: (system registers restored, general and special
/// registers restored, SIMD/FP registers restored, readable system registers that could not be
/// written back). All zero until a vCPU has been created with HL_FORK_VCPU_RESET=inplace.
pub fn inplace_reset_coverage() -> (u64, u64, u64, u64) {
    (COV[0].load(Relaxed), COV[1].load(Relaxed), COV[2].load(Relaxed), COV[3].load(Relaxed))
}
pub(crate) static COV: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

impl Probe {
    pub(crate) fn count_one(&self) {
        self.count.fetch_add(1, Relaxed);
    }
}
/// FORK: number of stage-2 write faults on protected scratch pages.
pub(crate) static PROTECT_FAULT: Probe = Probe::new("stage-2 write faults on protected scratch pages");
/// FORK: (count, total ns) and reset.
pub fn take_protect_faults() -> u64 {
    PROTECT_FAULT.count.swap(0, Relaxed)
}

static VERIFY_RESTORES: AtomicU64 = AtomicU64::new(0);
static VERIFY_BAD_RESTORES: AtomicU64 = AtomicU64::new(0);
static VERIFY_BAD_PAGES: AtomicU64 = AtomicU64::new(0);
pub(crate) fn record_verify(differing_pages: u64) {
    VERIFY_RESTORES.fetch_add(1, Relaxed);
    if differing_pages > 0 {
        VERIFY_BAD_RESTORES.fetch_add(1, Relaxed);
        VERIFY_BAD_PAGES.fetch_add(differing_pages, Relaxed);
    }
}
/// FORK test hook (HL_FORK_TEST_VERIFY=1): (restores checked, restores where scratch did not
/// equal the golden image after the copy, total differing 16 KiB pages), and reset.
pub fn take_verify() -> (u64, u64, u64) {
    (VERIFY_RESTORES.swap(0, Relaxed), VERIFY_BAD_RESTORES.swap(0, Relaxed), VERIFY_BAD_PAGES.swap(0, Relaxed))
}
