use super::*;

fn unreadable(answer: fn(usize) -> ChatReply) -> (LiveUsage, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mut live = LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| unreachable!(),
    )
    .with_chat_reader(move |_, _| answer(count.fetch_add(1, Ordering::SeqCst) + 1));
    live.set_chat_targets(
        vec![ChatTarget {
            name: "work".into(),
            binding: binding("one"),
            credential: None,
            in_use: true,
            state: State::SignedIn,
        }],
        true,
    );
    (live, calls)
}

fn unread(_: usize) -> ChatReply {
    ChatReply {
        result: Err(LiveChatGptFailure::TimedOut.into()),
        login: None,
    }
}

fn another_login(_: usize) -> ChatReply {
    ChatReply {
        result: Err(LiveChatGptFailure::TimedOut.into()),
        login: Some(LoginRecord::new(None, Some(binding("two")), None)),
    }
}

#[test]
fn a_login_wait_holds_a_request_only_five_seconds_and_shows_why() {
    for (answer, reason) in [
        (
            unread as fn(usize) -> ChatReply,
            LiveChatGptFailure::TimedOut,
        ),
        (another_login, LiveChatGptFailure::LoginChanged),
    ] {
        let (mut live, calls) = unreadable(answer);
        live.open(&[], &Default::default(), SystemTime::now());
        settle(&mut live);
        let shown = |live: &LiveUsage| match live.chat_value(&binding("one"), SystemTime::now()) {
            Row::Failed(failure) => Some(failure),
            _ => None,
        };
        assert_eq!(shown(&live), Some(reason));
        assert!(matches!(
            live.chatgpt_fresh(Some(&tag()), SystemTime::now()),
            Row::Failed(_)
        ));

        live.ask_by_key();
        live.age_asks(PAST_JOIN);
        settle(&mut live);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        live.ask_by_key();
        for _ in 0..3 {
            settle(&mut live);
            live.age_asks(PAST_JOIN);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(shown(&live), Some(reason));
    }
}

#[test]
fn a_login_wait_still_holds_an_automatic_refresh_thirty_seconds() {
    let (mut live, calls) = unreadable(unread);
    live.open(&[], &Default::default(), SystemTime::now());
    settle(&mut live);
    live.age_asks(PAST_JOIN);
    live.refresh_as(Trigger::Auto, &[], &Default::default(), SystemTime::now());
    settle(&mut live);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    live.age_asks(COOLDOWN);
    settle(&mut live);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn a_request_past_the_two_call_limit_runs_when_a_slot_frees() {
    let calls = Arc::new(AtomicUsize::new(0));
    let open = Arc::new(AtomicBool::new(false));
    let (count, gate) = (calls.clone(), open.clone());
    let mut live = LiveUsage::new(
        |_, _| Err(LiveFailure::NotAvailable),
        |_, _, _| Err(LiveFailure::NotAvailable),
        |_| unreachable!(),
    )
    .with_chat_reader(move |_, cancel| {
        count.fetch_add(1, Ordering::SeqCst);
        while !gate.load(Ordering::SeqCst) && !*cancel.borrow() {
            std::thread::yield_now();
        }
        unread(0)
    });
    let row = |home: &str, in_use| ChatTarget {
        name: home.into(),
        binding: LoginBinding {
            account: Some(home.into()),
            email: Some("a@x.example".into()),
            ..Default::default()
        },
        credential: None,
        in_use,
        state: State::SignedIn,
    };
    live.set_chat_targets(vec![row("a", true), row("b", false), row("c", false)], true);
    open.store(true, Ordering::SeqCst);
    live.open(&[], &Default::default(), SystemTime::now());
    settle(&mut live);
    assert_eq!(calls.load(Ordering::SeqCst), 3);

    live.age_asks(PAST_JOIN);
    open.store(false, Ordering::SeqCst);
    live.ask_by_key();
    open.store(true, Ordering::SeqCst);
    settle(&mut live);
    assert_eq!(calls.load(Ordering::SeqCst), 6);
}

#[test]
fn a_request_for_a_blocked_profile_runs_once_when_it_is_free() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.live.set_blocked_profile(Some("one"));
    claude.ask(Trigger::User);
    claude.ask(Trigger::User);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 1);
    claude.live.set_blocked_profile(None);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "one"), Some(2));
}

#[test]
fn a_request_cut_off_by_an_account_action_runs_when_it_ends() {
    let mut claude = Claude::new(&["one"], None);
    claude.open.store(false, Ordering::SeqCst);
    claude.open();
    claude.wait_reads(1);
    claude.live.stop_profile("one");
    claude.live.set_blocked_profile(Some("one"));
    claude.open.store(true, Ordering::SeqCst);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 1);
    claude.live.set_blocked_profile(None);
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 2);
    assert_eq!(shown(&claude.live, "one"), Some(2));
}

#[test]
fn a_request_cut_off_by_a_handoff_runs_after_it() {
    let mut claude = Claude::new(&["one"], None);
    claude.open();
    settle(&mut claude.live);
    claude.live.age_asks(PAST_JOIN);
    claude.open.store(false, Ordering::SeqCst);
    claude.ask(Trigger::User);
    claude.wait_reads(2);
    claude.live.pause();
    claude.open.store(true, Ordering::SeqCst);
    claude
        .live
        .resume(None, &claude.names, &claude.identities, SystemTime::now());
    settle(&mut claude.live);
    assert_eq!(claude.reads(), 3);
    assert_eq!(shown(&claude.live, "one"), Some(3));

    let mut chat = Chat::new(false);
    chat.open();
    settle(&mut chat.live);
    chat.live.age_asks(PAST_JOIN);
    chat.open.store(false, Ordering::SeqCst);
    chat.ask(Trigger::User);
    chat.live.pause();
    chat.open.store(true, Ordering::SeqCst);
    chat.live
        .resume(None, &[], &Default::default(), SystemTime::now());
    settle(&mut chat.live);
    assert_eq!(chat.number(), Some(3));
}
