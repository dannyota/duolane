use super::*;

#[tokio::test]
async fn status_resolves_task_prefix_and_rejects_invalid_or_ambiguous_ids() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        dir.path().join("unused"),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let first = "abcdef12-0000-4000-8000-000000000001";
    let second = "abcdef12-0000-4000-8000-000000000002";
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(first.into(), Arc::new(Task::new("s".into(), false)));
    let request = |id: &str| Request::Status {
        task_id: id.into(),
        cursor: None,
        wait_secs: None,
        include_events: None,
        include_prompt: None,
    };
    assert_eq!(
        hub.request(request("abcdef12")).await.unwrap()["task_id"],
        first
    );
    for (id, expected) in [
        (
            "abcdef1",
            "invalid task ID; use a UUID or a prefix of at least 8 characters",
        ),
        (
            "ABCDEF12",
            "invalid task ID; use a UUID or a prefix of at least 8 characters",
        ),
        ("deadbeef", "task not found in this workspace"),
    ] {
        assert_eq!(
            hub.request(request(id)).await.unwrap_err().to_string(),
            expected
        );
    }
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(second.into(), Arc::new(Task::new("s".into(), false)));
    assert_eq!(
        hub.request(request("abcdef12"))
            .await
            .unwrap_err()
            .to_string(),
        "ambiguous task ID; use a longer prefix"
    );
}

#[tokio::test]
async fn status_options_omit_events_and_retain_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        dir.path().join("unused"),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let task = Arc::new(Task::new("s".into(), false));
    task.append_event_at("test", json!({}), std::time::Instant::now());
    let id = "abcdef12-0000-4000-8000-000000000001";
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(id.into(), task);
    let request: Request = serde_json::from_value(
        json!({"op":"status","task_id":id,"include_events":false,"include_prompt":true}),
    )
    .unwrap();
    let value = hub.request(request).await.unwrap();
    assert!(value.get("events").is_none());
    assert_eq!(value["next_cursor"], 1);
    assert!(value.get("prompt").is_none());
}

#[tokio::test(start_paused = true)]
async fn status_wait_wakes_on_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        "/unused".into(),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let task_id = Uuid::new_v4().to_string();
    let task = Arc::new(Task::new("session".into(), false));
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(task_id.clone(), task);
    let waiter_hub = hub.clone();
    let waiter_id = task_id.clone();
    let waiter = tokio::spawn(async move {
        waiter_hub
            .request(Request::Status {
                task_id: waiter_id,
                cursor: Some(0),
                wait_secs: Some(60),
                include_events: None,
                include_prompt: None,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while hub.inner.stopping.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let started = tokio::time::Instant::now();
    hub.begin_shutdown();
    let status = tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(status["status"], "running");
}

#[tokio::test]
async fn status_without_events_waits_for_terminal_state_and_omits_unset_fields() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        dir.path().join("unused"),
        super::super::local::Workspace::resolve(dir.path()).unwrap(),
        false,
    )
    .unwrap();
    let task = Arc::new(Task::new("s".into(), false));
    task.append_event_at("test", json!({}), std::time::Instant::now());
    let id = "abcdef12-0000-4000-8000-000000000001";
    hub.inner
        .state
        .lock()
        .unwrap()
        .tasks
        .insert(id.into(), task.clone());
    let request: Request = serde_json::from_value(
        json!({"op":"status","task_id":id,"wait_secs":60,"include_events":false}),
    )
    .unwrap();
    let default_request: Request =
        serde_json::from_value(json!({"op":"status","task_id":id})).unwrap();
    let default_wire = serde_json::to_value(default_request).unwrap();
    assert!(default_wire.get("include_events").is_none());
    assert!(default_wire.get("include_prompt").is_none());
    let serialized = serde_json::to_value(&request).unwrap();
    assert!(serialized.get("include_prompt").is_none());
    let other = hub.clone();
    let started = std::time::Instant::now();
    let waiter = tokio::spawn(async move { other.request(request).await.unwrap() });
    tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, async {
        while task.changed.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(!waiter.is_finished());
    task.finish("completed", None, None);
    let result = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result["status"], "completed");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert_eq!(result["next_cursor"], 1);
    assert!(result.get("events").is_none());
}
