use super::action_support::Rig;
use super::switcher_support::*;
use super::test_support::Fixture;
use super::usage_mock::quiet;
use crossterm::event::KeyCode;

fn header(rig: &mut Rig, width: u16) -> String {
    let buffer = draw(rig, width, 30).0;
    super::test_support::line(&buffer, 0)
}

fn snapshot(width: u16, expected: &str) {
    let mut rig = on_overview();
    let shown = header(&mut rig, width);
    assert!(shown == expected, "{width}");
}

#[test]
fn header_chips_snapshot_120() {
    snapshot(
        120,
        " duolane   ● Claude default  ● ChatGPT work  week ███░░░  58%                         uptime 1h02m  sessions 8  active 7",
    );
}

#[test]
fn header_chips_snapshot_80() {
    snapshot(
        80,
        " duolane   ● Claude default  ● ChatGPT work  week ███░░░  58%       uptime 1h02m",
    );
}

#[test]
fn header_chips_snapshot_60() {
    snapshot(60, " duolane   ● Claude default  ● ChatGPT work  week 58%");
}

fn chatgpt_dot(rig: &mut Rig) -> Option<ratatui::style::Color> {
    let buffer = draw(rig, 120, 30).0;
    let (x, y) = crate::tui::tests::placeholder_position(&buffer, "● ChatGPT")?;
    Some(buffer[(x, y)].fg)
}

#[test]
fn chip_dot_is_red_for_a_red_status() {
    let near = Fixture::new();
    near.standard();
    let mut near = rig_with(near, |mock| mock.week("acct-work", 91.0));
    near.app.usage_open = false;
    assert!(chatgpt_dot(&mut near) == Some(crate::tui::YELLOW));
    let mut healthy = on_overview();
    healthy.fixture.select("backup");
    healthy.poll();
    quiet(&mut healthy.app.accounts);
    assert!(chatgpt_dot(&mut healthy) == Some(crate::tui::TEAL));
    healthy.fixture.select("Nobody!");
    healthy.poll();
    let shown = header(&mut healthy, 120);
    assert!(shown.contains("● ChatGPT not usable"), "{}", shown.len());
    assert!(chatgpt_dot(&mut healthy) == Some(crate::tui::RED));
    let setups: [fn(&super::usage_mock::Mock); 2] = [
        |mock| {
            mock.refuse("toy-work");
            mock.refuse("toy-renewed-*");
        },
        |mock| mock.week("acct-work", 100.0),
    ];
    for (case, setup) in setups.into_iter().enumerate() {
        let fixture = Fixture::new();
        fixture.standard();
        let mut broken = rig_with(fixture, setup);
        broken.app.usage_open = false;
        broken.poll();
        assert!(chatgpt_dot(&mut broken) == Some(crate::tui::RED), "{case}");
    }
}

#[test]
fn chip_click_opens_its_section() {
    let mut rig = on_overview();
    click(&mut rig, 120, "ChatGPT work");
    let now = focused(&mut rig);
    assert!(now == "ChatGPT: backup", "{}", now.len());
    rig.press(KeyCode::Esc);
    rig.app.usage_open = true;
    rig.focus("team");
    click(&mut rig, 120, "Claude default");
    let now = focused(&mut rig);
    assert!(now == "Claude: backup", "{}", now.len());
}

#[test]
fn a_claude_window_drops_the_chatgpt_window_and_then_its_chip() {
    let mut rig = on_overview();
    limit_claude(&mut rig);
    let claude = "● Claude default  5h 100%";
    for (case, (width, chips)) in [
        (62, format!("{claude}  ● ChatGPT work  week 58%")),
        (61, format!("{claude}  ● ChatGPT work")),
        (52, format!("{claude}  ● ChatGPT work")),
        (51, claude.to_owned()),
    ]
    .into_iter()
    .enumerate()
    {
        let shown = header(&mut rig, width);
        assert!(shown == format!(" duolane   {chips}"), "{case}");
    }
}
