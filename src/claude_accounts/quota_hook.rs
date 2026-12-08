use super::limits::{self, Limits};
use super::profile_state::{NEAR_LIMIT_PERCENT, STALE_SECONDS};
use super::roster::{self, Entry, Status};
use super::store;
use super::unix::registered;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Read;

const FIVE_HOUR: u64 = 18_000;
const SEVEN_DAY: u64 = 604_800;
const REPEAT_SECONDS: u64 = 1_200;
const REPEAT_RISE: u64 = 5;
const MAX_INPUT: u64 = 1_048_576;
const MAX_NOTICE: u64 = 64;
const NOTICES: &str = "quota-notices";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Usage {
    five_hour: Option<u64>,
    seven_day: Option<u64>,
}

impl Usage {
    fn of(limits: &Limits, now: u64) -> Self {
        let pick = |window: Option<&limits::Window>, length| {
            window.map(|window| roster::percent(window, limits.observed_at, length, now))
        };
        Self {
            five_hour: pick(limits.five_hour.as_ref(), FIVE_HOUR),
            seven_day: pick(limits.seven_day.as_ref(), SEVEN_DAY),
        }
    }

    fn fuller(self) -> Option<u64> {
        self.five_hour.max(self.seven_day)
    }

    fn summary(self) -> String {
        let cell = |value: Option<u64>| value.map_or_else(|| "-".to_owned(), |v| format!("{v}%"));
        format!("5H {}, 7D {}", cell(self.five_hour), cell(self.seven_day))
    }
}

fn warning(limits: &Limits, now: u64) -> Option<(String, u64)> {
    if now.saturating_sub(limits.observed_at) >= STALE_SECONDS {
        return None;
    }
    let usage = Usage::of(limits, now);
    let reasons: Vec<String> = [("5H", usage.five_hour), ("7D", usage.seven_day)]
        .into_iter()
        .filter_map(|(label, used)| {
            used.filter(|used| *used >= NEAR_LIMIT_PERCENT)
                .map(|used| format!("{label} {used}%"))
        })
        .collect();
    (!reasons.is_empty()).then(|| (reasons.join(", "), usage.fuller().unwrap_or(0)))
}

fn suggestion(
    entries: &[Entry],
    current: &str,
    usage: &BTreeMap<String, Limits>,
    now: u64,
) -> Option<(String, Usage)> {
    entries
        .iter()
        .filter(|entry| {
            entry.name != current
                && entry.same_as.is_none()
                && !roster::signed_out(entry)
                && !roster::same_account(entries, current, &entry.name)
        })
        .filter_map(|entry| {
            let limits = roster::usage(entries, entry, usage)?;
            (roster::status(Some(limits), now) == Status::Available).then_some(())?;
            let seen = Usage::of(limits, now);
            let fuller = seen.fuller().filter(|used| *used < NEAR_LIMIT_PERCENT)?;
            Some((fuller, seen.seven_day, entry.name.clone(), seen))
        })
        .min_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)))
        .map(|(_, _, name, seen)| (name, seen))
}

fn message(current: &str, reasons: &str, suggestion: Option<(String, Usage)>) -> String {
    let hint = match suggestion {
        Some((name, usage)) => format!(
            "Switch with: ! duolane accounts switch --here {name}   ({})",
            usage.summary()
        ),
        None => "No other profile with room was found; see ! duolane accounts list".to_owned(),
    };
    format!("Profile {current} is near its limit ({reasons}). {hint}")
}

fn due(previous: Option<&[u8]>, now: u64, peak: u64) -> bool {
    let Some((at, last)) = previous
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|text| text.trim().split_once(' '))
        .and_then(|(at, last)| Some((at.parse::<u64>().ok()?, last.parse::<u64>().ok()?)))
    else {
        return true;
    };
    now.saturating_sub(at) >= REPEAT_SECONDS || peak >= last.saturating_add(REPEAT_RISE)
}

fn output(event: Option<&str>, message: &str) -> Value {
    if event == Some("UserPromptSubmit") {
        json!({
            "systemMessage": message,
            "hookSpecificOutput": {
                "hookEventName": "UserPromptSubmit",
                "additionalContext": format!("Plan usage notice for the user: {message} Mention it in your reply."),
            },
        })
    } else {
        json!({ "systemMessage": message })
    }
}

fn event() -> Option<String> {
    let mut input = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT)
        .read_to_end(&mut input)
        .ok()?;
    let value: Value = serde_json::from_slice(&input).ok()?;
    value
        .get("hook_event_name")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn claim(current: &str, now: u64, peak: u64) -> Result<bool> {
    let Some(state) = store::checked_dir(&crate::paths::state_dir(), true)? else {
        return Ok(false);
    };
    let Some(dir) = store::checked_private_child(&state, NOTICES, true)? else {
        return Ok(false);
    };
    let _lock = store::lock(&dir, ".lock", true)?;
    let previous = store::private_read(&dir, current, MAX_NOTICE)?;
    if !due(previous.as_deref(), now, peak) {
        return Ok(false);
    }
    store::private_replace(&dir, current, format!("{now} {peak}\n").as_bytes())?;
    Ok(true)
}

fn notice() -> Result<Option<String>> {
    let Some(current) = crate::intercept::live_profile() else {
        return Ok(None);
    };
    let usage = limits::load();
    let now = limits::now();
    let Some((reasons, peak)) = usage.get(&current).and_then(|l| warning(l, now)) else {
        return Ok(None);
    };
    if !claim(&current, now, peak)? {
        return Ok(None);
    }
    let suggested = registered()
        .and_then(|profiles| roster::entries(&profiles))
        .ok()
        .and_then(|entries| suggestion(&entries, &current, &usage, now));
    Ok(Some(message(&current, &reasons, suggested)))
}

pub fn quota_hook() -> Result<()> {
    let event = event();
    if let Ok(Some(text)) = notice() {
        println!("{}", output(event.as_deref(), &text));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::limits::Window;
    use super::*;

    const NOW: u64 = 1_000_000;

    fn limits(five: f64, week: f64, observed_at: u64) -> Limits {
        Limits {
            five_hour: Some(Window {
                used: five,
                resets_at: Some(observed_at + 10_000),
            }),
            seven_day: Some(Window {
                used: week,
                resets_at: Some(observed_at + 500_000),
            }),
            observed_at,
        }
    }

    fn entry(name: &str, email: Option<&str>) -> Entry {
        let account = email.map(|email| {
            roster::parse(format!(r#"{{"loggedIn":true,"email":"{email}"}}"#).as_bytes()).unwrap()
        });
        Entry {
            name: name.to_owned(),
            account,
            same_as: None,
        }
    }

    #[test]
    fn warns_only_for_a_fresh_window_at_the_near_limit_mark() {
        assert_eq!(
            warning(&limits(0.91, 0.3, NOW), NOW),
            Some(("5H 91%".to_owned(), 91))
        );
        assert_eq!(
            warning(&limits(0.8, 0.95, NOW), NOW),
            Some(("5H 80%, 7D 95%".to_owned(), 95))
        );
        assert_eq!(warning(&limits(0.79, 0.5, NOW), NOW), None);
        assert_eq!(warning(&limits(0.95, 0.5, NOW - STALE_SECONDS), NOW), None);
    }

    #[test]
    fn suggests_the_emptiest_available_profile_on_another_account() {
        let mut entries = vec![
            entry("default", Some("me@example.com")),
            entry("twin", Some("me@example.com")),
            entry("full", Some("full@example.com")),
            entry("busy", Some("busy@example.com")),
            entry("roomy", Some("roomy@example.com")),
            entry("out", None),
        ];
        roster::mark_duplicates(&mut entries);
        entries[5].account = roster::parse(br#"{"loggedIn":false}"#);
        let usage = BTreeMap::from([
            ("default".to_owned(), limits(0.9, 0.2, NOW)),
            ("twin".to_owned(), limits(0.0, 0.0, NOW - 60)),
            ("full".to_owned(), limits(1.0, 0.1, NOW)),
            ("busy".to_owned(), limits(0.5, 0.85, NOW)),
            ("roomy".to_owned(), limits(0.1, 0.3, NOW)),
            ("out".to_owned(), limits(0.0, 0.0, NOW)),
        ]);
        let (name, seen) = suggestion(&entries, "default", &usage, NOW).unwrap();
        assert_eq!(name, "roomy");
        assert_eq!(seen.summary(), "5H 10%, 7D 30%");
        let crowded = BTreeMap::from([("roomy".to_owned(), limits(0.85, 0.3, NOW))]);
        assert_eq!(suggestion(&entries, "default", &crowded, NOW), None);
    }

    #[test]
    fn message_names_the_switch_command_or_the_list() {
        let usage = Usage {
            five_hour: Some(0),
            seven_day: None,
        };
        assert_eq!(
            message("work", "5H 91%", Some(("spare".to_owned(), usage))),
            "Profile work is near its limit (5H 91%). Switch with: ! duolane accounts switch --here spare   (5H 0%, 7D -)"
        );
        assert!(message("work", "7D 90%", None).ends_with("see ! duolane accounts list"));
    }

    #[test]
    fn repeats_after_twenty_minutes_or_a_five_point_rise() {
        assert!(due(None, NOW, 85));
        assert!(due(Some(b"garbage"), NOW, 85));
        let last = format!("{} 85\n", NOW - 60);
        assert!(!due(Some(last.as_bytes()), NOW, 89));
        assert!(due(Some(last.as_bytes()), NOW, 90));
        let old = format!("{} 85\n", NOW - REPEAT_SECONDS);
        assert!(due(Some(old.as_bytes()), NOW, 85));
    }

    #[test]
    fn prompt_hooks_also_add_context_for_the_model() {
        assert_eq!(
            output(Some("Stop"), "notice"),
            json!({ "systemMessage": "notice" })
        );
        let prompt = output(Some("UserPromptSubmit"), "notice");
        assert_eq!(prompt["systemMessage"], "notice");
        assert_eq!(
            prompt["hookSpecificOutput"]["hookEventName"],
            "UserPromptSubmit"
        );
        assert!(
            prompt["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap()
                .contains("notice")
        );
    }
}
