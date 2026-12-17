use super::hub::RECORD_LIMIT;
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
pub(super) struct RecordStore {
    ids: Mutex<VecDeque<String>>,
    clock: Arc<AtomicU64>,
    used: AtomicU64,
}

impl RecordStore {
    pub(super) fn new(clock: Arc<AtomicU64>) -> Self {
        let store = Self {
            clock,
            ..Self::default()
        };
        store.touch();
        store
    }

    pub(super) fn touch(&self) {
        let used = self.clock.fetch_add(1, Ordering::SeqCst);
        self.used.fetch_max(used, Ordering::SeqCst);
    }

    pub(super) fn used(&self) -> u64 {
        self.used.load(Ordering::SeqCst)
    }

    pub(super) fn remember(&self, id: &str) {
        self.touch();
        let mut ids = self.ids.lock().unwrap_or_else(|e| e.into_inner());
        ids.retain(|item| item != id);
        ids.push_back(id.to_owned());
        while ids.len() > RECORD_LIMIT {
            ids.pop_front();
        }
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.touch();
        self.ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|item| item == id)
    }

    pub(super) fn remove(&self, id: &str) {
        self.touch();
        self.ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|item| item != id);
    }

    pub(super) fn observe(&self, page: &super::session::Page) {
        self.touch();
        let reported: HashSet<&str> = page
            .sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .chain(page.foreign_ids.iter().map(String::as_str))
            .collect();
        self.ids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id| !reported.contains(id.as_str()));
    }

    pub(super) fn records(&self) -> VecDeque<String> {
        self.touch();
        self.ids.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl super::hub::Hub {
    pub(super) fn remember(&self, id: &str) {
        self.inner.records.remember(id);
    }

    pub(super) fn is_remembered(&self, id: &str) -> bool {
        self.inner.records.contains(id)
    }

    pub(super) fn forget(&self, id: &str) {
        self.inner.records.remove(id);
        self.remove_snapshot(id);
    }

    pub(super) fn observe_page(&self, page: &super::session::Page) {
        self.inner.records.observe(page);
        for id in &page.foreign_ids {
            self.remove_snapshot(id);
        }
        for session in &page.sessions {
            self.record_title(session);
        }
    }

    pub(super) fn records(&self) -> VecDeque<String> {
        self.inner.records.records()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oldest_id_is_dropped_at_limit() {
        let records = RecordStore::default();
        for n in 0..=RECORD_LIMIT {
            records.remember(&n.to_string());
        }
        assert!(!records.contains("0"));
        assert!(records.contains(&RECORD_LIMIT.to_string()));
        assert_eq!(records.records().len(), RECORD_LIMIT);
    }
}
