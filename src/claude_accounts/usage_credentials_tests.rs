use super::*;

#[test]
fn credential_parser_requires_unexpired_profile_scope() {
    let valid = br#"{"claudeAiOauth":{"accessToken":"toy","expiresAt":2000,"scopes":["user:profile"],"refreshToken":"ignored"}}"#.to_vec();
    let credential = parse(valid, 1000).ok().unwrap();
    assert!(credential.access_token() == "toy");
    let expired =
        br#"{"claudeAiOauth":{"accessToken":"toy","expiresAt":1000,"scopes":["user:profile"]}}"#
            .to_vec();
    assert!(matches!(parse(expired, 1000), Err(LookupError::Fallback)));
}

#[test]
fn credential_parser_rejects_duplicates_and_missing_scope() {
    let duplicate = br#"{"claudeAiOauth":{"accessToken":"a","accessToken":"b","expiresAt":2000,"scopes":["user:profile"]}}"#.to_vec();
    assert!(matches!(parse(duplicate, 1000), Err(LookupError::Failure)));
    let missing =
        br#"{"claudeAiOauth":{"accessToken":"toy","expiresAt":2000,"scopes":["other"]}}"#.to_vec();
    assert!(matches!(parse(missing, 1000), Err(LookupError::Fallback)));
    assert!(matches!(
        parse(b"{".to_vec(), 1000),
        Err(LookupError::Failure)
    ));
}

#[test]
fn service_and_account_are_derived_without_search() {
    assert_eq!(
        service(std::path::Path::new("/tmp/profile"), true).as_deref(),
        Some("Claude Code-credentials")
    );
    assert_eq!(
        service(std::path::Path::new("/tmp/profile"), false).as_deref(),
        Some("Claude Code-credentials-902e721c")
    );
    assert!(service(std::path::Path::new("/tmp/é"), false).is_none());
    assert_eq!(sanitize_account(Some("valid.user-1")), "valid.user-1");
    assert_eq!(sanitize_account(Some("bad/name")), "claude-code-user");
}

#[test]
fn file_lookup_rejects_unsafe_file_and_detects_token_change() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(".credentials.json");
    let cancel = AtomicBool::new(false);
    let write = |token: &str| {
        std::fs::write(&path, format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}","expiresAt":4102444800000,"scopes":["user:profile"]}}}}"#)).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };
    write("toy-one");
    let source = Source::File(root.path().to_owned());
    let credential = Credential {
        token: read_source(&source, &cancel).ok().unwrap(),
        source,
    };
    assert!(credential.unchanged(&cancel).ok().unwrap());
    write("toy-two");
    assert!(!credential.unchanged(&cancel).ok().unwrap());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        read_file(root.path(), &cancel),
        Err(LookupError::Failure)
    ));
}

#[test]
fn keychain_uses_fixed_arguments_and_only_exit_44_means_missing() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fake-security");
    std::fs::write(&path, "#!/bin/sh\n[ \"$1\" = find-generic-password ] && [ \"$2\" = -a ] && [ \"$3\" = tester ] && [ \"$4\" = -w ] && [ \"$5\" = -s ] && [ \"$6\" = service ] || exit 1\nexit 44\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cancel = AtomicBool::new(false);
    assert!(matches!(
        keychain(&path, "tester", "service", &cancel),
        Ok(KeychainResult::Missing)
    ));
    assert!(matches!(
        keychain(&path, "tester", "wrong", &cancel),
        Ok(KeychainResult::Unavailable)
    ));
    std::fs::write(&path, "#!/bin/sh\nhead -c 65537 /dev/zero\n").unwrap();
    assert!(matches!(
        keychain(&path, "tester", "service", &cancel),
        Err(LookupError::Failure)
    ));
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        keychain(&path, "tester", "service", &cancel),
        Err(LookupError::Failure)
    ));
}

#[test]
fn credential_lookup_rejects_empty_override_values() {
    let names = [
        "CLAUDE_SECURESTORAGE_CONFIG_DIR",
        "CLAUDE_CODE_CUSTOM_OAUTH_URL",
        "CLAUDE_CODE_OAUTH_CLIENT_ID",
    ];
    for name in names {
        unsafe { std::env::remove_var(name) };
    }
    for name in names {
        for value in ["", "configured"] {
            unsafe { std::env::set_var(name, value) };
            assert!(matches!(
                lookup(Path::new("/tmp/profile"), false, &AtomicBool::new(false)),
                Err(LookupError::Failure)
            ));
            unsafe { std::env::remove_var(name) };
        }
    }
}

#[test]
fn keychain_cancellation_kills_running_child() {
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fake-security");
    std::fs::write(&path, "#!/bin/sh\nexec 1>&-\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cancelled = AtomicBool::new(false);
    let observed = Cell::new(None);
    let late = crate::process_group::probe::LateMembers::join(1);
    let result = keychain_with(
        &path,
        "tester",
        "service",
        &cancelled,
        Instant::now,
        |eof, pid| {
            if eof {
                let pid = rustix::process::Pid::from_raw(pid as i32).unwrap();
                assert!(matches!(
                    rustix::process::waitid(
                        rustix::process::WaitId::Pid(pid),
                        rustix::process::WaitIdOptions::EXITED
                            | rustix::process::WaitIdOptions::NOHANG
                            | rustix::process::WaitIdOptions::NOWAIT
                    ),
                    Ok(None)
                ));
                observed.set(Some(pid));
                cancelled.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(matches!(result, Err(LookupError::Failure)));
    let pid = observed.get().unwrap();
    assert!(matches!(
        rustix::process::waitid(
            rustix::process::WaitId::Pid(pid),
            rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOHANG
        ),
        Err(rustix::io::Errno::CHILD)
    ));
    late.assert_killed();
}

#[test]
fn keychain_deadline_covers_child_after_stdout_closes() {
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fake-security");
    std::fs::write(&path, "#!/bin/sh\nexec 1>&-\nexec /bin/sleep 30\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cancelled = AtomicBool::new(false);
    let observed = Cell::new(None);
    let start = Instant::now();
    let result = keychain_with(
        &path,
        "tester",
        "service",
        &cancelled,
        || {
            if observed.get().is_some() {
                start + Duration::from_secs(5)
            } else {
                start
            }
        },
        |eof, pid| {
            if eof {
                let pid = rustix::process::Pid::from_raw(pid as i32).unwrap();
                assert!(matches!(
                    rustix::process::waitid(
                        rustix::process::WaitId::Pid(pid),
                        rustix::process::WaitIdOptions::EXITED
                            | rustix::process::WaitIdOptions::NOHANG
                            | rustix::process::WaitIdOptions::NOWAIT
                    ),
                    Ok(None)
                ));
                observed.set(Some(pid));
            }
        },
    );
    assert!(matches!(result, Ok(KeychainResult::Unavailable)));
    let pid = observed.get().unwrap();
    assert!(matches!(
        rustix::process::waitid(
            rustix::process::WaitId::Pid(pid),
            rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOHANG
        ),
        Err(rustix::io::Errno::CHILD)
    ));
}

#[test]
fn secret_bytes_can_be_erased_before_drop() {
    let mut bytes = SecretBytes(b"synthetic credential".to_vec());
    bytes.zeroize();
    assert!(bytes.0.is_empty());
}
