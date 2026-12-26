pub(crate) use crate::process_group::Children;

pub(super) const PROCESS_LIMIT: usize = 50;

pub(super) fn try_acquire(processes: &std::sync::atomic::AtomicUsize) -> bool {
    try_acquire_below(processes, PROCESS_LIMIT)
}

pub(super) fn try_acquire_below(processes: &std::sync::atomic::AtomicUsize, limit: usize) -> bool {
    use std::sync::atomic::Ordering;
    let limit = limit.min(PROCESS_LIMIT);
    processes
        .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < limit).then_some(n + 1)
        })
        .is_ok()
}

pub(crate) struct ProcessPermit {
    pub(super) processes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub(super) lease: Box<dyn Send + Sync>,
}
impl Drop for ProcessPermit {
    fn drop(&mut self) {
        self.processes
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        let _ = &self.lease;
    }
}
