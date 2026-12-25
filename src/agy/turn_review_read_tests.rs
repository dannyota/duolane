use super::*;
use std::{
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{OpenOptionsExt, PermissionsExt, symlink},
    },
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from_parts: Vec<_> = from.components().collect();
    let to_parts: Vec<_> = to.components().collect();
    let common = from_parts
        .iter()
        .zip(to_parts.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut rel = PathBuf::new();
    for _ in common..from_parts.len() {
        rel.push("..");
    }
    for part in &to_parts[common..] {
        rel.push(part);
    }
    rel
}

pub(super) fn link_worktree(common: &Path, name: &str, worktree: &Path, relative: bool) {
    let entry = common.join("worktrees").join(name);
    std::fs::create_dir_all(&entry).unwrap();
    std::fs::create_dir_all(worktree).unwrap();
    if relative {
        let rel_entry = relative_path(worktree, &entry);
        let rel_git = relative_path(&entry, &worktree.join(".git"));
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", rel_entry.display()),
        )
        .unwrap();
        std::fs::write(entry.join("commondir"), "../..\n").unwrap();
        std::fs::write(entry.join("gitdir"), format!("{}\n", rel_git.display())).unwrap();
    } else {
        std::fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", entry.display()),
        )
        .unwrap();
        std::fs::write(entry.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            entry.join("gitdir"),
            format!("{}\n", worktree.join(".git").display()),
        )
        .unwrap();
    }
}

pub(super) fn write_fake_script(dir: &Path, fixture: &Value) -> PathBuf {
    std::fs::write(
        dir.join("fixture.json"),
        serde_json::to_vec(fixture).unwrap(),
    )
    .unwrap();
    let program = dir.join("fake-agy");
    std::fs::write(
        &program,
        r##"#!/usr/bin/python3
import json, sys
with open('fixture.json') as f:
    fixture = json.load(f)
options = [{'kind':'allow_once','optionId':'yes'},{'kind':'reject_once','optionId':'no'}]
for turn in fixture['turns']:
    prompt = json.loads(sys.stdin.readline())
    answers = []
    for step in turn['steps']:
        if step['type'] == 'update':
            update = dict(step['payload'])
            update.setdefault('sessionUpdate', 'tool_call_update')
            print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':update}}), flush=True)
        elif step['type'] == 'permission':
            opts = step.get('options', options)
            print(json.dumps({'jsonrpc':'2.0','id':step['id'],'method':'session/request_permission','params':{'sessionId':'s','toolCall':step['call'],'options':opts}}), flush=True)
            while True:
                msg = json.loads(sys.stdin.readline())
                if msg.get('id') == step['id']:
                    outcome = msg['result']['outcome']
                    answers.append(outcome.get('optionId', outcome['outcome']))
                    break
        elif step['type'] == 'text':
            print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'s','update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':step['text']}}}}), flush=True)
    stop = turn.get('stopReason')
    if stop is None:
        stop = ','.join(answers) if answers else 'end_turn'
    print(json.dumps({'jsonrpc':'2.0','id':prompt['id'],'result':{'stopReason':stop}}), flush=True)
"##,
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    program
}

pub(super) fn read_call(id: &str, path: &Path) -> Value {
    let p = path.to_str().unwrap();
    json!({"toolCallId":id,"name":"read_file","kind":"read","rawInput":{"Path":p},"args":{"Path":p},"locations":[{"path":p}]})
}

pub(super) async fn run_fixture(
    workspace: &Path,
    fixture: Value,
    review: bool,
    review_turn: bool,
) -> (Outcome, Value) {
    let script_dir = tempfile::tempdir().unwrap();
    let program = write_fake_script(script_dir.path(), &fixture);
    let mut client = acp::Client::start(
        &program,
        &std::fs::File::open(script_dir.path()).unwrap(),
        review || review_turn,
    )
    .unwrap();
    let task = hub::Task::new_shared(
        "s".into(),
        false,
        Arc::new(Mutex::new(super::super::task::PermissionQueue::default())),
        workspace.to_path_buf(),
    );
    let outcome = tokio::time::timeout(
        crate::test_watchdog::TEST_WATCHDOG,
        run(
            &mut client,
            &task,
            "s",
            "review this",
            None::<Duration>,
            review,
            review_turn,
        ),
    )
    .await;
    if !matches!(&outcome, Ok(Ok(_))) {
        client.stop_immediately().await.unwrap();
    }
    let outcome = outcome.unwrap().unwrap();
    let status = task.status("id", None).unwrap();
    client.stop().await.unwrap();
    (outcome, status)
}

pub(super) fn permission_events(status: &Value) -> Vec<(String, String)> {
    status["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "permission_resolved")
        .map(|e| {
            (
                e["outcome"].as_str().unwrap().to_owned(),
                e["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[tokio::test]
async fn review_read_allows_sibling_worktrees_from_main_and_linked_and_relative() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let common = repo.join(".git");
    let wt_abs = base.join("wt-abs");
    let wt_rel = base.join("wt-rel");
    let wt_prefix_trap = base.join("wt-abs-2");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&wt_prefix_trap).unwrap();
    link_worktree(&common, "abs", &wt_abs, false);
    link_worktree(&common, "rel", &wt_rel, true);
    let main_file = repo.join("main.rs");
    let abs_file = wt_abs.join("a.rs");
    let rel_file = wt_rel.join("b.rs");
    let missing_file = wt_rel.join("missing.rs");
    let trap_file = wt_prefix_trap.join("c.rs");
    std::fs::write(&main_file, "main").unwrap();
    std::fs::write(&abs_file, "abs").unwrap();
    std::fs::write(&rel_file, "rel").unwrap();
    std::fs::write(&trap_file, "trap").unwrap();

    let (outcome, status) = run_fixture(
        &repo,
        json!({"turns":[{"stopReason":"end_turn","steps":[
            {"type":"update","payload":{"toolCallId":"c1","name":"read_file","rawInput":{"Path":abs_file.to_str().unwrap()}}},
            {"type":"permission","id":1,"call":{"toolCallId":"c1","kind":"read"}},
            {"type":"permission","id":2,"call":read_call("c2", &rel_file)}
        ]}]}),
        false,
        true,
    )
    .await;
    assert_eq!(outcome.status, "completed");
    assert_eq!(
        permission_events(&status),
        vec![
            ("allowed".into(), "review_read".into()),
            ("allowed".into(), "review_read".into()),
        ]
    );
    assert!(
        !status["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "review_continue")
    );

    let (outcome, status) = run_fixture(
        &wt_abs,
        json!({"turns":[{"steps":[
            {"type":"permission","id":1,"call":read_call("c1", &rel_file)},
            {"type":"permission","id":2,"call":read_call("c2", &main_file)},
            {"type":"permission","id":3,"call":read_call("c3", &trap_file)},
            {"type":"permission","id":4,"call":read_call("c4", &missing_file)}
        ]}]}),
        true,
        true,
    )
    .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("yes,no,no,no"));
    assert_eq!(
        permission_events(&status),
        vec![
            ("allowed".into(), "review_read".into()),
            ("rejected".into(), "review_turn".into()),
            ("rejected".into(), "review_turn".into()),
            ("rejected".into(), "review_turn".into()),
        ]
    );
}

#[tokio::test]
async fn review_read_rejects_kind_change_conflicts_evicted_and_oversized_calls() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    link_worktree(&repo.join(".git"), "wt", &wt, false);
    let ok_file = wt.join("ok.rs");
    let outside = base.join("outside.rs");
    std::fs::write(&ok_file, "ok").unwrap();
    std::fs::write(&outside, "outside").unwrap();
    let ok_s = ok_file.to_str().unwrap();
    let out_s = outside.to_str().unwrap();

    let mut steps = vec![
        json!({"type":"permission","id":1,"call":{"toolCallId":"k1","name":"read_file","kind":"edit","rawInput":{"Path":ok_s}}}),
        json!({"type":"update","payload":{"toolCallId":"k2","name":"read_file","kind":"edit","rawInput":{"Path":ok_s}}}),
        json!({"type":"permission","id":2,"call":{"toolCallId":"k2","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"update","payload":{"toolCallId":"k3","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"update","payload":{"toolCallId":"k3","kind":"execute"}}),
        json!({"type":"permission","id":3,"call":{"toolCallId":"k3","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"permission","id":4,"call":{"toolCallId":"r1","name":"read_file","kind":"read","rawInput":{"Path":out_s}}}),
        json!({"type":"permission","id":5,"call":{"toolCallId":"r1","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"permission","id":6,"call":{"toolCallId":"l1","name":"read_file","kind":"read","rawInput":{"Path":ok_s},"locations":[{"path":out_s}]}}),
        json!({"type":"permission","id":7,"call":{"toolCallId":"l1","name":"read_file","kind":"read","rawInput":{"Path":ok_s},"locations":[{"path":ok_s}]}}),
        json!({"type":"permission","id":8,"options":[],"call":{"toolCallId":"big-req","name":"read_file","kind":"read","rawInput":{"Path":ok_s},"extra":"x".repeat(65537)}}),
        json!({"type":"permission","id":9,"call":{"toolCallId":"big-req","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"update","payload":{"toolCallId":"big-upd","name":"read_file","kind":"read","rawInput":{"Path":ok_s},"extra":"x".repeat(65537)}}),
        json!({"type":"permission","id":10,"call":{"toolCallId":"big-upd","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"update","payload":{"toolCallId":"evicted","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"update","payload":{"toolCallId":"n1","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
        json!({"type":"permission","id":13,"call":{"toolCallId":"n1","name":"grep_search","kind":"read","rawInput":{"Path":ok_s}}}),
    ];
    for i in 0..32 {
        steps.push(json!({"type":"update","payload":{"toolCallId":format!("pad-{i}"),"name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}));
    }
    steps.push(
        json!({"type":"permission","id":11,"call":{"toolCallId":"evicted","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
    );
    steps.push(json!({"type":"permission","id":12,"call":read_call("fresh", &ok_file)}));

    let (outcome, status) =
        run_fixture(&repo, json!({"turns":[{"steps":steps}]}), false, true).await;
    assert_eq!(
        outcome.stop_reason.as_deref(),
        Some("no,no,no,no,no,no,no,cancelled,no,no,no,no,yes")
    );
    let events = permission_events(&status);
    assert_eq!(events.len(), 13);
    assert!(events[..12].iter().all(|(_, r)| r == "review_turn"));
    assert_eq!(events[12], ("allowed".into(), "review_read".into()));
}

#[tokio::test]
async fn review_read_rejects_bad_raw_paths_without_loading_roots_and_symlink_escape() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    link_worktree(&repo.join(".git"), "wt", &wt, false);
    let outside = base.join("secret.txt");
    std::fs::write(&outside, "secret").unwrap();
    let escape = wt.join("escape.txt");
    symlink(&outside, &escape).unwrap();

    let loads = Arc::new(AtomicUsize::new(0));
    let counter = loads.clone();
    let loader: review_roots::RootLoader = Arc::new(move |w| {
        counter.fetch_add(1, Ordering::AcqRel);
        review_roots::load_roots(w)
    });
    let (outcome, status) = review_roots::TEST_ROOT_LOADER
        .scope(
            loader,
            run_fixture(
                &repo,
                json!({"turns":[{"steps":[
                    {"type":"permission","id":1,"call":{"toolCallId":"u1","kind":"read","rawInput":{"url":"https://example.com/a"}}},
                    {"type":"permission","id":2,"call":{"toolCallId":"u2","kind":"read","rawInput":{"query":"find foo"}}},
                    {"type":"permission","id":3,"call":{"toolCallId":"u3","name":"read_file","kind":"read","rawInput":{"Path":format!("{}/../secret.txt", wt.display())}}},
                    {"type":"permission","id":4,"call":{"toolCallId":"u4","name":"read_file","kind":"read","rawInput":{"Path":format!("{}/./escape.txt", wt.display())}}},
                    {"type":"permission","id":5,"call":{"toolCallId":"u5","name":"read_file","kind":"read","rawInput":{"Path":format!("{}//escape.txt", wt.display())}}}
                ]}]}),
                false,
                true,
            ),
        )
        .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("no,no,no,no,no"));
    assert_eq!(loads.load(Ordering::Acquire), 0);
    assert!(
        permission_events(&status)
            .iter()
            .all(|(o, r)| o == "rejected" && r == "review_turn")
    );

    let (outcome, status) = run_fixture(
        &repo,
        json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("sym", &escape)}]}]}),
        false,
        true,
    )
    .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("no"));
    assert_eq!(
        permission_events(&status),
        vec![("rejected".into(), "review_turn".into())]
    );
}

#[tokio::test]
async fn review_read_rejects_invalid_worktree_structures_and_home_root() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let home = std::fs::canonicalize(std::env::var_os("HOME").unwrap()).unwrap();
    let repo = base.join("repo");
    let common = repo.join(".git");
    let sub = repo.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let wt = base.join("wt");
    let removed_wt = base.join("removed-wt");
    link_worktree(&common, "wt", &wt, false);
    link_worktree(&common, "removed", &removed_wt, false);
    std::fs::remove_dir_all(&removed_wt).unwrap();
    let wt_file = wt.join("a.rs");
    std::fs::write(&wt_file, "ok").unwrap();

    let other_repo = base.join("other-repo");
    let other_wt = base.join("other-wt");
    link_worktree(&other_repo.join(".git"), "other", &other_wt, false);
    let other_file = other_wt.join("foreign.rs");
    std::fs::write(&other_file, "x").unwrap();
    let foreign_entry = common.join("worktrees").join("foreign");
    std::fs::create_dir_all(&foreign_entry).unwrap();
    std::fs::write(foreign_entry.join("commondir"), "../..\n").unwrap();
    std::fs::write(
        foreign_entry.join("gitdir"),
        format!("{}\n", other_wt.join(".git").display()),
    )
    .unwrap();

    let big_link_wt = base.join("big-link-wt");
    let big_link_entry = common.join("worktrees").join("big-link");
    std::fs::create_dir_all(&big_link_wt).unwrap();
    std::fs::create_dir_all(&big_link_entry).unwrap();
    let big_link_file = big_link_wt.join("big.rs");
    std::fs::write(&big_link_file, "x").unwrap();
    std::fs::write(
        big_link_entry.join("commondir"),
        format!("{}../..\n", "./".repeat(2048)),
    )
    .unwrap();
    std::fs::write(
        big_link_entry.join("gitdir"),
        format!("{}\n", big_link_wt.join(".git").display()),
    )
    .unwrap();
    std::fs::write(
        big_link_wt.join(".git"),
        format!("gitdir: {}\n", big_link_entry.display()),
    )
    .unwrap();

    let (outcome, _) = run_fixture(
        &repo,
        json!({"turns":[{"steps":[
            {"type":"permission","id":1,"call":read_call("c1", &removed_wt.join("x.rs"))},
            {"type":"permission","id":2,"call":read_call("c2", &other_file)},
            {"type":"permission","id":3,"call":read_call("c3", &big_link_file)},
            {"type":"permission","id":4,"call":read_call("c4", &wt_file)}
        ]}]}),
        false,
        true,
    )
    .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("no,no,no,yes"));

    let nogit = base.join("nogit");
    std::fs::create_dir_all(&nogit).unwrap();
    let own_file = nogit.join("own.rs");
    std::fs::write(&own_file, "x").unwrap();
    let (outcome, _) = run_fixture(
        &nogit,
        json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("c", &own_file)}]}]}),
        false,
        true,
    )
    .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("yes"));

    for workspace in [&sub, &nogit] {
        let (outcome, _) = run_fixture(
            workspace,
            json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("c", &wt_file)}]}]}),
            false,
            true,
        )
        .await;
        assert_eq!(outcome.stop_reason.as_deref(), Some("no"));
    }

    let sym_repo = base.join("sym-repo");
    let sym_c = sym_repo.join(".git");
    let real_wt_dir = base.join("real-wt-dir");
    let real_entry = real_wt_dir.join("wt");
    let sym_wt = base.join("sym-wt");
    std::fs::create_dir_all(&sym_c).unwrap();
    std::fs::create_dir_all(&real_entry).unwrap();
    std::fs::create_dir_all(&sym_wt).unwrap();
    let sym_file = sym_wt.join("f.rs");
    std::fs::write(&sym_file, "x").unwrap();
    std::fs::write(
        real_entry.join("commondir"),
        format!("{}\n", sym_c.display()),
    )
    .unwrap();
    std::fs::write(
        real_entry.join("gitdir"),
        format!("{}\n", sym_wt.join(".git").display()),
    )
    .unwrap();
    std::fs::write(
        sym_wt.join(".git"),
        format!("gitdir: {}\n", real_entry.display()),
    )
    .unwrap();
    symlink(&real_wt_dir, sym_c.join("worktrees")).unwrap();
    let (outcome, _) = run_fixture(
        &sym_repo,
        json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("c", &sym_file)}]}]}),
        false,
        true,
    )
    .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("no"));

    let home_repo = base.join("home-repo");
    link_worktree(&home_repo.join(".git"), "home-entry", &home, false);
    let home_file = home.join("probe.txt");
    std::fs::write(&home_file, "x").unwrap();
    let (outcome, _) = run_fixture(
        &home_repo,
        json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("c", &home_file)}]}]}),
        false,
        true,
    )
    .await;
    let _ = std::fs::remove_file(&home_file);
    let _ = std::fs::remove_file(home.join(".git"));
    assert_eq!(outcome.stop_reason.as_deref(), Some("no"));

    let big_repo = base.join("big-repo");
    let big_common = big_repo.join(".git");
    let big_wt = base.join("big-wt");
    link_worktree(&big_common, "wt-0", &big_wt, false);
    let big_file = big_wt.join("f.rs");
    std::fs::write(&big_file, "x").unwrap();
    for i in 1..65 {
        std::fs::create_dir_all(big_common.join("worktrees").join(format!("e-{i}"))).unwrap();
    }
    let (outcome, _) = run_fixture(
        &big_repo,
        json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("c", &big_file)}]}]}),
        false,
        true,
    )
    .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("no"));

    let fifo_repo = base.join("fifo-repo");
    let fifo_wt = base.join("fifo-wt");
    let fifo_entry = fifo_repo.join(".git").join("worktrees").join("f");
    std::fs::create_dir_all(&fifo_entry).unwrap();
    std::fs::create_dir_all(&fifo_wt).unwrap();
    let fifo_file = fifo_wt.join("f.rs");
    std::fs::write(&fifo_file, "x").unwrap();
    std::fs::write(fifo_entry.join("commondir"), "../..\n").unwrap();
    std::fs::write(
        fifo_entry.join("gitdir"),
        format!("{}\n", fifo_wt.join(".git").display()),
    )
    .unwrap();
    let fifo_path = fifo_wt.join(".git");
    let fifo_c = std::ffi::CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
    let mut writer = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&fifo_path)
        .unwrap();
    writer
        .write_all(format!("gitdir: {}\n", fifo_entry.display()).as_bytes())
        .unwrap();
    let (outcome, _) = run_fixture(
        &fifo_repo,
        json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("c", &fifo_file)}]}]}),
        false,
        true,
    )
    .await;
    drop(writer);
    assert_eq!(outcome.stop_reason.as_deref(), Some("no"));
}

#[tokio::test]
async fn review_prompts_and_non_review_turn_stay_accurate() {
    let notice = "This is a read-only review turn. Call only the native read_file tool, in the workspace and in verified linked worktrees. Use resolved absolute paths with no symbolic link components. Directory reads fail. Do not run commands, search the workspace or the web, edit files, ask questions, or use subagents, workflows, tasks, timers, or MCP tools: any other tool call is denied or ends the review without a result. Base your answer on the files you can read.";
    assert_eq!(review_prompt("brief"), format!("{notice}\n\nbrief"));
    assert_eq!(
        review_continue(),
        format!("The review policy rejected the previous request. {notice}")
    );

    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    let wt = base.join("wt");
    link_worktree(&repo.join(".git"), "wt", &wt, false);
    let ok_file = wt.join("ok.rs");
    std::fs::write(&ok_file, "ok").unwrap();

    for (review, expected_outcome, expected_reason) in [
        (true, "rejected", "review_unavailable"),
        (false, "allowed", "automatic"),
    ] {
        let (_, status) = run_fixture(
            &repo,
            json!({"turns":[{"steps":[{"type":"permission","id":1,"call":read_call("c1", &ok_file)}]}]}),
            review,
            false,
        )
        .await;
        assert_eq!(
            permission_events(&status),
            vec![(expected_outcome.into(), expected_reason.into())]
        );
    }
}

#[tokio::test]
async fn review_continue_keeps_tool_cache_state_and_allows_fresh_reads_after_32_calls() {
    let temp = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(temp.path()).unwrap();
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let ok_file = repo.join("ok.rs");
    let outside = base.join("outside.rs");
    std::fs::write(&ok_file, "ok").unwrap();
    std::fs::write(&outside, "outside").unwrap();
    let ok_s = ok_file.to_str().unwrap();
    let out_s = outside.to_str().unwrap();

    let mut turn1 = vec![
        json!({"type":"update","payload":{"toolCallId":"evicted","name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}),
    ];
    for i in 0..32 {
        turn1.push(json!({"type":"update","payload":{"toolCallId":format!("pad-{i}"),"name":"read_file","kind":"read","rawInput":{"Path":ok_s}}}));
    }
    turn1.push(json!({"type":"permission","id":1,"call":{"toolCallId":"rej","name":"read_file","kind":"read","rawInput":{"Path":out_s}}}));
    turn1.push(json!({"type":"permission","id":2,"call":{"toolCallId":"bypass","name":"read_file","kind":"read","rawInput":{"Path":ok_s,"BypassSandbox":true}}}));

    let turn2 = vec![
        json!({"type":"permission","id":3,"call":read_call("rej", &ok_file)}),
        json!({"type":"permission","id":4,"call":read_call("evicted", &ok_file)}),
        json!({"type":"permission","id":5,"call":read_call("bypass", &ok_file)}),
        json!({"type":"permission","id":6,"call":read_call("fresh", &ok_file)}),
        json!({"type":"text","text":"done"}),
    ];

    let (outcome, status) = run_fixture(
        &repo,
        json!({"turns":[{"stopReason":"end_turn","steps":turn1},{"steps":turn2}]}),
        false,
        true,
    )
    .await;
    assert_eq!(outcome.stop_reason.as_deref(), Some("no,no,no,yes"));
    assert_eq!(
        status["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "review_continue")
            .count(),
        1
    );
    assert_eq!(
        permission_events(&status),
        vec![
            ("rejected".into(), "review_turn".into()),
            ("rejected".into(), "review_turn".into()),
            ("rejected".into(), "review_turn".into()),
            ("rejected".into(), "review_turn".into()),
            ("rejected".into(), "review_turn".into()),
            ("allowed".into(), "review_read".into()),
        ]
    );
}
