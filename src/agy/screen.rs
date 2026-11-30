use super::PendingPermission;
use serde_json::Value;
use std::{
    path::PathBuf,
    time::{Instant, SystemTime},
};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct Screen {
    pub started: Instant,
    pub started_wall: SystemTime,
    pub processes_in_use: usize,
    pub process_limit: usize,
    pub projects: Vec<ScreenProject>,
    pub tasks: Vec<ScreenTask>,
    pub selected_events: Option<ScreenEvents>,
    pub pending_count: usize,
    pub pending_generation: u64,
    pub pending: Option<PendingPermission>,
}

#[derive(Clone, Debug)]
pub struct ScreenProject {
    pub path: PathBuf,
    pub running: usize,
    pub done: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub last_activity: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct ScreenTask {
    pub id: Uuid,
    pub project: PathBuf,
    pub session_id: String,
    pub title: Option<String>,
    pub model: Option<String>,
    pub status: String,
    pub outcome_message: Option<String>,
    pub started: Instant,
    pub ended: Option<Instant>,
    pub last_event: Option<ScreenEvent>,
}

#[derive(Clone, Debug)]
pub struct ScreenEvent {
    pub received: Instant,
    pub event: Value,
}

#[derive(Clone, Debug)]
pub struct ScreenEvents {
    pub task_id: Uuid,
    pub events: Vec<ScreenEvent>,
    pub dropped_older: bool,
}
