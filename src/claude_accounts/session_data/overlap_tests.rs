use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::core_tests::make_profile;
use super::hook_ops::HookOps;
use super::safety_tests::{assert_refused_zero_mutation, setup_case, snapshot_tree};
use super::{Limits, SHARED_SESSION_DIRS, check, prepare, prepare_with};
use crate::claude_accounts::store::open_private_lock;

fn precreate_lock(profile: &Path) {
    let store = File::open(profile.parent().unwrap()).unwrap();
    open_private_lock(&store, ".session-migration.lock").unwrap();
}

struct RestoreMode(PathBuf, u32);

impl Drop for RestoreMode {
    fn drop(&mut self) {
        fs::set_permissions(&self.0, fs::Permissions::from_mode(self.1)).unwrap();
    }
}

fn repoint_after_phase1(
    root: &Path,
    claude: &Path,
    target: &Path,
) -> (HookOps, Rc<RefCell<BTreeMap<PathBuf, String>>>) {
    let snapshot = Rc::new(RefCell::new(BTreeMap::new()));
    let hook_snapshot = Rc::clone(&snapshot);
    let (root, claude, target) = (
        root.to_path_buf(),
        claude.to_path_buf(),
        target.to_path_buf(),
    );
    let ops = HookOps {
        on_after_phase1: Some(Box::new(move || {
            fs::remove_file(&claude).unwrap();
            symlink(&target, &claude).unwrap();
            *hook_snapshot.borrow_mut() = snapshot_tree(&root);
        })),
        ..HookOps::default()
    };
    (ops, snapshot)
}

#[test]
fn claude_directory_resolving_into_the_account_store_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();

    let (home, profile, fd) = setup_case(&root, "claude-to-other-profile");
    let (other, _other_fd) = make_profile(profile.parent().unwrap().parent().unwrap(), "other");
    symlink(&other, home.join(".claude")).unwrap();
    let msg = assert_refused_zero_mutation(&root, &fd, &profile, &home);
    assert!(msg.contains("account store"));

    let (home, profile, fd) = setup_case(&root, "claude-to-store");
    symlink(profile.parent().unwrap(), home.join(".claude")).unwrap();
    let msg = assert_refused_zero_mutation(&root, &fd, &profile, &home);
    assert!(msg.contains("account store"));
}

#[test]
fn search_only_ancestor_of_the_profile_does_not_refuse_the_launch() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let gate = root.join("gate");
    fs::create_dir(&gate).unwrap();
    let (profile, fd) = make_profile(&gate, "profile");
    let _restore = RestoreMode(gate.clone(), 0o755);
    fs::set_permissions(&gate, fs::Permissions::from_mode(0o111)).unwrap();

    check(&fd, &profile, &home).unwrap();
    prepare(&fd, &profile, &home, &mut |_| {}).unwrap();
    for item in SHARED_SESSION_DIRS {
        assert!(
            fs::symlink_metadata(profile.join(item))
                .unwrap()
                .is_symlink()
        );
    }
}

#[test]
fn claude_directory_repointed_into_the_store_after_validation_is_refused_when_opened() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let start = root.join("start");
    fs::create_dir(&start).unwrap();
    symlink(&start, home.join(".claude")).unwrap();
    let (profile, fd) = make_profile(&root, "profile");
    let (other, _other_fd) = make_profile(&root, "other");
    precreate_lock(&profile);

    let (mut ops, snapshot) = repoint_after_phase1(&root, &home.join(".claude"), &other);
    let err = prepare_with(
        &fd,
        &profile,
        &home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("account store"));
    assert_eq!(snapshot_tree(&root), *snapshot.borrow());
}

#[test]
fn profile_inside_an_item_of_a_claude_directory_repointed_after_validation_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let home = root.join("home");
    fs::create_dir(&home).unwrap();
    let start = root.join("start");
    fs::create_dir(&start).unwrap();
    symlink(&start, home.join(".claude")).unwrap();
    let shared = root.join("shared");
    for item in SHARED_SESSION_DIRS {
        fs::create_dir_all(shared.join(item)).unwrap();
    }
    let (profile, fd) = make_profile(&shared.join("plans"), "profile");
    precreate_lock(&profile);

    let (mut ops, snapshot) = repoint_after_phase1(&root, &home.join(".claude"), &shared);
    let err = prepare_with(
        &fd,
        &profile,
        &home,
        Limits::PRODUCTION,
        &mut ops,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("lies inside"));
    assert_eq!(snapshot_tree(&root), *snapshot.borrow());
}
