use std::io::Write;
use std::time::Duration;

use serde_json::json;

use super::super::run_with;
use super::*;

#[tokio::test(start_paused = true)]
async fn every_line_shows_the_resolved_workspace_path() {
    let dir = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let quoted = format!("'{}'", real.canonicalize().unwrap().display());
    assert_ne!(quoted, format!("'{}'", link.display()));
    let run = |bytes: Vec<u8>, timeout_secs: Option<u64>, steps: Vec<Step>| {
        let link = link.clone();
        async move { notify_with(bytes.as_slice(), BOUND, Ok(link), timeout_secs, steps).await }
    };

    let unreadable_input = run(b"not json".to_vec(), None, vec![]).await;
    assert_eq!(unreadable_input.line(), unreadable(&quoted));

    let failed = run(
        valid().to_string().into_bytes(),
        None,
        vec![Step::Fail("task not found in this workspace")],
    )
    .await;
    assert_eq!(
        failed.line(),
        watch_failed("task not found in this workspace", &quoted)
    );

    let running = run(
        valid().to_string().into_bytes(),
        Some(1),
        vec![
            Step::Reply(json!({"status":"running","next_cursor":1})),
            Step::Hang,
        ],
    )
    .await;
    assert_eq!(
        running.line(),
        format!(
            "Antigravity task {TASK} is still running after 1 seconds; no further report will follow. To keep waiting, run duolane agy wait --workspace {quoted} {TASK} in the background, or read it with agy_get_status and task_id {TASK}."
        )
    );
}

#[test]
fn input_held_open_on_a_real_pipe_does_not_hang_the_runtime() {
    let dir = tempfile::Builder::new().prefix("agy-").tempdir().unwrap();
    let quoted = format!("'{}'", dir.path().canonicalize().unwrap().display());
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(valid().to_string().as_bytes()).unwrap();
    let workspace = dir.path().to_owned();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut stderr = Vec::new();
        let code = run_with(
            Some(std::os::fd::OwnedFd::from(reader)),
            Duration::from_millis(100),
            Ok(workspace),
            None,
            &mut stderr,
        );
        let _ = done.send((code, stderr));
    });
    let (code, stderr) = finished
        .recv_timeout(crate::test_watchdog::TEST_WATCHDOG)
        .expect("notify hung on an open input");
    assert_eq!(code, 2);
    assert_eq!(
        String::from_utf8(stderr).unwrap().trim_end(),
        unreadable(&quoted)
    );
    drop(writer);
}
