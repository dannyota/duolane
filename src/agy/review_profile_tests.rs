use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn profile_round_trip() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    let profile = ReviewProfile::create(&home).unwrap();
    let dir = home.join(".gemini/antigravity-cli").join(profile.name());
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o7777,
        0o700
    );
    assert_eq!(
        std::fs::metadata(dir.join("settings.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o600
    );
    assert_eq!(std::fs::read(dir.join("settings.json")).unwrap(), SETTINGS);
    profile.verify().unwrap();
    profile.cleanup().unwrap();
    assert!(!dir.exists());
}

#[test]
fn settings_handle_is_read_only() {
    use std::os::fd::AsRawFd;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    let profile = ReviewProfile::create(&home).unwrap();
    let flags = unsafe { libc::fcntl(profile.settings.file.as_raw_fd(), libc::F_GETFL) };
    assert_ne!(flags, -1);
    assert_eq!(flags & libc::O_ACCMODE, libc::O_RDONLY);
    profile.cleanup().unwrap();
}

#[test]
fn unsafe_home_paths_fail() {
    use std::os::unix::fs::symlink;
    assert!(ReviewProfile::create(Path::new("relative")).is_err());
    assert!(ReviewProfile::create(Path::new("/tmp/../tmp")).is_err());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    symlink(&home, home.join(".gemini")).unwrap();
    assert!(ReviewProfile::create(&home).is_err());
}

#[test]
fn verify_rejects_tampering_and_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let parent = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&parent).unwrap();
    let profile = ReviewProfile::create(&home).unwrap();
    let dir = parent.join(profile.name());
    std::fs::write(dir.join("settings.json"), b"tampered").unwrap();
    assert!(profile.verify().is_err());
    std::fs::write(dir.join("settings.json"), SETTINGS).unwrap();
    profile.verify().unwrap();
    std::fs::rename(dir.join("settings.json"), dir.join("old")).unwrap();
    std::fs::write(dir.join("settings.json"), SETTINGS).unwrap();
    std::fs::set_permissions(
        dir.join("settings.json"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    assert!(profile.verify().is_err());
    std::fs::rename(&dir, parent.join("old-dir")).unwrap();
    std::fs::create_dir(&dir).unwrap();
    assert!(profile.verify().is_err());
    assert!(profile.cleanup().is_err());
}

#[test]
fn cleanup_removes_cache_and_log_without_following_symlinks() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let parent = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&parent).unwrap();
    let outside = home.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep"), b"keep").unwrap();
    let profile = ReviewProfile::create(&home).unwrap();
    let dir = parent.join(profile.name());
    std::fs::create_dir_all(dir.join("cache/nested")).unwrap();
    std::fs::create_dir(dir.join("log")).unwrap();
    std::fs::write(dir.join("log/file"), b"x").unwrap();
    symlink(&outside, dir.join("cache/nested/link")).unwrap();
    profile.cleanup().unwrap();
    assert!(!dir.exists());
    assert!(outside.join("keep").exists());
}

#[test]
fn existing_profile_name_is_never_reused() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let parent = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&parent).unwrap();
    let name = "duolane-review-00000000000000000000000000000000";
    std::fs::create_dir(parent.join(name)).unwrap();
    assert!(ReviewProfile::create_inner(&home, name.into()).is_err());
    assert!(parent.join(name).is_dir());
}

#[test]
fn unsafe_writable_ancestor_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(ReviewProfile::create(&home).is_err());
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o1777)).unwrap();
    let profile = ReviewProfile::create(&home).unwrap();
    profile.cleanup().unwrap();
}

#[test]
fn owner_and_mode_rules_accept_root_sticky_and_primary_group() {
    let uid = 1000;
    let gid = 1000;
    let ancestor = Kind::Directory { ancestor: true };
    assert!(owner_is_safe(0, uid, true));
    assert!(!owner_is_safe(0, uid, false));
    assert!(safe_mode::mode_is_safe(ancestor, 0, 0, 0o041777, uid, gid));
    assert!(!safe_mode::mode_is_safe(ancestor, 0, 0, 0o040777, uid, gid));
    assert!(safe_mode::mode_is_safe(
        ancestor, uid, gid, 0o040775, uid, gid
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn verify_rejects_acl_changes() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let parent = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&parent).unwrap();
    let profile = ReviewProfile::create(&home).unwrap();
    let settings = parent.join(profile.name()).join("settings.json");
    let status = std::process::Command::new("/bin/chmod")
        .env_clear()
        .args(["+a", "everyone deny writeattr"])
        .arg(&settings)
        .status()
        .unwrap();
    assert!(status.success());
    assert!(profile.verify().is_err());
    assert!(
        std::process::Command::new("/bin/chmod")
            .env_clear()
            .arg("-N")
            .arg(&settings)
            .status()
            .unwrap()
            .success()
    );
    profile.cleanup().unwrap();
}

#[test]
fn failed_profile_setup_removes_created_directory() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let parent = home.join(".gemini/antigravity-cli");
    std::fs::create_dir_all(&parent).unwrap();
    let name = "duolane-review-00000000000000000000000000000000";
    let original = unsafe { libc::umask(0o700) };
    let result = ReviewProfile::create_inner(&home, name.into());
    unsafe { libc::umask(original) };
    assert!(result.is_err());
    assert!(!parent.join(name).exists());
}
