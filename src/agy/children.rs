use std::sync::Mutex;

struct State {
    groups: [u32; 64],
    closed: bool,
}
pub(crate) struct Children {
    state: Mutex<State>,
}
impl Children {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                groups: [0; 64],
                closed: false,
            }),
        }
    }
    pub(super) fn insert(&self, id: u32) -> Option<usize> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return None;
        }
        let slot = state.groups.iter().position(|entry| *entry == 0)?;
        state.groups[slot] = id;
        Some(slot)
    }
    pub(super) fn remove(&self, slot: usize, id: u32) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.groups[slot] == id {
            state.groups[slot] = 0;
        }
    }
    pub(super) fn poll(&self, slot: usize, id: u32, reap: impl FnOnce() -> bool) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let done = reap();
        if done && state.groups[slot] == id {
            state.groups[slot] = 0;
        }
        done
    }
    pub(super) fn kill(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        for id in state.groups {
            if id != 0 {
                unsafe {
                    libc::kill(-(id as libc::pid_t), libc::SIGKILL);
                }
            }
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shutdown_closes_registry_and_preserves_removed_group() {
        use std::os::unix::process::CommandExt;
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("20")
            .process_group(0)
            .spawn()
            .unwrap();
        let registry = Children::new();
        let id = child.id();
        let slot = registry.insert(id).unwrap();
        registry.remove(slot, id);
        registry.kill();
        assert!(registry.insert(id).is_none());
        assert!(child.try_wait().unwrap().is_none());
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
