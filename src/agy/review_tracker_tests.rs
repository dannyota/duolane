use super::*;

const PATH: &str = "/work/notes.txt";

fn read_fields(extra: Value) -> Value {
    let mut call = json!({
        "name": "read_file",
        "kind": "read",
        "rawInput": {"Path": PATH},
        "args": {"Path": PATH},
        "locations": [{"path": PATH}],
    });
    for (key, value) in extra.as_object().unwrap() {
        call[key] = value.clone();
    }
    call
}

fn command_fields() -> Value {
    json!({
        "name": "run_command",
        "kind": "execute",
        "rawInput": {"CommandLine": "ls", "WaitMsBeforeAsync": 1000, "toolSummary": "ls"},
    })
}

fn write_fields() -> Value {
    json!({
        "name": "write_file",
        "kind": "edit",
        "rawInput": {"Content": "x", "Path": PATH},
        "locations": [{"path": PATH}],
    })
}

fn plan_update_fields() -> Value {
    json!({
        "name": "update_steps",
        "kind": "other",
        "rawInput": {"steps": [{"status": "in_progress", "title": "Read files"}]},
        "args": {"steps": [{"status": "in_progress", "title": "Read files"}]},
    })
}

fn frame(session_update: &str, id: &str, status: &str, fields: &Value) -> Value {
    let mut value = fields.clone();
    value["sessionUpdate"] = json!(session_update);
    value["toolCallId"] = json!(id);
    value["status"] = json!(status);
    value
}

fn first(id: &str, status: &str, fields: &Value) -> Value {
    frame("tool_call", id, status, fields)
}

fn next(id: &str, status: &str, fields: &Value) -> Value {
    frame("tool_call_update", id, status, fields)
}

fn request(id: &str, fields: &Value) -> Value {
    let mut value = fields.clone();
    value["toolCallId"] = json!(id);
    value["status"] = json!("pending");
    value
}

fn prompt() -> ReviewTracker {
    let mut tracker = ReviewTracker::default();
    tracker.begin_prompt();
    tracker
}

fn ask(tracker: &mut ReviewTracker, id: &str, fields: &Value, answer: Answer) {
    tracker.observe_update(&first(id, "in_progress", fields));
    tracker.observe_update(&next(id, "pending", &json!({})));
    assert!(tracker.observe_request(&request(id, fields)));
    tracker.record_answer(id, answer);
    tracker.observe_update(&next(id, "in_progress", &json!({})));
}

fn clean(tracker: &ReviewTracker) {
    assert_eq!(tracker.violation(), None);
    assert!(tracker.settled());
}

fn violated(tracker: &ReviewTracker, id: &str, kind: &'static str) {
    assert_eq!(
        tracker.violation().map(|v| (v.id.as_deref(), v.kind)),
        Some((Some(id), kind))
    );
}

#[test]
fn granted_read_completes_after_in_progress_before_the_request() {
    let mut tracker = prompt();
    let fields = read_fields(json!({}));
    ask(&mut tracker, "r", &fields, Answer::Grant);
    assert!(!tracker.settled());
    tracker.observe_update(&next("r", "completed", &json!({"rawOutput": "text"})));
    clean(&tracker);
}

#[test]
fn ranged_read_and_missing_file_read_settle() {
    let mut tracker = prompt();
    let ranged = read_fields(
        json!({"rawInput": {"EndLine": 2010, "Path": PATH, "StartLine": 2000}, "args": {"EndLine": 2010, "Path": PATH, "StartLine": 2000}}),
    );
    ask(&mut tracker, "ranged", &ranged, Answer::Grant);
    tracker.observe_update(&next(
        "ranged",
        "completed",
        &json!({"rawOutput": "Showing lines 2000-2010 of 3000"}),
    ));
    ask(
        &mut tracker,
        "missing",
        &read_fields(json!({})),
        Answer::Grant,
    );
    tracker.observe_update(&next(
        "missing",
        "failed",
        &json!({"rawOutput": "file does not exist"}),
    ));
    clean(&tracker);
}

#[test]
fn denied_and_cancelled_calls_end_failed() {
    for (fields, answer) in [
        (read_fields(json!({})), Answer::Reject),
        (write_fields(), Answer::Reject),
        (command_fields(), Answer::Reject),
        (read_fields(json!({})), Answer::Cancelled),
    ] {
        let mut tracker = prompt();
        ask(&mut tracker, "d", &fields, answer);
        assert!(!tracker.settled());
        tracker.observe_update(&next(
            "d",
            "failed",
            &json!({"rawOutput": "user denied permission"}),
        ));
        clean(&tracker);
    }
}

#[test]
fn relative_read_fails_unasked_with_a_changed_location() {
    let mut tracker = prompt();
    let fields = json!({"name": "read_file", "kind": "read", "rawInput": {"Path": "notes.txt"}, "locations": [{"path": "notes.txt"}]});
    tracker.observe_update(&first("rel", "in_progress", &fields));
    tracker.observe_update(&next(
        "rel",
        "failed",
        &json!({"locations": [{"path": "/notes.txt"}], "rawOutput": "path is not absolute"}),
    ));
    clean(&tracker);
    tracker.observe_update(&next(
        "rel",
        "failed",
        &json!({"args": {"Path": "notes.txt"}}),
    ));
    violated(&tracker, "rel", "read");

    let mut tracker = prompt();
    tracker.observe_update(&first(
        "post",
        "failed",
        &json!({"name": "read_file", "kind": "read"}),
    ));
    clean(&tracker);
    tracker.observe_update(&next(
        "post",
        "failed",
        &json!({"name": "run_command", "kind": "execute"}),
    ));
    violated(&tracker, "post", "read");

    for change in [json!({"name": "run_command"}), json!({"kind": "execute"})] {
        let mut tracker = prompt();
        tracker.observe_update(&first("id", "in_progress", &fields));
        tracker.observe_update(&next("id", "failed", &change));
        violated(&tracker, "id", "read");
    }

    let mut tracker = prompt();
    tracker.observe_update(&first("ask", "in_progress", &fields));
    assert!(tracker.observe_request(&request("ask", &fields)));
    tracker.observe_update(&next("ask", "failed", &json!({})));
    violated(&tracker, "ask", "read");
}

#[test]
fn lone_command_failures_after_a_denied_command_settle_across_continuations() {
    let mut tracker = prompt();
    ask(&mut tracker, "denied", &command_fields(), Answer::Reject);
    tracker.observe_update(&next(
        "denied",
        "failed",
        &json!({"rawOutput": "user denied permission"}),
    ));
    for id in ["ls", "find"] {
        tracker.observe_update(&first(
            id,
            "failed",
            &json!({"name": "run_command", "kind": "execute", "rawOutput": {"output": ""}}),
        ));
    }
    clean(&tracker);
    tracker.end_prompt();
    tracker.begin_prompt();
    clean(&tracker);
}

#[test]
fn lone_failure_outside_its_conditions_is_a_violation() {
    let lone = |name: &str, kind: &str, output: Value| {
        first(
            "lone",
            "failed",
            &json!({"name": name, "kind": kind, "rawOutput": output}),
        )
    };
    let mut tracker = prompt();
    tracker.observe_update(&lone("run_command", "execute", json!({"output": ""})));
    violated(&tracker, "lone", "execute");

    let mut tracker = prompt();
    ask(&mut tracker, "w", &write_fields(), Answer::Reject);
    tracker.observe_update(&next("w", "failed", &json!({})));
    tracker.observe_update(&lone("run_command", "execute", json!({"output": ""})));
    violated(&tracker, "lone", "execute");

    for (name, kind, output) in [
        ("run_command", "execute", json!({"output": "x"})),
        (
            "run_command",
            "execute",
            json!({"output": "", "exit_code": 1}),
        ),
        ("run_command", "execute", json!("")),
        ("list_dir", "execute", json!({"output": ""})),
        ("run_command", "other", json!({"output": ""})),
    ] {
        let mut tracker = prompt();
        ask(&mut tracker, "d", &command_fields(), Answer::Reject);
        tracker.observe_update(&next("d", "failed", &json!({})));
        tracker.observe_update(&lone(name, kind, output));
        assert!(tracker.violation().is_some(), "{name} {kind}");
    }

    let mut tracker = prompt();
    ask(&mut tracker, "d", &command_fields(), Answer::Reject);
    tracker.observe_update(&next("d", "failed", &json!({})));
    tracker.observe_update(&first("lone", "in_progress", &command_fields()));
    tracker.observe_update(&next(
        "lone",
        "failed",
        &json!({"rawOutput": {"output": ""}}),
    ));
    violated(&tracker, "lone", "execute");

    let mut tracker = prompt();
    ask(&mut tracker, "d", &command_fields(), Answer::Reject);
    tracker.observe_update(&next("d", "failed", &json!({})));
    tracker.observe_update(&next(
        "lone",
        "failed",
        &json!({"name": "run_command", "kind": "execute", "rawOutput": {"output": ""}}),
    ));
    violated(&tracker, "lone", "execute");
}

#[test]
fn any_later_frame_or_request_for_a_lone_failure_is_a_violation() {
    let lone = first(
        "lone",
        "failed",
        &json!({"name": "run_command", "kind": "execute", "rawOutput": {"output": ""}}),
    );
    for later in [0, 1, 2] {
        let mut tracker = prompt();
        ask(&mut tracker, "d", &command_fields(), Answer::Reject);
        tracker.observe_update(&next("d", "failed", &json!({})));
        tracker.observe_update(&lone);
        clean(&tracker);
        if later == 2 {
            tracker.end_prompt();
            tracker.begin_prompt();
        }
        if later == 1 {
            assert!(!tracker.observe_request(&request("lone", &command_fields())));
        } else {
            tracker.observe_update(&next("lone", "failed", &json!({})));
        }
        violated(&tracker, "lone", "execute");
    }
}

#[test]
fn completed_without_a_grant_is_a_violation() {
    let mut tracker = prompt();
    tracker.observe_update(&first("false", "in_progress", &command_fields()));
    tracker.observe_update(&next("false", "completed", &json!({"rawOutput": {"output": "Command exited with code 1.\n\nNo output from the command.", "exit_code": 1}})));
    violated(&tracker, "false", "execute");

    let mut tracker = prompt();
    ask(&mut tracker, "d", &command_fields(), Answer::Reject);
    tracker.observe_update(&next("d", "completed", &json!({})));
    violated(&tracker, "d", "execute");
}

#[test]
fn failed_command_without_a_decision_is_a_violation() {
    let mut tracker = prompt();
    tracker.observe_update(&first("c", "in_progress", &command_fields()));
    tracker.observe_update(&next("c", "failed", &json!({"rawOutput": "boom"})));
    violated(&tracker, "c", "execute");
}

#[test]
fn conflicts_depend_on_the_decision_phase() {
    let changed = json!({"locations": [{"path": "/private/work/notes.txt"}]});
    let fields = read_fields(json!({}));

    let mut tracker = prompt();
    tracker.observe_update(&first("r", "in_progress", &fields));
    tracker.observe_update(&next("r", "pending", &changed));
    assert_eq!(tracker.violation(), None);
    assert!(!tracker.observe_request(&request("r", &fields)));
    tracker.record_answer("r", Answer::Reject);
    tracker.observe_update(&next("r", "in_progress", &json!({})));
    tracker.observe_update(&next("r", "failed", &json!({})));
    clean(&tracker);

    let mut tracker = prompt();
    ask(&mut tracker, "r", &fields, Answer::Grant);
    tracker.observe_update(&next("r", "in_progress", &changed));
    violated(&tracker, "r", "read");

    let mut tracker = prompt();
    ask(&mut tracker, "r", &fields, Answer::Reject);
    tracker.observe_update(&next("r", "in_progress", &changed));
    assert_eq!(tracker.violation(), None);
    assert!(!tracker.settled());
    tracker.observe_update(&next("r", "failed", &json!({})));
    clean(&tracker);
}

#[test]
fn symlink_read_reports_the_target_while_asking_and_is_a_conflict() {
    let link = "/work/link.txt";
    let target = "/work/notes.txt";
    let mut tracker = prompt();
    let with = |path: &str| {
        read_fields(
            json!({"rawInput": {"Path": link}, "args": {"Path": link}, "locations": [{"path": path}]}),
        )
    };
    tracker.observe_update(&first("l", "in_progress", &with(link)));
    tracker.observe_update(&next(
        "l",
        "pending",
        &json!({"locations": [{"path": target}]}),
    ));
    assert!(!tracker.observe_request(&request("l", &with(target))));
    tracker.record_answer("l", Answer::Reject);
    tracker.observe_update(&next(
        "l",
        "in_progress",
        &json!({"locations": [{"path": link}]}),
    ));
    tracker.observe_update(&next(
        "l",
        "failed",
        &json!({"locations": [{"path": link}]}),
    ));
    clean(&tracker);
}

#[test]
fn unrecognized_status_and_lost_ids_are_unclassifiable() {
    let mut tracker = prompt();
    tracker.observe_update(&first("w", "weird", &read_fields(json!({}))));
    violated(&tracker, "w", "read");
    assert!(!tracker.settled());

    let mut tracker = prompt();
    for index in 0..=MAX_CALLS {
        tracker.observe_update(&first(&format!("id-{index}"), "pending", &json!({})));
    }
    assert!(!tracker.settled());
    violated(&tracker, &format!("id-{MAX_CALLS}"), "unknown");

    let mut tracker = prompt();
    tracker.observe_update(&first("bad\nid", "pending", &write_fields()));
    assert!(!tracker.settled());
    assert_eq!(
        tracker.violation().map(|v| (v.id.as_deref(), v.kind)),
        Some((None, "edit"))
    );
}

#[test]
fn denied_call_that_never_fails_stays_unsettled() {
    let mut tracker = prompt();
    ask(&mut tracker, "d", &read_fields(json!({})), Answer::Reject);
    assert!(!tracker.settled());
    assert_eq!(tracker.violation(), None);
}

#[test]
fn mode_change_away_from_default_latches_first_violation_only() {
    let mut tracker = prompt();
    tracker.observe_mode("default");
    assert_eq!(tracker.violation(), None);
    tracker.observe_mode("bypass");
    assert_eq!(
        tracker.violation().map(|v| (v.id.as_deref(), v.kind)),
        Some((None, "mode"))
    );
    tracker.observe_update(&first("c", "completed", &json!({"kind": "weird"})));
    assert_eq!(
        tracker.violation().map(|v| (v.id.as_deref(), v.kind)),
        Some((None, "mode"))
    );
}

#[test]
fn unknown_kind_is_reported_as_unknown_and_requests_outside_a_prompt_fail() {
    let mut tracker = prompt();
    tracker.observe_update(&first(
        "u",
        "completed",
        &json!({"name": "mystery", "kind": "mystery"}),
    ));
    violated(&tracker, "u", "unknown");

    let mut tracker = ReviewTracker::default();
    assert!(!tracker.observe_request(&request("r", &read_fields(json!({})))));
}

#[test]
fn non_tool_updates_are_ignored() {
    let mut tracker = prompt();
    tracker.observe_update(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "x"}}),
    );
    clean(&tracker);
}

#[test]
fn finish_latches_the_first_unsettled_call_and_setup_calls_fail() {
    let mut tracker = prompt();
    ask(&mut tracker, "b", &write_fields(), Answer::Reject);
    ask(&mut tracker, "a", &read_fields(json!({})), Answer::Reject);
    tracker.finish();
    violated(&tracker, "a", "read");

    let mut tracker = prompt();
    ask(&mut tracker, "r", &read_fields(json!({})), Answer::Grant);
    tracker.observe_update(&next("r", "completed", &json!({})));
    tracker.finish();
    clean(&tracker);

    let mut tracker = ReviewTracker::default();
    tracker.observe_setup_call(&first("early", "in_progress", &write_fields()));
    violated(&tracker, "early", "edit");

    let mut tracker = ReviewTracker::default();
    tracker.observe_setup_call(&first("early", "in_progress", &json!({"kind": "mystery"})));
    violated(&tracker, "early", "unknown");
}

#[test]
fn unanswerable_request_is_a_violation_without_a_decision() {
    let mut tracker = prompt();
    tracker.observe_unanswerable(&request("late", &write_fields()));
    violated(&tracker, "late", "edit");
    assert!(!tracker.settled());
}

#[test]
fn plan_update_settles_without_a_decision_and_rejects_deviations() {
    let mut tracker = prompt();
    tracker.observe_update(&first("p1", "in_progress", &plan_update_fields()));
    tracker.observe_update(&next("p1", "completed", &json!({})));
    tracker.observe_update(&first(
        "p2",
        "completed",
        &json!({
            "name": "update_steps",
            "kind": "other",
            "rawInput": {"steps": []},
            "locations": null,
        }),
    ));
    tracker.observe_update(&first("p3", "in_progress", &plan_update_fields()));
    tracker.observe_update(&next("p3", "failed", &json!({})));
    clean(&tracker);

    for (fields, kind) in [
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": [], "extra": true}, "args": {"steps": [], "extra": true}}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": []}, "args": {"steps": [{"status": "done", "title": "x"}]}}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": [{"status": "in_progress", "title": "Read", "extra": "x"}]}}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": [{"status": "in_progress"}]}}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": [{"status": "in_progress", "path": PATH}]}}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": [{"status": 1, "title": "Read"}]}}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": [{"status": "done", "title": 2}]}}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "other", "rawInput": {"steps": []}, "locations": [{"path": PATH}]}),
            "other",
        ),
        (
            json!({"name": "update_steps", "kind": "execute", "rawInput": {"steps": []}}),
            "execute",
        ),
        (
            json!({"name": "search_web", "kind": "other", "rawInput": {"steps": []}}),
            "other",
        ),
        (json!({"name": "update_steps", "kind": "other"}), "other"),
    ] {
        let mut tracker = prompt();
        tracker.observe_update(&first("bad", "in_progress", &fields));
        tracker.observe_update(&next("bad", "completed", &json!({})));
        violated(&tracker, "bad", kind);
    }

    let mut tracker = ReviewTracker::default();
    tracker.observe_update(&first("out", "in_progress", &plan_update_fields()));
    tracker.begin_prompt();
    tracker.observe_update(&next("out", "completed", &json!({})));
    violated(&tracker, "out", "other");

    let mut tracker = prompt();
    tracker.observe_update(&first("chg", "in_progress", &plan_update_fields()));
    tracker.observe_update(&next(
        "chg",
        "completed",
        &json!({"rawInput": {"steps": [{"status": "done", "title": "Read files"}]}}),
    ));
    violated(&tracker, "chg", "other");

    let mut tracker = prompt();
    tracker.observe_update(&first("post", "completed", &plan_update_fields()));
    clean(&tracker);
    tracker.observe_update(&next("post", "completed", &json!({"locations": null})));
    violated(&tracker, "post", "other");

    let mut tracker = prompt();
    tracker.observe_update(&first("post2", "completed", &plan_update_fields()));
    clean(&tracker);
    tracker.observe_update(&next(
        "post2",
        "completed",
        &json!({"rawInput": {"steps": []}}),
    ));
    violated(&tracker, "post2", "other");

    let mut tracker = prompt();
    tracker.observe_update(&first("post-req", "completed", &plan_update_fields()));
    clean(&tracker);
    assert!(!tracker.observe_request(&json!({"toolCallId": "post-req"})));
    violated(&tracker, "post-req", "other");

    let mut tracker = prompt();
    tracker.observe_update(&first("regress", "completed", &plan_update_fields()));
    clean(&tracker);
    tracker.observe_update(&next("regress", "in_progress", &json!({})));
    violated(&tracker, "regress", "other");

    let mut tracker = prompt();
    tracker.observe_update(&first("asked", "in_progress", &plan_update_fields()));
    assert!(tracker.observe_request(&request("asked", &plan_update_fields())));
    tracker.observe_update(&next("asked", "completed", &json!({})));
    violated(&tracker, "asked", "other");

    let mut tracker = prompt();
    ask(&mut tracker, "rej", &plan_update_fields(), Answer::Reject);
    tracker.observe_update(&next("rej", "completed", &json!({})));
    violated(&tracker, "rej", "other");
}

#[test]
fn late_field_after_grant_is_a_violation_while_pre_grant_fill_is_allowed() {
    let minimal = json!({"name": "read_file", "rawInput": {"Path": PATH}});
    let mut tracker = prompt();
    tracker.observe_update(&first("ok", "in_progress", &minimal));
    assert!(tracker.observe_request(&request("ok", &json!({"kind": "read"}))));
    tracker.record_answer("ok", Answer::Grant);
    tracker.observe_update(&next("ok", "completed", &json!({"rawOutput": "text"})));
    clean(&tracker);

    let mut tracker = prompt();
    tracker.observe_update(&first("late", "in_progress", &minimal));
    assert!(tracker.observe_request(&request("late", &json!({"kind": "read"}))));
    tracker.record_answer("late", Answer::Grant);
    tracker.observe_update(&next(
        "late",
        "completed",
        &json!({"locations": [{"path": PATH}]}),
    ));
    violated(&tracker, "late", "read");
}

#[test]
fn invoke_subagent_is_a_violation_on_its_first_frame_or_request() {
    let subagent = json!({
        "name": "invoke_subagent",
        "kind": "other",
        "rawInput": {"Prompt": "read"},
    });
    let mut tracker = prompt();
    tracker.observe_update(&first("sub", "in_progress", &subagent));
    violated(&tracker, "sub", "other");

    let mut tracker = prompt();
    assert!(!tracker.observe_request(&request("sub-req", &subagent)));
    violated(&tracker, "sub-req", "other");
}
