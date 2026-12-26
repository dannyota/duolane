use super::*;
use std::os::unix::fs::PermissionsExt;

const NOTICE: &str = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 70h23m28s.";
const THIRD_PARTY_NOTICE: &str = "⚠ Third-party quota reached. Please switch to Gemini models or upgrade your subscription to increase your limits. Resets in 1h50m38s.";

async fn check(updates: Vec<Value>, reason: &str, status: &str, expected_reason: &str) -> Outcome {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(
        dir.path().join("updates"),
        serde_json::to_vec(&updates).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.path().join("reason"), reason).unwrap();
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
with open('updates') as f: updates = json.load(f)
with open('reason') as f: reason = f.read()
for update in updates:
    print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':update}}), flush=True)
print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':reason}}), flush=True)
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), false).unwrap();
    let task = hub::Task::new("s".into(), false);
    let outcome = run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::from_secs(5),
        false,
        false,
    )
    .await
    .unwrap();
    assert_eq!(outcome.status, status);
    assert_eq!(outcome.stop_reason.as_deref(), Some(expected_reason));
    if status == "failed" {
        let events = task.status("id", None).unwrap();
        let text: String = events["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|event| event["text"].as_str())
            .collect();
        assert!([NOTICE, THIRD_PARTY_NOTICE].contains(&text.trim()));
    }
    client.stop().await.unwrap();
    outcome
}

fn text(text: &str) -> Value {
    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})
}

#[tokio::test]
async fn split_quota_notice_fails_and_preserves_text() {
    check(
        vec![
            text("\n⚠ Individual quota reached. "),
            text(
                "Please upgrade your subscription to increase your limits. Resets in 70h23m28s.\n",
            ),
        ],
        "end_turn",
        "completed",
        "end_turn",
    )
    .await;
    check(
        vec![
            text("\n⚠ Third-party quota reached. Please switch to Gemini models or "),
            text("upgrade your subscription to increase your limits. Resets in 1h50m38s.\n"),
        ],
        "end_turn",
        "completed",
        "end_turn",
    )
    .await;
}

#[tokio::test]
async fn ordinary_output_and_nontext_are_not_quota() {
    for updates in [
        vec![text(&format!("The notice says: {NOTICE}"))],
        vec![text(&format!("The notice says: {THIRD_PARTY_NOTICE}"))],
        vec![text(&THIRD_PARTY_NOTICE.replace("1h50m38s", "1h50m"))],
        vec![text("Quota reached is an example.")],
        vec![text(&format!("{}{NOTICE}", " ".repeat(1025)))],
        vec![
            text(NOTICE),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"x","mimeType":"image/png"}}),
        ],
        vec![
            text(NOTICE),
            json!({"sessionUpdate":"tool_call","toolCallId":"c"}),
        ],
        vec![text(&NOTICE.replace("70h23m28s", "70h23m"))],
    ] {
        check(updates, "end_turn", "completed", "end_turn").await;
    }
    check(vec![text(NOTICE)], "cancelled", "cancelled", "cancelled").await;
    check(vec![text(NOTICE)], "max_tokens", "completed", "max_tokens").await;
}

#[tokio::test]
async fn cancellation_after_notice_remains_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("peer");
    std::fs::write(dir.path().join("notice"), NOTICE).unwrap();
    std::fs::write(&program, r##"#!/usr/bin/python3
import json, sys
prompt = json.loads(sys.stdin.readline())
with open('notice') as f: notice = f.read()
print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':notice}}}}), flush=True)
for line in sys.stdin:
    if json.loads(line).get('method') == 'session/cancel':
        print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':'cancelled'}}), flush=True)
        break
"##).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut client =
        acp::Client::start(&program, &std::fs::File::open(dir.path()).unwrap(), false).unwrap();
    let task = hub::Task::new("s".into(), false);
    let mut changes = task.changed.subscribe();
    let turn = run(
        &mut client,
        &task,
        "s",
        "hello",
        Duration::from_secs(5),
        false,
        false,
    );
    tokio::pin!(turn);
    tokio::select! {
        result = &mut turn => panic!("turn ended before cancellation: {:?}", result.err()),
        result = changes.changed() => result.unwrap(),
    }
    task.cancel();
    let outcome = tokio::time::timeout(crate::test_watchdog::TEST_WATCHDOG, turn)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(outcome.status, "cancelled");
    assert_eq!(outcome.stop_reason.as_deref(), Some("cancelled"));
}

#[test]
fn observed_quota_notices_parse_countdowns_and_windows() {
    use super::quota_candidate::{Window, parse};
    let first = parse("\n⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2h42m41s.\n").unwrap();
    assert_eq!(first.countdown, Duration::from_secs(9761));
    assert_eq!(first.window, None);
    assert!(!first.third_party);
    let second = parse("\n⚠ 5-hour third-party usage limit reached. Switch to Gemini models or wait for your limit to reset. Resets in 2h17m54s.\n").unwrap();
    assert_eq!(second.countdown, Duration::from_secs(8274));
    assert_eq!(second.window, Some(Window::FiveHour));
    assert!(second.third_party);
}

#[tokio::test]
async fn candidate_survives_tools_and_split_chunks_but_not_later_text() {
    let notice = "⚠ 5-hour third-party usage limit reached. Resets in 2h17m54s.\n";
    let outcome = check(
        vec![
            text(&format!("{}\nearlier\n", "é".repeat(35000))),
            json!({"sessionUpdate":"tool_call","toolCallId":"c"}),
            text("⚠ 5-hour third-party "),
            text("usage limit reached. Resets in 2h17m54s.\n"),
        ],
        "end_turn",
        "completed",
        "end_turn",
    )
    .await;
    let (candidate, _, _) = outcome.quota_candidate.unwrap();
    assert_eq!(candidate.countdown, Duration::from_secs(8274));
    for updates in [
        vec![text(notice), text("later\n")],
        vec![text(&format!("> {notice}"))],
        vec![text(&format!("{}{}", "x".repeat(1024), notice.trim_end()))],
    ] {
        let outcome = check(updates, "end_turn", "completed", "end_turn").await;
        assert!(outcome.quota_candidate.is_none());
    }
}

#[test]
fn countdown_accepts_ordered_units_and_rejects_malformed_values() {
    use super::quota_candidate::parse;
    for (countdown, seconds) in [("45m", 2700), ("1h5s", 3605)] {
        let input = format!("⚠ weekly quota exhausted. Resets in {countdown}\n");
        let candidate = parse(&input).unwrap();
        assert_eq!(candidate.countdown, Duration::from_secs(seconds));
        assert_eq!(
            candidate.window,
            Some(super::quota_candidate::Window::Weekly)
        );
    }
    for countdown in ["5m1h", "1hfive", "1.5h"] {
        assert!(parse(&format!("⚠ quota reached. Resets in {countdown}\n")).is_none());
    }
}

#[test]
fn tail_retains_a_complete_line_at_the_capacity_boundary() {
    let notice = "⚠ quota reached. Resets in 45m.";
    let line = format!("{notice}{}\n", " ".repeat(1024 - notice.len() - 1));
    let mut tail = super::quota_candidate::Tail::default();
    tail.push(&format!("earlier\n{line}"));
    assert_eq!(
        tail.candidate().unwrap().countdown,
        Duration::from_secs(2700)
    );
}

#[test]
fn notice_without_trailing_newline_is_complete() {
    let candidate = super::quota_candidate::parse("⚠ quota reached. Resets in 45m.").unwrap();
    assert_eq!(candidate.countdown, Duration::from_secs(2700));
}

#[test]
fn advice_does_not_change_quota_group_or_window() {
    let candidate = super::quota_candidate::parse("⚠ Individual quota reached. Try third-party models with a 5-hour or weekly limit. Resets in 45m.").unwrap();
    assert!(!candidate.third_party);
    assert_eq!(candidate.window, None);
}

#[test]
fn quota_notice_ignores_reached_before_quota() {
    let candidate = super::quota_candidate::parse(
        "⚠ You reached your cap. Individual quota exhausted. Resets in 45m.",
    )
    .unwrap();
    assert_eq!(candidate.countdown, std::time::Duration::from_secs(45 * 60));
}

#[test]
fn quota_notice_uses_only_the_sentence_containing_the_limit() {
    use super::quota_candidate::{Window, parse};
    let previous =
        parse("⚠ You reached your weekly cap. Individual quota exhausted. Resets in 45m.").unwrap();
    assert_eq!(previous.window, None);
    let current = parse("⚠ Weekly quota reached. Resets in 45m.").unwrap();
    assert_eq!(current.window, Some(Window::Weekly));
}
