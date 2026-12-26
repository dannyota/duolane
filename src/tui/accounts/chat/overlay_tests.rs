use super::action_support::{Rig, popup};
use super::test_support::*;
use super::usage_mock::*;
use crate::codex_accounts::test_support::{chmod, jwt, login, private_file};
use crate::codex_accounts::view::State;
use crossterm::event::KeyCode;
use serde_json::json;

fn expect(actual: &[String], lines: &[&str]) {
    assert!(actual == lines, "{}", actual.len());
}

#[test]
fn chatgpt_confirmations_snapshot() {
    let mut rig = Rig::standard();
    rig.focus("backup");
    rig.press(KeyCode::Enter);
    expect(
        &rig.popup(80, "Use this ChatGPT account?"),
        &[
            "╭──────────────────────────────────────────────────────────╮",
            "│                 Use this ChatGPT account?                │",
            "│                          backup                          │",
            "│                      lab@example.com                     │",
            "│                5h 10% used · week 10% used               │",
            "│              Running requests finish on work             │",
            "│                   Enter use  Esc cancel                  │",
            "╰──────────────────────────────────────────────────────────╯",
        ],
    );
    rig.press(KeyCode::Esc);
    rig.key('a');
    rig.write("lab");
    expect(
        &rig.popup(80, "New ChatGPT account name"),
        &[
            "╭────────────────────────────╮",
            "│  New ChatGPT account name  │",
            "│           > lab_           │",
            "│                            │",
            "│   Enter next  Esc cancel   │",
            "╰────────────────────────────╯",
        ],
    );
    rig.press(KeyCode::Enter);
    expect(
        &rig.popup(80, "Add ChatGPT account and sign in?"),
        &[
            "╭──────────────────────────────────────────╮",
            "│     Add ChatGPT account and sign in?     │",
            "│                    lab                   │",
            "│ Opens the Codex sign-in in this terminal │",
            "│         Enter confirm  Esc cancel        │",
            "╰──────────────────────────────────────────╯",
        ],
    );
    rig.press(KeyCode::Esc);
    rig.focus("work");
    rig.key('l');
    expect(
        &rig.popup(80, "Sign in to ChatGPT again?"),
        &[
            "╭────────────────────────────────────────────────────────╮",
            "│                Sign in to ChatGPT again?               │",
            "│                          work                          │",
            "│                     ops@example.com                    │",
            "│ Signs this account out first, even if you cancel later │",
            "│     Codex requests fail until the sign-in finishes     │",
            "│                Enter confirm  Esc cancel               │",
            "╰────────────────────────────────────────────────────────╯",
        ],
    );
    rig.press(KeyCode::Esc);
    rig.key('d');
    expect(
        &rig.popup(80, "Sign out and delete this account?"),
        &[
            "╭───────────────────────────────────╮",
            "│ Sign out and delete this account? │",
            "│               work                │",
            "│          ops@example.com          │",
            "│      ~/.codex stays in place      │",
            "│  Codex requests then use default  │",
            "│     Enter confirm  Esc cancel     │",
            "╰───────────────────────────────────╯",
        ],
    );
    rig.press(KeyCode::Esc);

    std::fs::remove_file(rig.home_path("team").join(".duolane-ready")).unwrap();
    rig.poll();
    rig.focus("team");
    rig.key('l');
    expect(
        &rig.popup(80, "Sign in to ChatGPT account?"),
        &[
            "╭──────────────────────────────────────────╮",
            "│        Sign in to ChatGPT account?       │",
            "│                   team                   │",
            "│             dev@team.example             │",
            "│ Opens the Codex sign-in in this terminal │",
            "│         Enter confirm  Esc cancel        │",
            "╰──────────────────────────────────────────╯",
        ],
    );
    rig.press(KeyCode::Esc);

    rig.fixture.override_home(&login("over", None, None));
    rig.poll();
    rig.focus("work");
    let sentence = "CODEX_HOME is set, so duolane ignores the selected account";
    for (key, title, absent) in [
        ('l', "Sign in to ChatGPT again?", "Codex requests fail"),
        (
            'd',
            "Sign out and delete this account?",
            "Codex requests then",
        ),
    ] {
        rig.key(key);
        let shown = rig.popup(80, title);
        assert!(shown.iter().any(|line| line.contains(sentence)), "{key}");
        assert!(!shown.iter().any(|line| line.contains(absent)), "{key}");
        rig.press(KeyCode::Esc);
    }
}

fn dim(rig: &mut Rig, label: &str) -> bool {
    let buffer = rig.screen(120);
    let (x, y) = crate::tui::tests::placeholder_position(&buffer, label).unwrap();
    buffer[(x + 1, y)].fg == crate::tui::SEPARATOR
}

#[test]
fn chatgpt_refusal_texts() {
    let mut rig = Rig::standard();
    rig.mock.refuse("toy-backup");
    rig.mock.refuse("toy-default");
    later(&mut rig.app.accounts);
    quiet(&mut rig.app.accounts);
    let check = |rig: &mut Rig, name: &str, key: KeyCode, label: &str, text: &str| {
        rig.focus(name);
        rig.app.accounts.clear_chat_result();
        rig.press(key);
        assert!(!rig.open(), "{name} {label}");
        assert!(rig.message() == format!("! {text}"), "{name} {label}");
        assert!(dim(rig, label), "{name} {label}");
    };
    let (enter, l, d) = (KeyCode::Enter, KeyCode::Char('l'), KeyCode::Char('d'));
    let reject = |name: &str, fix: &str| format!("ChatGPT rejected the login of {name}; {fix}");
    let signed_out = |name: &str, fix: &str| format!("{name} is not signed in; {fix}");
    let (press_l, run) = ("press l on it", "run codex login");
    check(
        &mut rig,
        "backup",
        enter,
        "[Enter Use]",
        &reject("backup", press_l),
    );
    check(
        &mut rig,
        "default",
        enter,
        "[Enter Use]",
        &reject("default", run),
    );
    let belongs = "the default login belongs to Codex CLI; run codex login";
    check(&mut rig, "default", l, "[L Sign in]", belongs);
    let kept = "default (~/.codex) belongs to Codex CLI and cannot be removed";
    check(&mut rig, "default", d, "[D Remove]", kept);

    for name in ["backup", "team"] {
        rig.focus(name);
        assert!(!dim(&mut rig, "[L Sign in]") && !dim(&mut rig, "[D Remove]"));
    }
    assert!(!dim(&mut rig, "[Enter Use]"));
    rig.focus("work");
    rig.app.accounts.clear_chat_result();
    rig.press(enter);
    assert!(!rig.open() && rig.message().starts_with("work · ops@example.com"));
    assert!(dim(&mut rig, "[Enter Use]"));
    rig.key('s');
    assert!(!rig.open() && rig.message() == "! work is already selected");
    rig.focus("team");
    rig.key('s');
    let hint = "! Enter uses team from the next Codex request, open sessions too";
    assert!(!rig.open() && rig.message() == hint);
    rig.focus("backup");
    rig.key('s');
    assert!(rig.message() == format!("! {}", reject("backup", press_l)));

    rig.fixture
        .home("backup", &lapsed("acct-backup", "lab@example.com", false));
    std::fs::remove_file(rig.fixture.root.join("home/.codex/auth.json")).unwrap();
    std::fs::remove_file(rig.home_path("team").join(".duolane-ready")).unwrap();
    rig.poll();
    let lapsed_login = |name: &str, fix: &str| format!("{name} login expired; {fix}");
    let text = lapsed_login("backup", press_l);
    check(&mut rig, "backup", enter, "[Enter Use]", &text);
    check(
        &mut rig,
        "team",
        enter,
        "[Enter Use]",
        &signed_out("team", press_l),
    );
    check(
        &mut rig,
        "default",
        enter,
        "[Enter Use]",
        &signed_out("default", run),
    );
    chmod(&rig.home_path("backup").join("auth.json"), 0o644);
    rig.poll();
    chmod(&rig.home_path("team"), 0o755);
    rig.poll();
    let unknown = "team: home identity unknown; run duolane codex accounts list";
    check(&mut rig, "team", l, "[L Sign in]", unknown);
    check(&mut rig, "team", d, "[D Remove]", unknown);
    chmod(&rig.home_path("team"), 0o700);
    rig.poll();
    let label = State::Unsafe.label();
    let list = format!("backup: {label}; run duolane codex accounts list");
    check(&mut rig, "backup", enter, "[Enter Use]", &list);
    rig.key('l');
    rig.confirm();
    assert!(rig.handoff(true).is_some());

    rig.key('a');
    rig.write("team");
    rig.press(enter);
    assert!(
        rig.popup(80, "New ChatGPT account name")
            .iter()
            .any(|line| line.contains("team already exists; press l on it"))
    );
    rig.write("-2");
    rig.press(enter);
    rig.fixture
        .home("team-2", &login("team-2", Some("acct-new"), None));
    rig.confirm();
    assert!(rig.message() == "! team-2 already exists; nothing ran");

    let fixture = Fixture::new();
    fixture.standard();
    fixture.home("work", &lapsed("acct-work", "ops@example.com", false));
    let mut rig = Rig::new(fixture);
    let text = lapsed_login("work", press_l);
    check(&mut rig, "work", enter, "[Enter Use]", &text);
    rig.fixture
        .default(&lapsed("acct-default", "dev@example.com", false));
    rig.fixture.select("default");
    rig.poll();
    let text = lapsed_login("default", run);
    check(&mut rig, "default", enter, "[Enter Use]", &text);
    let mut rig = Rig::standard();
    rig.mock.refuse("toy-work");
    rig.mock.reject_refresh();
    later(&mut rig.app.accounts);
    quiet(&mut rig.app.accounts);
    let text = reject("work", press_l);
    check(&mut rig, "work", enter, "[Enter Use]", &text);

    for key in ['l', 'd'] {
        let mut rig = Rig::standard();
        rig.focus("backup");
        rig.key(key);
        std::fs::rename(rig.home_path("backup"), rig.fixture.root.join("gone")).unwrap();
        rig.confirm();
        assert!(rig.message() == "! backup is no longer registered; nothing ran");
        assert!(rig.handoff(true).is_none());
    }
    for key in ['a', 'l', 'd'] {
        let mut rig = Rig::standard();
        rig.focus("backup");
        rig.key(key);
        if key == 'a' {
            rig.write("new");
            rig.press(enter);
        }
        chmod(&rig.home_path(""), 0o755);
        rig.confirm();
        assert!(rig.message() == "! Could not read the accounts; nothing ran");
        assert!(rig.handoff(true).is_none());
    }
}

#[test]
fn message_line_follows_its_priority() {
    let mut rig = Rig::standard();
    let refusal = "! default (~/.codex) belongs to Codex CLI and cannot be removed";
    rig.focus("default");
    rig.key('d');
    assert!(rig.message() == refusal);
    rig.focus("backup");
    rig.press(KeyCode::Enter);
    rig.confirm();
    let success = "✓ Codex requests now use backup.";
    assert!(rig.message() == success);
    rig.key('%');
    assert!(rig.message() == success);

    let failure = "Codex account ghost is not signed in; run duolane codex accounts login ghost";
    rig.fixture.select("ghost");
    rig.poll();
    assert!(rig.message() == failure);
    rig.focus("default");
    rig.key('d');
    assert!(rig.message() == refusal);
    rig.key('r');
    assert!(rig.message() == failure);

    rig.fixture.select("work");
    rig.poll();
    rig.focus("backup");
    rig.press(KeyCode::Enter);
    rig.confirm();
    let warning = "backup · lab@example.com · ! unset CODEX_HOME and restart duolane serve";
    rig.fixture
        .override_home(&login("over", Some("acct-over"), None));
    rig.poll();
    assert!(rig.message() == success);
    rig.key('r');
    assert!(rig.message() == warning);

    let mut rig = Rig::standard();
    rig.focus("default");
    assert!(rig.message() == "default · dev@example.com · ★ suggested: most room");
}

#[test]
fn message_line_ends_with_the_next_step() {
    let mut rig = Rig::standard();
    rig.mock.refuse("toy-backup");
    later(&mut rig.app.accounts);
    quiet(&mut rig.app.accounts);
    let ends = |rig: &mut Rig, name: &str, step: &str| {
        rig.focus(name);
        assert!(rig.message().ends_with(&format!(" · {step}")), "{name}");
    };
    let again = "press l to sign in again";
    let terminal = "run codex login in a terminal";
    let select = "select it to refresh the login and see its limits";
    ends(&mut rig, "backup", again);
    ends(&mut rig, "team", select);
    rig.fixture
        .home("backup", &lapsed("acct-backup", "lab@example.com", false));
    std::fs::remove_file(rig.home_path("team").join(".duolane-ready")).unwrap();
    rig.fixture
        .default(&lapsed("acct-default", "dev@example.com", false));
    rig.fixture
        .home("work", &lapsed("acct-work", "ops@example.com", true));
    rig.poll();
    ends(&mut rig, "backup", again);
    ends(&mut rig, "team", "press l to sign in");
    ends(&mut rig, "default", terminal);
    rig.focus("work");
    assert!(!rig.message().contains(select));
    std::fs::remove_file(rig.fixture.root.join("home/.codex/auth.json")).unwrap();
    rig.poll();
    ends(&mut rig, "default", terminal);
}

#[test]
fn usage_footer_and_help_show_only_keys_of_the_focused_table() {
    let mut rig = Rig::standard();
    let footer = |rig: &mut Rig| line(&rig.screen(120), 43);
    let help = |rig: &mut Rig| {
        rig.key('?');
        let lines = rig.popup(120, "toggle help");
        rig.key('?');
        lines.join("\n")
    };
    let both = ["r          refresh", "a l d", "Enter      use"];
    let elsewhere = [
        "Detail drawer",
        "filter chip",
        "selected session",
        "switch pane",
        "open Usage",
    ];
    let claude = ["for the next launch", "previous profile", "a l d s"];
    let shown = help(&mut rig);
    assert!(footer(&mut rig).contains("Enter use") && footer(&mut rig).contains("n switch"));
    assert!(both.iter().chain(&claude).all(|text| shown.contains(text)));
    assert!(!elsewhere.iter().any(|text| shown.contains(text)));

    rig.focus("backup");
    let shown = help(&mut rig);
    assert!(footer(&mut rig).contains("Enter use") && footer(&mut rig).contains("n switch"));
    assert!(both.iter().all(|text| shown.contains(text)));
    assert!(
        !elsewhere
            .iter()
            .chain(&claude)
            .any(|text| shown.contains(text))
    );

    rig.app.usage_open = false;
    let shown = help(&mut rig);
    assert!(elsewhere.iter().all(|text| shown.contains(text)));
}

#[test]
fn account_poll_leaves_confirmation_and_name_entry_alone() {
    let mut rig = Rig::standard();
    rig.focus("backup");
    for (key, title) in [
        (KeyCode::Enter, "Use this ChatGPT account?"),
        (KeyCode::Char('l'), "Sign in to ChatGPT again?"),
        (KeyCode::Char('d'), "Sign out and delete this account?"),
    ] {
        rig.press(key);
        let shown = rig.popup(80, title);
        assert!(shown.len() > 4);
        rig.fixture.home(
            "backup",
            &login("other", Some("acct-other"), Some("other@example.com")),
        );
        rig.fixture.select("default");
        rig.poll();
        assert!(rig.popup(80, title) == shown);
        rig.press(KeyCode::Esc);
        rig.fixture.standard();
        rig.poll();
    }
    rig.key('a');
    rig.write("new");
    rig.fixture.select("default");
    rig.poll();
    let shown = rig.popup(80, "New ChatGPT account name");
    assert!(shown.iter().any(|line| line.contains("> new_")));
}

#[test]
fn reload_key_cancels_chatgpt_confirmation() {
    let mut rig = Rig::standard();
    for key in [KeyCode::Enter, KeyCode::Char('l'), KeyCode::Char('d')] {
        rig.fixture.select("work");
        rig.poll();
        rig.focus("backup");
        rig.press(key);
        assert!(rig.open());
        rig.fixture.select("default");
        rig.key('r');
        assert!(!rig.open(), "{key:?}");
        assert!(chat(&rig.screen(80))[0].contains("● Selected: default"));
        assert!(rig.handoff(true).is_none());
    }
}

#[test]
fn confirmation_keys_win_over_usage_keys() {
    let mut rig = Rig::standard();
    for (opener, title) in [
        (KeyCode::Enter, "Use this ChatGPT account?"),
        (KeyCode::Char('d'), "Sign out and delete this account?"),
    ] {
        rig.focus("backup");
        rig.press(opener);
        let shown = rig.popup(80, title);
        assert!(shown.len() > 4);
        for key in ['a', 'l', 'd', 's', 'u', 'f', 'j', 'k', '%'] {
            rig.key(key);
        }
        for key in [KeyCode::Up, KeyCode::Down, KeyCode::Tab] {
            rig.press(key);
        }
        assert!(rig.popup(80, title) == shown);
        rig.key('?');
        assert!(rig.app.show_help && rig.open());
        rig.press(KeyCode::Enter);
        assert!(rig.selected() == b"work\n" && rig.open());
        rig.press(KeyCode::Esc);
        rig.press(KeyCode::Esc);
        assert!(!rig.open() && rig.app.usage_open);
        assert!(rig.message() == "backup · lab@example.com");
    }
    rig.key('a');
    rig.write("qrn");
    assert!(rig.app.usage_open && rig.app.accounts.typing());
    rig.press(KeyCode::Backspace);
    let shown = rig.popup(80, "New ChatGPT account name");
    assert!(shown.iter().any(|line| line.contains("> qr_")));
    rig.press(KeyCode::Esc);
    assert!(!rig.open() && rig.app.usage_open);
}

#[test]
fn hostile_email_is_filtered_in_confirmation() {
    let fixture = Fixture::new();
    fixture.standard();
    let hostile = "a\u{1b}[31m\u{202e}b\r\n@x.example";
    fixture.home(
        "backup",
        &json!({"tokens": {
            "access_token": "toy-hostile",
            "account_id": "acct-backup",
            "id_token": jwt(&json!({"email": hostile})),
        }}),
    );
    private_file(
        &fixture.root.join("config/codex-accounts/.selected"),
        b"work\n",
    );
    let mut rig = Rig::new(fixture);
    rig.focus("backup");
    for (key, title) in [
        (KeyCode::Enter, "Use this ChatGPT account?"),
        (KeyCode::Char('l'), "Sign in to ChatGPT again?"),
        (KeyCode::Char('d'), "Sign out and delete this account?"),
    ] {
        rig.press(key);
        let buffer = rig.screen(80);
        let shown = popup(&buffer, title);
        assert!(shown.iter().any(|line| line.contains("b@x.example")));
        assert!(shown.iter().all(|line| {
            line.chars()
                .all(|c| !c.is_control() && !('\u{202a}'..='\u{202e}').contains(&c))
        }));
        rig.press(KeyCode::Esc);
    }
}

#[test]
fn the_switch_hint_keeps_its_advice_at_80_columns() {
    let fixture = Fixture::new();
    fixture.standard();
    let long = "a".repeat(32);
    for name in ["twelve-chars", &long] {
        fixture.home(name, &login(name, Some(name), None));
    }
    let mut rig = Rig::new(fixture);
    for (name, shown) in [
        ("twelve-chars", "twelve-chars".to_owned()),
        (&long, format!("{}…", "a".repeat(15))),
    ] {
        rig.app.accounts.focus_chat_row(name);
        rig.key('s');
        let pane = chat(&rig.screen(80));
        let line = pane[pane.len() - 2].trim_matches(['│', ' ']).to_owned();
        let hint = format!("! Enter uses {shown} from the next Codex request, open sessions too");
        assert!(line == hint, "{}", line.len());
    }
}
