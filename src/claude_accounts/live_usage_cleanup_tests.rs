use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    projects: PathBuf,
    work: PathBuf,
    name: String,
}

fn private_dir(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
}

fn fixture() -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(root.path()).unwrap();
    let projects = home.join(".claude").join("projects");
    private_dir(&home.join(".claude"));
    private_dir(&projects);
    let work = home.join("duolane-usage-1234");
    let name = folder_name(&work).unwrap().to_string_lossy().into_owned();
    Fixture {
        _root: root,
        home,
        projects,
        work,
        name,
    }
}

fn make_folder(projects: &Path, name: &str) -> PathBuf {
    let folder = projects.join(name);
    private_dir(&folder.join("memory"));
    folder
}

fn named_profile(fixture: &Fixture, target: &Path) -> PathBuf {
    let profile = fixture.home.join("profile");
    private_dir(&profile);
    symlink(target, profile.join("projects")).unwrap();
    profile
}

#[test]
fn live_usage_cleanup_folder_name_follows_claude_rule() {
    assert_eq!(
        folder_name(Path::new("/tmp/duolane-usage_1.x")).unwrap(),
        OsString::from("-tmp-duolane-usage-1-x")
    );
    assert!(folder_name(Path::new("/tmp/caf\u{e9}")).is_none());
    assert!(folder_name(Path::new(&format!("/{}", "a".repeat(200)))).is_none());
}

#[test]
fn live_usage_cleanup_removes_empty_folder_for_default() {
    let f = fixture();
    let folder = make_folder(&f.projects, &f.name);
    let other = make_folder(&f.projects, "other");
    remove_probe_project(&f.home, None, &f.work);
    assert!(!folder.exists());
    assert!(other.join("memory").is_dir());
}

#[test]
fn live_usage_cleanup_removes_empty_folder_for_linked_profile() {
    let f = fixture();
    let folder = make_folder(&f.projects, &f.name);
    let profile = named_profile(&f, &f.projects);
    remove_probe_project(&f.home, Some(&profile), &f.work);
    assert!(!folder.exists());
    assert!(f.projects.is_dir());
}

#[test]
fn live_usage_cleanup_keeps_folder_with_content() {
    let f = fixture();
    let folder = make_folder(&f.projects, &f.name);
    std::fs::write(folder.join("memory").join("note.md"), b"x").unwrap();
    remove_probe_project(&f.home, None, &f.work);
    assert!(folder.join("memory").join("note.md").is_file());
    std::fs::remove_file(folder.join("memory").join("note.md")).unwrap();
    std::fs::write(folder.join("session.jsonl"), b"x").unwrap();
    remove_probe_project(&f.home, None, &f.work);
    assert!(folder.join("memory").is_dir());
    assert!(folder.join("session.jsonl").is_file());
}

#[test]
fn live_usage_cleanup_keeps_symlinked_folder_and_memory() {
    let f = fixture();
    let elsewhere = f.home.join("elsewhere");
    make_folder(&elsewhere, "kept");
    let folder = f.projects.join(&f.name);
    symlink(elsewhere.join("kept"), &folder).unwrap();
    remove_probe_project(&f.home, None, &f.work);
    assert!(folder.symlink_metadata().unwrap().is_symlink());
    assert!(elsewhere.join("kept").join("memory").is_dir());
    std::fs::remove_file(&folder).unwrap();
    private_dir(&folder);
    private_dir(&elsewhere.join("target"));
    symlink(elsewhere.join("target"), folder.join("memory")).unwrap();
    remove_probe_project(&f.home, None, &f.work);
    assert!(
        folder
            .join("memory")
            .symlink_metadata()
            .unwrap()
            .is_symlink()
    );
    assert!(elsewhere.join("target").is_dir());
}

#[test]
fn live_usage_cleanup_keeps_folder_when_profile_projects_points_elsewhere() {
    let f = fixture();
    let other = f.home.join("other-projects");
    private_dir(&other);
    let folder = make_folder(&other, &f.name);
    let default_folder = make_folder(&f.projects, &f.name);
    let profile = named_profile(&f, &other);
    remove_probe_project(&f.home, Some(&profile), &f.work);
    assert!(folder.join("memory").is_dir());
    assert!(default_folder.join("memory").is_dir());
}
