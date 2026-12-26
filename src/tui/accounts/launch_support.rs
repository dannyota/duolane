use super::Accounts;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

pub(super) const SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";

pub(super) fn launched_on_default(accounts: &mut Accounts) -> (tempfile::TempDir, std::fs::File) {
    let root = tempfile::tempdir().unwrap();
    let state = root.path().join("state");
    let dir = state.join("launches/0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&dir).unwrap();
    for path in [&state, &state.join("launches"), &dir] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    for (name, text) in [
        ("session", SESSION),
        ("profile", "default"),
        ("liveness.lock", ""),
    ] {
        std::fs::write(dir.join(name), text).unwrap();
        std::fs::set_permissions(dir.join(name), std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let lock = std::fs::File::options()
        .read(true)
        .write(true)
        .open(dir.join("liveness.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::NonBlockingLockExclusive).unwrap();
    accounts.session_switch.state_dir = Some(state);
    let roster = (
        accounts.names.clone(),
        accounts.identities.clone(),
        accounts.selected.clone(),
        false,
    );
    accounts.session_switch.roster_loader = Some(Arc::new(move || Ok(roster.clone())));
    (root, lock)
}
