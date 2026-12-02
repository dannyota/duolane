use super::super::*;
use std::sync::Arc;

#[test]
fn snapshot_counts_outcomes_and_returns_only_selected_events() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let mut ids = Vec::new();
    for status in [
        "running",
        "completed",
        "failed",
        "cancelled",
        "timed_out",
        "cancellation_unconfirmed",
    ] {
        let id = Uuid::new_v4();
        let task = Arc::new(Task::new(status.into(), false));
        task.append_event("agent_message_chunk", json!({"text":"hello"}));
        if status != "running" {
            task.finish(status, None, Some(status.into()));
        }
        hub.inner
            .state
            .lock()
            .unwrap()
            .tasks
            .insert(id.to_string(), task);
        ids.push(id);
    }
    let (project, rows, events) = hub.screen(Some(ids[4]));
    assert_eq!(
        (
            project.running,
            project.done,
            project.failed,
            project.cancelled
        ),
        (1, 1, 3, 1)
    );
    assert_eq!(
        project.last_activity,
        rows.iter()
            .map(|row| row.ended.unwrap_or(row.started))
            .max()
    );
    assert_eq!(
        rows.iter().find(|row| row.id == ids[4]).unwrap().status,
        "timed_out"
    );
    assert_eq!(
        rows.iter().find(|row| row.id == ids[5]).unwrap().status,
        "cancellation_unconfirmed"
    );
    assert_eq!(events.unwrap().task_id, ids[4]);
    assert!(hub.screen(None).2.is_none());
}

#[test]
fn timeout_outcome_uses_final_status_and_prefers_client_error() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let timed = Arc::new(Task::new("s".into(), false));
    timed.finish("timed_out", Some("cancelled".into()), None);
    let id = Uuid::new_v4();
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(id.to_string(), timed);
    let rows = hub.screen(None).1;
    assert_eq!(rows[0].outcome_message.as_deref(), Some("timed_out"));
    let failed = Arc::new(Task::new("s".into(), false));
    failed.finish(
        "timed_out",
        Some("cancelled".into()),
        Some("client error".into()),
    );
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(id.to_string(), failed);
    assert_eq!(
        hub.screen(None).1[0].outcome_message.as_deref(),
        Some("client error")
    );
}

#[test]
fn event_times_are_ordered_and_eviction_is_visible() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let id = Uuid::new_v4();
    let task = Arc::new(Task::new("s".into(), false));
    for _ in 0..300 {
        task.append_event("agent_message_chunk", json!({"text":"a".repeat(1024)}));
    }
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(id.to_string(), task);
    let events = hub.screen(Some(id)).2.unwrap();
    assert!(events.dropped_older);
    assert!(
        events
            .events
            .windows(2)
            .all(|pair| pair[0].received <= pair[1].received)
    );
}

#[test]
fn titles_are_bounded_and_missing_titles_preserve_last_verified_value() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    for n in 0..=super::super::TASK_LIMIT {
        let session: super::super::Session = serde_json::from_value(json!({"session_id": n.to_string(), "workspace": dir.path(), "title": format!("title {n}"), "model": null, "status": null, "last_activity": null, "model_options": []})).unwrap();
        hub.record_title(&session);
    }
    let state = hub.inner.state.lock().unwrap();
    assert_eq!(state.titles.len(), super::super::TASK_LIMIT);
    assert!(!state.titles.iter().any(|(id, _)| id == "0"));
}

#[test]
fn retained_task_title_survives_cache_pressure_and_null_title() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let task_id = Uuid::new_v4();
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(task_id.to_string(), Arc::new(Task::new("0".into(), false)));
    for n in 0..=super::super::TASK_LIMIT {
        let session: super::super::Session = serde_json::from_value(json!({"session_id": n.to_string(), "workspace": dir.path(), "title": format!("title {n}"), "model": null, "status": null, "last_activity": null, "model_options": []})).unwrap();
        hub.record_title(&session);
    }
    let session: super::super::Session = serde_json::from_value(json!({"session_id": "0", "workspace": dir.path(), "title": null, "model": null, "status": null, "last_activity": null, "model_options": []})).unwrap();
    hub.record_title(&session);
    assert_eq!(hub.screen(None).1[0].title.as_deref(), Some("title 0"));
}

#[test]
fn summary_keeps_full_text_and_excludes_event_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let task = Arc::new(Task::new("s".into(), false));
    let text = "x".repeat(300);
    task.append_event("agent_message_chunk", json!({"text":text}));
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(Uuid::new_v4().to_string(), task);
    let event = hub.screen(None).1[0].last_event.clone().unwrap().event;
    assert_eq!(event["text"].as_str().unwrap().len(), 300);
    assert!(event.get("cursor").is_none());
}
