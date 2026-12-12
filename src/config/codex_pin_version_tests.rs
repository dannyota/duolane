use crate::config::tests::{ENV_LOCK, EnvGuard, isolated_env};
use crate::config::{
    PinSet, auth_token, check_config_file, codex_pin_version, config_override_summary_lines,
    load_config,
};

#[test]
fn codex_pin_version_family_objects_env_lists_and_summary() {
    let _guard = ENV_LOCK.lock().unwrap();
    let config = tempfile::TempDir::new().unwrap();
    let _env = isolated_env(&config);
    let path = config.path().join("config.json");

    let pin_lines = || {
        config_override_summary_lines(&load_config())
            .into_iter()
            .filter(|line| line.starts_with("codex.pinVersion"))
            .collect::<Vec<_>>()
    };
    let resolved = || {
        let pins = codex_pin_version();
        [
            pins.for_family("terra").map(ToString::to_string),
            pins.for_family("sol").map(ToString::to_string),
            pins.for_family("astra").map(ToString::to_string),
            pins.for_family("luna").map(ToString::to_string),
        ]
    };

    std::fs::write(
        &path,
        r#"{"codex":{"pinVersion":{"*":"06.1","astra":"6"}}}"#,
    )
    .unwrap();
    assert_eq!(
        resolved(),
        [
            Some("6.1".into()),
            Some("6.1".into()),
            Some("6".into()),
            Some("6.1".into()),
        ]
    );
    assert_eq!(pin_lines(), vec!["codex.pinVersion: 6.1, astra=6"]);

    std::fs::write(
        &path,
        r#"{"codex":{"pinVersion":{"luna":"6","terra":"6.1","*":"06.2","sol":""}}}"#,
    )
    .unwrap();
    assert_eq!(
        resolved(),
        [
            Some("6.1".into()),
            None,
            Some("6.2".into()),
            Some("6".into()),
        ]
    );
    assert_eq!(
        pin_lines(),
        vec!["codex.pinVersion: 6.2, terra=6.1, sol=none, luna=6"]
    );

    std::fs::write(
        &path,
        r#"{"codex":{"pinVersion":{"luna":"6","terra":"6.1"}}}"#,
    )
    .unwrap();
    assert_eq!(pin_lines(), vec!["codex.pinVersion: terra=6.1, luna=6"]);

    std::fs::write(&path, r#"{"codex":{"pinVersion":{"astra":"6"}}}"#).unwrap();
    assert_eq!(resolved(), [None, None, Some("6".into()), None]);
    assert_eq!(pin_lines(), vec!["codex.pinVersion: astra=6"]);

    for raw in [
        r#"{"codex":{"pinVersion":{"*":"6.1","luna":""}}}"#,
        r#"{"codex":{"pinVersion":{"*":"6.1","luna":"   "}}}"#,
        r#"{"codex":{"pinVersion":{"*":"6.1","luna":null}}}"#,
    ] {
        std::fs::write(&path, raw).unwrap();
        assert_eq!(
            resolved(),
            [
                Some("6.1".into()),
                Some("6.1".into()),
                Some("6.1".into()),
                None
            ]
        );
        assert_eq!(pin_lines(), vec!["codex.pinVersion: 6.1, luna=none"]);
    }

    for raw in [
        r#"{"codex":{"pinVersion":{"luna":""}}}"#,
        r#"{"codex":{"pinVersion":{"luna":null}}}"#,
    ] {
        std::fs::write(&path, raw).unwrap();
        assert_eq!(resolved(), [None, None, None, None]);
        assert!(pin_lines().is_empty());
    }

    for raw in [
        r#"{"codex":{"pinVersion":{}}}"#,
        r#"{"codex":{"pinVersion":{"*":""}}}"#,
        r#"{"codex":{"pinVersion":{"*":null}}}"#,
    ] {
        std::fs::write(&path, raw).unwrap();
        assert_eq!(codex_pin_version(), PinSet::default());
        assert!(pin_lines().is_empty());
    }

    for raw in [
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"*":"6.1","unknown":"6"}}}"#,
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"*":"6.1","*":"6"}}}"#,
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"terra":null,"terra":"6"}}}"#,
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"*":"6.1","ASTRA":"6"}}}"#,
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"*":"6.1","astra":6}}}"#,
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"*":6.1}}}"#,
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"terra":true}}}"#,
        r#"{"authToken":"toy-token","codex":{"pinVersion":{"*":"6.1","astra":"6.1a"}}}"#,
    ] {
        std::fs::write(&path, raw).unwrap();
        assert!(auth_token().as_deref() == Some("toy-token"));
        assert!(check_config_file().is_ok());
        assert_eq!(codex_pin_version(), PinSet::default());
        assert!(pin_lines().is_empty());
    }

    std::fs::write(
        &path,
        r#"{"codex":{"pinVersion":{"*":"6.1","sol":"6.0","astra":"5.6"}}}"#,
    )
    .unwrap();

    {
        let _pin = EnvGuard::set(
            "DUOLANE_CODEX_PIN_VERSION",
            " 6.2 , ASTRA = 6 , Sol = 06.0 ",
        );
        assert_eq!(
            resolved(),
            [
                Some("6.2".into()),
                Some("6.0".into()),
                Some("6".into()),
                Some("6.2".into()),
            ]
        );
        assert_eq!(pin_lines(), vec!["codex.pinVersion (env)"]);
    }

    {
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", "terra=6.2");
        assert_eq!(resolved(), [Some("6.2".into()), None, None, None]);
        assert_eq!(pin_lines(), vec!["codex.pinVersion (env)"]);
    }

    {
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", "6.2, astra=");
        assert_eq!(
            resolved(),
            [
                Some("6.2".into()),
                Some("6.2".into()),
                None,
                Some("6.2".into()),
            ]
        );
        assert_eq!(pin_lines(), vec!["codex.pinVersion (env)"]);
    }

    {
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", "6.1,luna=");
        assert_eq!(
            resolved(),
            [
                Some("6.1".into()),
                Some("6.1".into()),
                Some("6.1".into()),
                None
            ]
        );
    }

    {
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", "astra=");
        assert_eq!(resolved(), [None, None, None, None]);
        assert_eq!(pin_lines(), vec!["codex.pinVersion (env)"]);
    }

    {
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", "   ");
        assert_eq!(resolved(), [None, None, None, None]);
        assert_eq!(pin_lines(), vec!["codex.pinVersion (env)"]);
    }

    for invalid in [
        "astra=6, astra=6.1",
        "astra=6, ASTRA=6",
        "astra=, astra=6",
        "6.1,",
        ",6.1",
        "6.1, ,astra=6",
        ",",
        "6.1, 6.2",
        "6.1, 6.1",
        "nova=6.1",
        "*=6.1",
        "=6.1",
        "6.1, astra=6.1a",
        "6.1, astra=1.2.3.4",
    ] {
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", invalid);
        assert_eq!(
            resolved(),
            [
                Some("6.1".into()),
                Some("6.0".into()),
                Some("5.6".into()),
                Some("6.1".into()),
            ]
        );
        assert_eq!(
            pin_lines(),
            vec!["codex.pinVersion: 6.1, sol=6.0, astra=5.6"]
        );
    }
}

#[test]
fn invalid_environment_value_rejects_the_whole_list() {
    let _guard = ENV_LOCK.lock().unwrap();
    let config = tempfile::TempDir::new().unwrap();
    let _env = isolated_env(&config);
    for value in ["6.1,astra=bad", "*=6.1", "*=", "6.1,"] {
        let _pin = EnvGuard::set("DUOLANE_CODEX_PIN_VERSION", value);
        assert_eq!(codex_pin_version(), PinSet::default());
        assert!(
            !config_override_summary_lines(&load_config())
                .iter()
                .any(|line| line.starts_with("codex.pinVersion"))
        );
    }
}

#[test]
fn own_pin_reports_family_entry_only() {
    let pins = PinSet::parse_env("6.1, astra=6.3").unwrap();
    assert_eq!(
        pins.own_pin("astra").map(ToString::to_string).as_deref(),
        Some("6.3")
    );
    assert!(pins.own_pin("sol").is_none());
}
