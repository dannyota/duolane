use super::*;
use std::{os::unix::fs::PermissionsExt, os::unix::fs::symlink, sync::Mutex};

const SECRET: &str = "secret-name";
const ENABLED_HOOK: &str = r#"{"secret-name":{"enabled":true}}"#;
const DISABLED_HOOK: &str = r#"{"secret-name":{"enabled":false}}"#;

struct Tree {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Tree {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        Self { _dir: dir, root }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn mkdir(&self, relative: &str) {
        std::fs::create_dir_all(self.path(relative)).unwrap();
    }

    fn write(&self, relative: &str, contents: impl AsRef<[u8]>) {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn identity(&self, relative: &str) -> (u64, u64) {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(self.path(relative)).unwrap();
        (meta.dev(), meta.ino())
    }

    fn components(relative: &str) -> Vec<OsString> {
        relative
            .split('/')
            .filter(|part| !part.is_empty())
            .map(OsString::from)
            .collect()
    }

    fn walk_with(&self, workspace: &str, gate: &Gate) -> Result<(), Failure> {
        self.walk_as(workspace, self.identity(workspace), gate)
    }

    fn walk_as(&self, workspace: &str, identity: (u64, u64), gate: &Gate) -> Result<(), Failure> {
        let (dev, ino) = identity;
        let root = walk::open_search(&self.root).unwrap();
        super::walk(&root, &Self::components(workspace), dev, ino, gate)
    }

    fn walk(&self, workspace: &str) -> Result<(), Failure> {
        self.walk_with(workspace, &|_| true)
    }

    fn site(&self, workspace: &str) -> Site {
        let (dev, ino) = self.identity(workspace);
        Site::new(&self.path(workspace), dev, ino)
    }
}

fn blocked(
    folder: &'static str,
    entry: Option<&'static str>,
    levels: usize,
) -> Result<(), Failure> {
    Err(Failure::Blocked {
        folder,
        entry,
        levels,
    })
}

fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}

#[test]
fn every_ancestor_up_to_the_root_is_a_level() {
    let tree = Tree::new();
    tree.mkdir("a/ws");
    assert_eq!(tree.walk("a/ws"), Ok(()));
    tree.write("a/ws/.agents/hooks.json", ENABLED_HOOK);
    assert_eq!(tree.walk("a/ws"), blocked(".agents", Some("hooks.json"), 0));
    std::fs::remove_file(tree.path("a/ws/.agents/hooks.json")).unwrap();
    tree.write("a/.agents/hooks.json", ENABLED_HOOK);
    assert_eq!(tree.walk("a/ws"), blocked(".agents", Some("hooks.json"), 1));
    std::fs::remove_file(tree.path("a/.agents/hooks.json")).unwrap();
    tree.write(".agents/hooks.json", ENABLED_HOOK);
    assert_eq!(tree.walk("a/ws"), blocked(".agents", Some("hooks.json"), 2));
    tree.write(".agents/hooks.json", DISABLED_HOOK);
    assert_eq!(tree.walk("a/ws"), Ok(()));
}

#[test]
fn an_entry_above_a_git_directory_is_still_refused_with_its_level_count() {
    let tree = Tree::new();
    tree.mkdir("home/r/.git");
    tree.mkdir("home/r/a/.jj");
    tree.mkdir("home/r/a/b");
    tree.write("home/.agents/plugins.json", "{}");
    assert_eq!(
        tree.walk("home/r/a/b"),
        blocked(".agents", Some("plugins.json"), 3)
    );
    assert_eq!(
        tree.walk("home/r/a/b").unwrap_err().message(),
        "review blocked by .agents/plugins.json 3 levels above the workspace"
    );
    std::fs::remove_file(tree.path("home/.agents/plugins.json")).unwrap();
    tree.write(".gemini/config.json", "{}");
    assert_eq!(
        tree.walk("home/r/a/b"),
        blocked(".gemini", Some("config.json"), 4)
    );
}

#[test]
fn every_folder_name_is_checked() {
    for (folder, expected) in [
        (".agents", ".agents"),
        (".agent", ".agent"),
        ("_agents", "_agents"),
        ("_agent", "_agent"),
    ] {
        let tree = Tree::new();
        tree.mkdir("r/a");
        tree.write(&format!("r/{folder}/hooks.json"), ENABLED_HOOK);
        assert_eq!(tree.walk("r/a"), blocked(expected, Some("hooks.json"), 1));
        let message = tree.walk("r/a").unwrap_err().message();
        assert_eq!(
            message,
            format!("review blocked by {expected}/hooks.json 1 level above the workspace")
        );
    }
}

#[test]
fn every_row_is_refused_at_the_workspace_and_above_it() {
    let rows: [(&str, bool, Option<&'static str>); 8] = [
        ("hooks.json", true, Some("hooks.json")),
        ("mcp_config.json", true, Some("mcp_config.json")),
        ("plugins", false, Some("plugins")),
        ("plugins.json", true, Some("plugins.json")),
        ("agents", false, Some("agents")),
        ("agents.json", true, Some("agents.json")),
        ("workflows", false, Some("workflows")),
        ("workflows.json", true, Some("workflows.json")),
    ];
    for (name, file, entry) in rows {
        for (level, place) in [(0, "r/a/b"), (1, "r/a"), (2, "r")] {
            let tree = Tree::new();
            tree.mkdir("r/a/b");
            let path = format!("{place}/.agents/{name}");
            if file {
                tree.write(&path, ENABLED_HOOK);
            } else {
                tree.mkdir(&path);
            }
            assert_eq!(
                tree.walk("r/a/b"),
                blocked(".agents", entry, level),
                "{name} {level}"
            );
        }
    }
    let tree = Tree::new();
    tree.mkdir("r/a/b");
    tree.write(
        "r/.agents/mcp_config.json",
        r#"{"mcpServers":{"s":{"command":"x"}}}"#,
    );
    let message = tree.walk("r/a/b").unwrap_err().message();
    assert_eq!(
        message,
        "review blocked by .agents/mcp_config.json 2 levels above the workspace"
    );
}

#[test]
fn gemini_folder_rows_are_refused_at_every_level() {
    for (level, place) in [(0, "r/a/b"), (1, "r/a"), (2, "r")] {
        let tree = Tree::new();
        tree.mkdir("r/a/b");
        tree.write(&format!("{place}/.gemini/config.json"), "{}");
        assert_eq!(
            tree.walk("r/a/b"),
            blocked(".gemini", Some("config.json"), level)
        );
        let other = Tree::new();
        other.mkdir("r/a/b");
        other.mkdir("target");
        other.mkdir(&format!("{place}/.gemini"));
        assert_eq!(other.walk("r/a/b"), Ok(()));
        std::fs::remove_dir(other.path(&format!("{place}/.gemini"))).unwrap();
        symlink(
            other.path("target"),
            other.path(&format!("{place}/.gemini")),
        )
        .unwrap();
        assert_eq!(other.walk("r/a/b"), blocked(".gemini", None, level));
        std::fs::remove_file(other.path(&format!("{place}/.gemini"))).unwrap();
        other.write(&format!("{place}/.gemini"), "");
        assert_eq!(other.walk("r/a/b"), blocked(".gemini", None, level));
    }
}

#[test]
fn a_linked_or_non_directory_agents_folder_is_refused_at_every_level() {
    for (level, place) in [(0, "r/a/b"), (1, "r/a"), (2, "r")] {
        let linked = Tree::new();
        linked.mkdir("r/a/b");
        linked.mkdir("target");
        symlink(
            linked.path("target"),
            linked.path(&format!("{place}/.agents")),
        )
        .unwrap();
        assert_eq!(linked.walk("r/a/b"), blocked(".agents", None, level));
        let file = Tree::new();
        file.mkdir("r/a/b");
        file.write(&format!("{place}/.agents"), "");
        assert_eq!(file.walk("r/a/b"), blocked(".agents", None, level));
    }
}

#[test]
fn the_first_refusal_follows_level_then_folder_order() {
    let tree = Tree::new();
    tree.mkdir("r/a");
    tree.write("r/.agents/hooks.json", ENABLED_HOOK);
    tree.write("r/a/.gemini/config.json", "{}");
    tree.write("r/a/_agent/hooks.json", ENABLED_HOOK);
    assert_eq!(tree.walk("r/a"), blocked("_agent", Some("hooks.json"), 0));
    std::fs::remove_dir_all(tree.path("r/a/_agent")).unwrap();
    assert_eq!(tree.walk("r/a"), blocked(".gemini", Some("config.json"), 0));
}

#[test]
fn unopenable_levels_and_a_replaced_project_use_the_workspace_path_error() {
    let tree = Tree::new();
    tree.mkdir("r/a/b");
    if !is_root() {
        let identity = tree.identity("r/a/b");
        std::fs::set_permissions(tree.path("r/a"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let outcome = tree.walk_as("r/a/b", identity, &|_| true);
        std::fs::set_permissions(tree.path("r/a"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(outcome, Err(Failure::WorkspacePath));
    }
    let linked = Tree::new();
    linked.mkdir("real/ws");
    symlink(linked.path("real"), linked.path("link")).unwrap();
    let (dev, ino) = linked.identity("real/ws");
    let root = walk::open_search(&linked.root).unwrap();
    assert_eq!(
        super::walk(&root, &Tree::components("link/ws"), dev, ino, &|_| true),
        Err(Failure::WorkspacePath)
    );

    let replaced = Tree::new();
    replaced.mkdir("r/ws");
    let (dev, ino) = replaced.identity("r/ws");
    std::fs::rename(replaced.path("r/ws"), replaced.path("r/old")).unwrap();
    replaced.mkdir("r/ws");
    let root = walk::open_search(&replaced.root).unwrap();
    assert_eq!(
        super::walk(&root, &Tree::components("r/ws"), dev, ino, &|_| true),
        Err(Failure::WorkspacePath)
    );
    assert_eq!(
        super::walk(&root, &Tree::components("r/missing"), dev, ino, &|_| true),
        Err(Failure::WorkspacePath)
    );
}

#[test]
fn a_workspace_without_search_permission_uses_the_workspace_path_error() {
    if is_root() {
        return;
    }
    let tree = Tree::new();
    tree.mkdir("r/ws");
    let identity = tree.identity("r/ws");
    std::fs::set_permissions(tree.path("r/ws"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let outcome = tree.walk_as("r/ws", identity, &|_| true);
    std::fs::set_permissions(tree.path("r/ws"), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(outcome, Err(Failure::WorkspacePath));
    assert_eq!(
        outcome.unwrap_err().message(),
        "review blocked by the workspace path"
    );
}

#[test]
fn context_files_and_text_manifests_pass() {
    let tree = Tree::new();
    tree.mkdir("r/a");
    for place in ["r", "r/a"] {
        tree.write(&format!("{place}/AGENTS.md"), "text");
        tree.write(&format!("{place}/GEMINI.md"), "text");
        tree.mkdir(&format!("{place}/.agents/rules"));
        tree.mkdir(&format!("{place}/.agents/skills"));
        tree.write(
            &format!("{place}/.agents/skills.json"),
            r#"{"skills":["/x"]}"#,
        );
        tree.write(
            &format!("{place}/.agents/rules.json"),
            r#"{"rules":["../x"]}"#,
        );
        tree.write(&format!("{place}/.agents/hooks.json"), "{}");
        tree.write(
            &format!("{place}/.agents/mcp_config.json"),
            r#"{"mcpServers":{}}"#,
        );
    }
    assert_eq!(tree.walk("r/a"), Ok(()));
}

#[test]
fn json_files_follow_the_size_key_and_link_rules() {
    let tree = Tree::new();
    tree.mkdir("r/a");
    let hooks = "r/.agents/hooks.json";
    tree.write(hooks, r#"{"a":{"enabled":false},"a":{"enabled":false}}"#);
    assert_eq!(tree.walk("r/a"), blocked(".agents", Some("hooks.json"), 1));
    tree.write(hooks, "[]");
    assert_eq!(tree.walk("r/a"), blocked(".agents", Some("hooks.json"), 1));
    let padding = " ".repeat(LIMIT as usize - 2);
    tree.write(hooks, format!("{{}}{padding}"));
    assert_eq!(tree.walk("r/a"), Ok(()));
    tree.write(hooks, format!("{{}} {padding}"));
    assert_eq!(tree.walk("r/a"), blocked(".agents", Some("hooks.json"), 1));
    std::fs::remove_file(tree.path(hooks)).unwrap();
    tree.write("real.json", "{}");
    symlink(tree.path("real.json"), tree.path(hooks)).unwrap();
    assert_eq!(tree.walk("r/a"), blocked(".agents", Some("hooks.json"), 1));
    tree.write(
        "r/a/.agent/mcp_config.json",
        r#"{"mcpServers":{"a":{"disabled":true},"b":{"command":"x"}}}"#,
    );
    std::fs::remove_file(tree.path(hooks)).unwrap();
    assert_eq!(
        tree.walk("r/a"),
        blocked(".agent", Some("mcp_config.json"), 0)
    );
}

#[test]
fn messages_use_fixed_text_without_names() {
    let tree = Tree::new();
    tree.mkdir("r/a");
    tree.write(
        "r/.agents/hooks.json",
        format!(r#"{{"{SECRET}":{{"enabled":true}}}}"#),
    );
    assert!(!tree.walk("r/a").unwrap_err().message().contains(SECRET));
    for failure in [
        Failure::WorkspacePath,
        Failure::Timeout,
        Failure::Unavailable,
    ] {
        assert!(is_fixed_error(&failure.message()) || failure == Failure::Unavailable);
    }
    assert_eq!(
        Failure::Timeout.message(),
        "review blocked by the workspace check timeout"
    );
    assert_eq!(
        Failure::WorkspacePath.message(),
        "review blocked by the workspace path"
    );
}

#[test]
fn only_fixed_texts_with_a_decimal_count_are_accepted() {
    for text in [
        "review blocked by .agents",
        "review blocked by .agents/hooks.json",
        "review blocked by _agent/workflows.json 1 level above the workspace",
        "review blocked by .gemini 12 levels above the workspace",
        "review blocked by .gemini/config.json 2 levels above the workspace",
        "review blocked by the workspace path",
        "review blocked by the workspace check timeout",
    ] {
        assert!(is_fixed_error(text), "{text}");
    }
    for text in [
        "",
        "review blocked by ",
        "review blocked by .agents/secret",
        "review blocked by .agents/hooks.json 0 levels above the workspace",
        "review blocked by .agents/hooks.json 1 levels above the workspace",
        "review blocked by .agents/hooks.json 2 level above the workspace",
        "review blocked by .agents/hooks.json 02 levels above the workspace",
        "review blocked by .agents/hooks.json +2 levels above the workspace",
        "review blocked by .agents/hooks.json x levels above the workspace",
        "review blocked by .agents/hooks.json 2 levels above the workspace extra",
        "review blocked by .agents/hooks.json 2 levels above the workspace\n",
        "review blocked by .agents/hooks.json 99999999999 levels above the workspace",
        "review blocked by .agents/hooks.json  2 levels above the workspace",
        "review blocked by .agents2",
        "review blocked by the workspace",
        "review blocked by the repository root lookup",
        "review policy unavailable",
    ] {
        assert!(!is_fixed_error(text), "{text:?}");
    }
}

#[tokio::test]
async fn an_enabled_hook_added_between_prompts_blocks_the_second_prompt() {
    let tree = Tree::new();
    tree.mkdir("r/a");
    let site = tree.site("r/a");
    check_bounded(&site).await.unwrap();
    tree.write("r/.agents/hooks.json", ENABLED_HOOK);
    let error = check_bounded(&site).await.unwrap_err().to_string();
    assert_eq!(
        error,
        "review blocked by .agents/hooks.json 1 level above the workspace"
    );
    assert!(is_fixed_error(&error));
}

struct PreflightGate {
    held: Mutex<bool>,
    changed: std::sync::Condvar,
    step: Step,
}

impl PreflightGate {
    fn new(step: Step) -> Arc<Self> {
        Arc::new(Self {
            held: Mutex::new(true),
            changed: std::sync::Condvar::new(),
            step,
        })
    }

    fn release(&self) {
        *self.held.lock().unwrap() = false;
        self.changed.notify_all();
    }

    fn gate(self: &Arc<Self>) -> Arc<Gate> {
        let gate = self.clone();
        Arc::new(move |step| {
            if step == gate.step {
                let mut held = gate.held.lock().unwrap();
                while *held {
                    held = gate.changed.wait(held).unwrap();
                }
            }
            true
        })
    }
}

#[tokio::test(start_paused = true)]
async fn a_held_job_fails_with_the_timeout_error_without_sleeping() {
    let tree = Tree::new();
    tree.mkdir("r/a");
    let held = PreflightGate::new(Step::Check(0));
    let site = tree.site("r/a");
    let gate = held.gate();
    let task = tokio::spawn(async move { check_with_gate(&site, gate).await });
    tokio::task::yield_now().await;
    tokio::task::yield_now().await;
    tokio::time::advance(TIMEOUT + Duration::from_secs(1)).await;
    let error = task.await.unwrap().unwrap_err().to_string();
    held.release();
    assert_eq!(error, "review blocked by the workspace check timeout");
    assert!(is_fixed_error(&error));
}

#[tokio::test]
async fn a_released_gate_lets_the_check_finish() {
    let tree = Tree::new();
    tree.mkdir("r/a");
    let held = PreflightGate::new(Step::Check(0));
    held.release();
    check_with_gate(&tree.site("r/a"), held.gate())
        .await
        .unwrap();
}
