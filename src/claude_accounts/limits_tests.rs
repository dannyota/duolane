use super::*;

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        headers.append(
            http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            value.parse().unwrap(),
        );
    }
    headers
}

fn names(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn claude_limits_read_unified_headers_and_reject_hostile_values() {
    let mut observed = BTreeMap::new();
    let mut saved = BTreeMap::new();
    let good = headers(&[
        ("anthropic-ratelimit-unified-5h-utilization", "0.42"),
        ("anthropic-ratelimit-unified-5h-reset", "1790000000"),
        ("anthropic-ratelimit-unified-7d-utilization", "0.07"),
    ]);
    assert!(observe(
        &mut observed,
        &mut saved,
        Some("backup"),
        &good,
        100
    ));
    assert!(!observe(
        &mut observed,
        &mut saved,
        Some("backup"),
        &good,
        110
    ));
    assert!(observe(
        &mut observed,
        &mut saved,
        Some("backup"),
        &good,
        100 + REFRESH_SECONDS
    ));
    let same_second = headers(&[("anthropic-ratelimit-unified-5h-utilization", "0.8")]);
    assert!(observe(
        &mut observed,
        &mut saved,
        Some("backup"),
        &same_second,
        100 + REFRESH_SECONDS
    ));
    assert_eq!(observed["backup"].five_hour.unwrap().used, 0.8);
    assert_eq!(observed["backup"].seven_day, None);
    assert!(observe(
        &mut observed,
        &mut saved,
        Some("backup"),
        &good,
        100 + REFRESH_SECONDS
    ));
    let backup = observed["backup"];
    assert_eq!(
        backup.five_hour,
        Some(Window {
            used: 0.42,
            resets_at: Some(1_790_000_000)
        })
    );
    assert_eq!(backup.seven_day.unwrap().resets_at, None);
    let partial = headers(&[("anthropic-ratelimit-unified-7d-utilization", "0.5")]);
    assert!(observe(&mut observed, &mut saved, None, &partial, 200));
    assert_eq!(observed["default"].five_hour, None);
    assert!(observe(&mut observed, &mut saved, None, &same_second, 201));
    assert!(observe(&mut observed, &mut saved, None, &partial, 202));
    assert_eq!(observed["default"].five_hour, None);
    assert!(observe(
        &mut observed,
        &mut saved,
        Some("backup"),
        &partial,
        300
    ));
    assert_eq!(observed["backup"].five_hour, backup.five_hour);
    assert_eq!(observed["backup"].seven_day.unwrap().used, 0.5);
    for hostile in [
        headers(&[("anthropic-ratelimit-unified-5h-utilization", "NaN")]),
        headers(&[("anthropic-ratelimit-unified-5h-utilization", "-1")]),
        headers(&[("anthropic-ratelimit-unified-5h-utilization", "1e9")]),
        headers(&[
            ("anthropic-ratelimit-unified-5h-utilization", "0.1"),
            ("anthropic-ratelimit-unified-5h-utilization", "0.9"),
        ]),
        headers(&[("anthropic-ratelimit-unified-status", "allowed")]),
    ] {
        assert!(!observe(
            &mut observed,
            &mut saved,
            Some("other"),
            &hostile,
            400
        ));
    }
    assert!(!observe(
        &mut observed,
        &mut saved,
        Some("Bad/../name"),
        &good,
        400
    ));
    assert_eq!(observed.len(), 2);
}

#[test]
fn claude_limits_keep_newest_bounded_valid_entries() {
    let entry = |at| Limits {
        five_hour: Some(Window {
            used: 0.5,
            resets_at: None,
        }),
        seven_day: None,
        observed_at: at,
    };
    let mut profiles = BTreeMap::from([("kept".to_string(), entry(1_000_000))]);
    let incoming = (0..MAX_PROFILES as u64 + 5)
        .map(|index| (format!("p{index}"), entry(index)))
        .chain([
            ("kept".to_string(), entry(5)),
            ("Bad!".to_string(), entry(9)),
        ])
        .collect();
    merge(&mut profiles, incoming);
    assert_eq!(profiles.len(), MAX_PROFILES);
    assert_eq!(profiles["kept"].observed_at, 1_000_000);
    assert!(!profiles.contains_key("p0") && !profiles.contains_key("Bad!"));
    let mut replacement = entry(1_000_000);
    replacement.five_hour.as_mut().unwrap().used = 0.8;
    merge(
        &mut profiles,
        BTreeMap::from([("kept".to_string(), replacement)]),
    );
    assert_eq!(profiles["kept"], replacement);
    let stored = serde_json::to_vec(&DocumentWrite {
        profiles: &profiles,
        used: &BTreeMap::new(),
        signed_in: &BTreeMap::new(),
    })
    .unwrap();
    assert_eq!(decode(&stored).len(), MAX_PROFILES);
    assert!(
        decode(br#"{"profiles":{"x":{"five_hour":{"used":1e300},"observed_at":1}}}"#).is_empty()
    );
    assert!(decode(b"not json").is_empty());
}

#[test]
fn two_xx_without_limit_headers_records_use_only_and_non_2xx_sets_nothing() {
    let mut state = State::default();
    let with_limits = headers(&[("anthropic-ratelimit-unified-5h-utilization", "0.25")]);
    let empty = HeaderMap::new();
    assert!(state.observe_response(Some("backup"), http::StatusCode::OK, &with_limits, 100));
    let before = state.profiles["backup"];

    assert!(state.observe_response(
        Some("backup"),
        http::StatusCode::OK,
        &empty,
        100 + REFRESH_SECONDS
    ));
    assert_eq!(state.profiles["backup"], before);
    assert_eq!(state.used["backup"].at, 100 + REFRESH_SECONDS);

    assert!(state.observe_response(Some("team"), http::StatusCode::CREATED, &empty, 200));
    assert!(!state.profiles.contains_key("team"));
    assert_eq!(state.used["team"].at, 200);

    for bad in [
        http::StatusCode::BAD_REQUEST,
        http::StatusCode::TOO_MANY_REQUESTS,
        http::StatusCode::INTERNAL_SERVER_ERROR,
    ] {
        assert!(!state.observe_response(Some("other"), bad, &empty, 300));
    }
    assert!(!state.used.contains_key("other"));
    assert!(!state.profiles.contains_key("other"));
}

#[test]
fn use_time_save_rule_skips_same_newest_within_60s_and_saves_on_change_or_advance() {
    let mut state = State::default();
    let empty = HeaderMap::new();
    assert!(state.observe_response(Some("alpha"), http::StatusCode::OK, &empty, 1_000));
    assert!(!state.observe_response(Some("alpha"), http::StatusCode::OK, &empty, 1_059));
    assert_eq!(state.used["alpha"].at, 1_059);
    assert!(state.observe_response(Some("alpha"), http::StatusCode::OK, &empty, 1_060));
    assert!(!state.observe_response(Some("alpha"), http::StatusCode::OK, &empty, 1_061));
    assert!(state.observe_response(Some("beta"), http::StatusCode::OK, &empty, 1_061));
    assert!(!state.observe_response(Some("beta"), http::StatusCode::OK, &empty, 1_062));
}

#[test]
fn use_time_read_enforces_profile_cap_valid_name_and_not_after_now() {
    let now = 10_000;
    let mut map = serde_json::Map::new();
    for index in 0..=MAX_PROFILES as u64 {
        map.insert(format!("p{index}"), serde_json::json!(100 + index));
    }
    map.insert("Bad/../name".into(), serde_json::json!(now));
    map.insert("future".into(), serde_json::json!(now + 1));
    let bytes = serde_json::to_vec(&serde_json::json!({ "used": map })).unwrap();

    let (_, used) = decode_document(&bytes, now);
    assert_eq!(used.len(), MAX_PROFILES);
    assert!(!used.contains_key("p0"));
    assert!(!used.contains_key("Bad/../name"));
    assert!(!used.contains_key("future"));
    assert_eq!(used.get("p64"), Some(&(100 + MAX_PROFILES as u64)));
}

#[test]
fn use_time_ties_prefer_later_in_memory_and_roster_order_from_file() {
    let mut in_memory = State::default();
    let empty = HeaderMap::new();
    in_memory.observe_response(Some("alpha"), http::StatusCode::OK, &empty, 500);
    in_memory.observe_response(Some("beta"), http::StatusCode::OK, &empty, 500);
    assert_eq!(
        select_profile(
            &names(&["default", "alpha", "beta"]),
            Some("default"),
            &in_memory.used
        )
        .as_deref(),
        Some("beta")
    );
    in_memory.observe_response(Some("alpha"), http::StatusCode::OK, &empty, 500);
    assert_eq!(
        select_profile(
            &names(&["default", "alpha", "beta"]),
            Some("default"),
            &in_memory.used
        )
        .as_deref(),
        Some("alpha")
    );

    let mut from_file = State::default();
    let bytes = br#"{"used":{"alpha":500,"beta":500}}"#;
    from_file.load_used_from_bytes(bytes, 500);
    assert_eq!(
        select_profile(
            &names(&["default", "alpha", "beta"]),
            Some("default"),
            &from_file.used
        )
        .as_deref(),
        Some("alpha")
    );
    assert_eq!(
        select_profile(
            &names(&["default", "beta", "alpha"]),
            Some("default"),
            &from_file.used
        )
        .as_deref(),
        Some("beta")
    );

    from_file.observe_response(Some("beta"), http::StatusCode::OK, &empty, 500);
    assert_eq!(
        select_profile(
            &names(&["default", "alpha", "beta"]),
            Some("default"),
            &from_file.used
        )
        .as_deref(),
        Some("beta")
    );
}

#[test]
fn selection_falls_back_to_saved_profile_and_to_none_without_roster() {
    let empty = BTreeMap::new();
    assert_eq!(
        select_profile(&names(&["default", "work"]), Some("work"), &empty).as_deref(),
        Some("work")
    );
    assert_eq!(
        select_profile(&names(&["default", "work"]), None, &empty),
        None
    );
    let used_default = BTreeMap::from([("default".into(), UseStamp { at: 100, seq: 1 })]);
    assert_eq!(
        select_profile(&[], None, &used_default).as_deref(),
        Some("default")
    );
    assert_eq!(
        select_profile(&[], Some("default"), &empty).as_deref(),
        Some("default")
    );
    let tied_file = BTreeMap::from([
        ("default".into(), UseStamp { at: 100, seq: 0 }),
        ("work".into(), UseStamp { at: 100, seq: 0 }),
    ]);
    assert_eq!(
        select_profile(&names(&["work"]), None, &tied_file).as_deref(),
        Some("default")
    );
    assert_eq!(select_profile(&[], None, &empty), None);
    let unknown_only = BTreeMap::from([("removed".into(), UseStamp { at: 999, seq: 1 })]);
    assert_eq!(select_profile(&[], Some("work"), &unknown_only), None);
    assert_eq!(
        select_profile(&names(&["default", "work"]), Some("work"), &unknown_only).as_deref(),
        Some("work")
    );
}

#[cfg(unix)]
#[test]
fn legacy_and_current_claude_usage_files_remain_compatible() {
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    #[derive(Deserialize)]
    struct LegacyDocument {
        #[serde(default)]
        profiles: BTreeMap<String, Limits>,
    }

    let dir = TempDir::new().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let file = dir.path().join(FILE);
    let legacy_json = br#"{"profiles":{"backup":{"five_hour":{"used":0.4},"observed_at":120}}}"#;
    std::fs::write(&file, legacy_json).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();

    let loaded_profiles = load_from_disk(dir.path());
    assert_eq!(loaded_profiles["backup"].five_hour.unwrap().used, 0.4);
    assert!(read_used_from(dir.path(), 500).is_empty());

    let new_used = BTreeMap::from([("team".into(), 450u64)]);
    persist_in(dir.path(), BTreeMap::new(), new_used, 500).unwrap();

    let raw = std::fs::read(&file).unwrap();
    let legacy: LegacyDocument = serde_json::from_slice(&raw).unwrap();
    assert_eq!(legacy.profiles["backup"].five_hour.unwrap().used, 0.4);
    assert_eq!(load_from_disk(dir.path()), loaded_profiles);
    assert_eq!(read_used_from(dir.path(), 500).get("team"), Some(&450));
}

#[cfg(unix)]
#[test]
fn a_sign_in_hides_older_readings_also_from_a_proxy_that_still_holds_them() {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().canonicalize().unwrap().join("state");
    let reading = |observed_at| {
        BTreeMap::from([(
            "work".to_owned(),
            Limits {
                five_hour: Some(Window {
                    used: 0.5,
                    resets_at: None,
                }),
                seven_day: None,
                observed_at,
            },
        )])
    };
    let now = now();
    persist_in(&state, reading(now - 100), BTreeMap::new(), now).unwrap();
    write_in(
        &state,
        BTreeMap::new(),
        &BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::from([("work".to_owned(), now - 50)]),
        now,
    )
    .unwrap();
    assert!(load_from_disk(&state).is_empty());

    persist_in(&state, reading(now - 100), BTreeMap::new(), now).unwrap();
    assert!(load_from_disk(&state).is_empty());
    assert_eq!(read_signed_in(&state, now).get("work"), Some(&(now - 50)));

    persist_in(&state, reading(now - 10), BTreeMap::new(), now).unwrap();
    assert!(load_from_disk(&state).contains_key("work"));
}

fn readings_of(periods: &[&str]) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for period in periods {
        for (field, value) in [("utilization", "0.5"), ("reset", "5000")] {
            headers.insert(
                http::HeaderName::try_from(format!("anthropic-ratelimit-unified-{period}-{field}"))
                    .unwrap(),
                value.parse().unwrap(),
            );
        }
    }
    headers
}

#[cfg(unix)]
#[test]
fn a_window_last_seen_in_or_before_the_sign_in_second_is_never_saved() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap().join("state");
    let now = now();
    let status = http::StatusCode::OK;
    let mut state = State::default();
    state.observe_response(Some("work"), status, &readings_of(&["5h", "7d"]), now - 90);
    state.observe_response(Some("work"), status, &readings_of(&["5h"]), now - 30);
    state.observe_response(Some("same"), status, &readings_of(&["5h"]), now - 60);
    write_in(
        &dir,
        BTreeMap::new(),
        &BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::from([("work".to_owned(), now - 60), ("same".to_owned(), now - 60)]),
        now,
    )
    .unwrap();
    write_in(
        &dir,
        state.profiles.clone(),
        &state.window_seen,
        BTreeMap::new(),
        BTreeMap::new(),
        now,
    )
    .unwrap();
    let saved = decode(&read_file(&dir).unwrap());
    assert!(!saved.contains_key("same"));
    let work = saved["work"];
    assert!(work.five_hour.is_some() && work.seven_day.is_none());
}

#[cfg(unix)]
#[test]
fn an_unchanged_reading_after_a_sign_in_loads_at_once_and_is_saved_within_a_minute() {
    let now = now();
    let status = http::StatusCode::OK;
    let headers = readings_of(&["5h"]);
    let observe_at = |at| {
        let mut state = STATE.lock().unwrap();
        state.observe_response(Some("work"), status, &headers, at)
    };
    assert!(observe_at(now - 30));
    record_sign_in_at(now - 20);
    observe_at(now - 10);
    assert_eq!(load()["work"].observed_at, now - 10);
    assert!(observe_at(now + 30));
}

#[cfg(unix)]
fn record_sign_in_at(at: u64) {
    write_in(
        &crate::paths::state_dir(),
        BTreeMap::new(),
        &BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::from([("work".to_owned(), at)]),
        now(),
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn sign_in_times_keep_valid_names_the_past_the_newest_and_a_bound() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap().join("state");
    let now = now();
    let write = |name: &str, at| {
        write_in(
            &dir,
            BTreeMap::new(),
            &BTreeMap::new(),
            BTreeMap::new(),
            BTreeMap::from([(name.to_owned(), at)]),
            now,
        )
        .unwrap();
    };
    write("work", now - 5);
    write("work", now - 50);
    write("../bad", now - 1);
    write("future", now + 100);
    assert_eq!(
        read_signed_in(&dir, now),
        BTreeMap::from([("work".to_owned(), now - 5)])
    );
    for index in 0..MAX_PROFILES as u64 {
        write(&format!("p{index}"), now - 100 + index);
    }
    let signed_in = read_signed_in(&dir, now);
    assert_eq!(signed_in.len(), MAX_PROFILES);
    assert!(signed_in.contains_key("work") && !signed_in.contains_key("p0"));
}

#[cfg(unix)]
#[test]
fn a_reading_from_before_a_sign_in_is_not_recent() {
    record(Some("work"), http::StatusCode::OK, &readings_of(&["5h"]));
    assert!(has_recent_reading(&["work"], 60));
    record_sign_in("work");
    assert!(!has_recent_reading(&["work"], 60));
}
