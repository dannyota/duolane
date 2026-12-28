use super::*;
use std::sync::Mutex;

#[test]
fn older_signed_out_details_do_not_cancel_new_refresh() {
    let old_sequence = crate::tui::account_details::next_sequence();
    let now = SystemTime::now();
    let (send, receive) = std::sync::mpsc::channel();
    let receive = Arc::new(Mutex::new(receive));
    let result = value(now);
    let mut state = LiveUsage::new(
        move |_, _| {
            receive.lock().unwrap().recv().unwrap();
            Ok(account())
        },
        move |_, _, _| Ok(result.clone()),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let names = vec!["one".to_owned()];
    state.open(&names, &test_identities(&names), now);
    state.reconcile_account("one", None, old_sequence);
    send.send(()).unwrap();
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Fresh(..))
    });
    state.reconcile_account(
        "one",
        Some(&account()),
        crate::tui::account_details::next_sequence(),
    );
    assert!(matches!(state.fresh("one", now), Row::Fresh(..)));
}

#[test]
fn runner_directory_identity_must_match_queued_identity() {
    let now = SystemTime::now();
    let result = value(now);
    let mut state = LiveUsage::new_with_start(
        |_, _| Ok(account()),
        move |_, _, _, started, _, _| {
            started();
            Ok((result.clone(), Some("replacement".into())))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    let names = vec!["one".to_owned()];
    state.open(&names, &test_identities(&names), now);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Failed(..))
    });
}

#[test]
fn replacing_source_discards_shared_value() {
    use std::os::unix::fs::MetadataExt;
    let now = SystemTime::now();
    let result = value(now);
    let root = tempfile::tempdir().unwrap();
    let names = vec!["one".to_owned(), "two".to_owned()];
    for name in &names {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    let identities: BTreeMap<String, String> = names
        .iter()
        .map(|name| {
            (
                name.clone(),
                std::fs::metadata(root.path().join(name))
                    .unwrap()
                    .ino()
                    .to_string(),
            )
        })
        .collect();
    let path = root.path().to_owned();
    let mut state = LiveUsage::new_with_start(
        |_, _| Ok(account()),
        move |name, _, _, started, _, _| {
            started();
            let identity = std::fs::metadata(path.join(name))
                .unwrap()
                .ino()
                .to_string();
            Ok((result.clone(), Some(identity)))
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    state.open(&names, &identities, now);
    pump(&mut state, now, |s| {
        matches!(s.fresh("one", now), Row::Fresh(..))
            && matches!(s.fresh("two", now), Row::Fresh(..))
    });
    let source = state.attempts[0].source.clone();
    let other = names.iter().find(|name| **name != source).unwrap();
    std::fs::rename(root.path().join(&source), root.path().join("old")).unwrap();
    std::fs::create_dir(root.path().join(&source)).unwrap();
    let mut replaced = identities;
    replaced.insert(
        source.clone(),
        std::fs::metadata(root.path().join(&source))
            .unwrap()
            .ino()
            .to_string(),
    );
    state.set_identities(&replaced);
    assert!(matches!(state.fresh(other, now), Row::Unknown));
    state.attempts[0].at -= Duration::from_secs(30);
    state.refresh(&names, &replaced, now);
    pump(&mut state, now, |s| {
        matches!(s.fresh(other, now), Row::Fresh(..))
    });
}

#[test]
fn queued_refresh_survives_older_signed_out_details() {
    let now = SystemTime::now();
    let (started, started_rx) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let gate = Arc::new(Mutex::new(gate));
    let result = value(now);
    let mut state = LiveUsage::with_workers(
        move |name, _| {
            if name == "blocker" {
                started.send(()).unwrap();
                gate.lock().unwrap().recv().unwrap();
            }
            Ok(LiveAccount {
                email: name.into(),
                organization: "org".into(),
            })
        },
        move |_, _, _| Ok(result.clone()),
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
        1,
    );
    let names = vec!["blocker".to_owned(), "target".to_owned()];
    state.open(&names, &test_identities(&names), now);
    started_rx.recv().unwrap();
    let old = crate::tui::account_details::next_sequence();
    state.reconcile_account("target", None, old);
    release.send(()).unwrap();
    pump(&mut state, now, |s| {
        matches!(s.fresh("target", now), Row::Fresh(..))
    });
    state.reconcile_account("target", None, old);
    assert!(matches!(state.fresh("target", now), Row::Fresh(..)));
}

#[test]
fn independent_refresh_survives_replacing_old_shared_source() {
    use std::os::unix::fs::MetadataExt;
    let now = SystemTime::now();
    let root = tempfile::tempdir().unwrap();
    let names = vec!["one".to_owned(), "two".to_owned()];
    for name in &names {
        std::fs::create_dir(root.path().join(name)).unwrap();
    }
    let mut identities: BTreeMap<String, String> = names
        .iter()
        .map(|name| {
            (
                name.clone(),
                std::fs::metadata(root.path().join(name))
                    .unwrap()
                    .ino()
                    .to_string(),
            )
        })
        .collect();
    let reads = Arc::new(AtomicUsize::new(0));
    let calls = reads.clone();
    let release = Arc::new(AtomicBool::new(false));
    let gate = release.clone();
    let result = value(now);
    let mut state = LiveUsage::new(
        |_, _| Ok(account()),
        move |_, _, _| {
            if calls.fetch_add(1, Ordering::SeqCst) == 1 {
                while !gate.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
            }
            Ok(result.clone())
        },
        |_| Err(LiveChatGptFailure::NotConfigured.into()),
    );
    state.open(&names, &identities, now);
    pump(&mut state, now, |s| {
        names
            .iter()
            .all(|n| matches!(s.fresh(n, now), Row::Fresh(..)))
    });
    let source = state.attempts[0].source.clone();
    let other = names.iter().find(|name| **name != source).unwrap().clone();
    state.attempts[0].at -= Duration::from_secs(30);
    state.refresh(std::slice::from_ref(&other), &identities, now);
    pump(&mut state, now, |_| reads.load(Ordering::SeqCst) == 2);
    std::fs::rename(root.path().join(&source), root.path().join("old")).unwrap();
    std::fs::create_dir(root.path().join(&source)).unwrap();
    identities.insert(
        source.clone(),
        std::fs::metadata(root.path().join(&source))
            .unwrap()
            .ino()
            .to_string(),
    );
    state.set_identities(&identities);
    release.store(true, Ordering::SeqCst);
    pump(&mut state, now, |s| {
        matches!(s.fresh(&other, now), Row::Fresh(..))
    });
}
