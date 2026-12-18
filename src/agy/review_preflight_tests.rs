use super::*;
use std::os::unix::fs::symlink;
use std::path::Path;

struct Workspace {
    dir: tempfile::TempDir,
}

impl Workspace {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn agents(&self) -> std::path::PathBuf {
        let path = self.dir.path().join(".agents");
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn write(&self, name: &str, contents: impl AsRef<[u8]>) {
        std::fs::write(self.agents().join(name), contents).unwrap();
    }

    fn check(&self) -> std::result::Result<(), Stage> {
        let handle = File::open(self.dir.path()).unwrap();
        check(&handle, &AtomicU8::new(0))
    }
}

const SECRET: &str = "secret-name";

#[test]
fn absent_agents_passes_and_linked_agents_blocks() {
    let workspace = Workspace::new();
    assert_eq!(workspace.check(), Ok(()));
    let target = tempfile::tempdir().unwrap();
    symlink(target.path(), workspace.dir.path().join(".agents")).unwrap();
    assert_eq!(workspace.check(), Err(Stage::Agents));
}

#[test]
fn dangling_agents_link_and_agents_file_block() {
    let workspace = Workspace::new();
    symlink(
        workspace.dir.path().join("missing"),
        workspace.dir.path().join(".agents"),
    )
    .unwrap();
    assert_eq!(workspace.check(), Err(Stage::Agents));
    let other = Workspace::new();
    std::fs::write(other.dir.path().join(".agents"), "").unwrap();
    assert_eq!(other.check(), Err(Stage::Agents));
}

#[test]
fn hooks_must_each_disable_themselves() {
    let workspace = Workspace::new();
    workspace.write("hooks.json", "{}");
    assert_eq!(workspace.check(), Ok(()));
    workspace.write(
        "hooks.json",
        format!(r#"{{"{SECRET}":{{"enabled":false,"PreToolUse":[]}}}}"#),
    );
    assert_eq!(workspace.check(), Ok(()));
    workspace.write(
        "hooks.json",
        format!(r#"{{"{SECRET}":{{"enabled":false}},"other":{{"PreToolUse":[]}}}}"#),
    );
    assert_eq!(workspace.check(), Err(Stage::Hooks));
    workspace.write("hooks.json", r#"{"one":{"enabled":"false"}}"#);
    assert_eq!(workspace.check(), Err(Stage::Hooks));
}

#[test]
fn mcp_config_requires_sole_key_and_disabled_servers() {
    let workspace = Workspace::new();
    workspace.write("mcp_config.json", r#"{"mcpServers":{}}"#);
    assert_eq!(workspace.check(), Ok(()));
    workspace.write(
        "mcp_config.json",
        format!(r#"{{"mcpServers":{{"{SECRET}":{{"disabled":true,"command":"x"}}}}}}"#),
    );
    assert_eq!(workspace.check(), Ok(()));
    workspace.write(
        "mcp_config.json",
        r#"{"mcpServers":{"a":{"disabled":true}},"extra":1}"#,
    );
    assert_eq!(workspace.check(), Err(Stage::Mcp));
    workspace.write(
        "mcp_config.json",
        r#"{"mcpServers":{"a":{"disabled":true},"b":{"command":"x"}}}"#,
    );
    assert_eq!(workspace.check(), Err(Stage::Mcp));
}

#[test]
fn duplicate_keys_oversize_and_non_objects_block() {
    let workspace = Workspace::new();
    workspace.write(
        "hooks.json",
        r#"{"a":{"enabled":false},"a":{"enabled":false}}"#,
    );
    assert_eq!(workspace.check(), Err(Stage::Hooks));
    workspace.write("hooks.json", "[]");
    assert_eq!(workspace.check(), Err(Stage::Hooks));
    let padding = " ".repeat(LIMIT as usize - 2);
    workspace.write("hooks.json", format!("{{}}{padding}"));
    assert_eq!(workspace.check(), Ok(()));
    workspace.write("hooks.json", format!("{{}} {padding}"));
    assert_eq!(workspace.check(), Err(Stage::Hooks));
}

#[test]
fn linked_configuration_blocks() {
    let workspace = Workspace::new();
    let target = tempfile::tempdir().unwrap();
    let real = target.path().join("real.json");
    std::fs::write(&real, "{}").unwrap();
    symlink(&real, workspace.agents().join("hooks.json")).unwrap();
    assert_eq!(workspace.check(), Err(Stage::Hooks));
    std::fs::remove_file(workspace.agents().join("hooks.json")).unwrap();
    symlink(&real, workspace.agents().join("mcp_config.json")).unwrap();
    assert_eq!(workspace.check(), Err(Stage::Mcp));
}

#[test]
fn any_plugins_entry_blocks() {
    let workspace = Workspace::new();
    assert_eq!(workspace.check(), Ok(()));
    std::fs::create_dir(workspace.agents().join("plugins")).unwrap();
    assert_eq!(workspace.check(), Err(Stage::Plugins));
    std::fs::remove_dir(workspace.agents().join("plugins")).unwrap();
    symlink(Path::new("missing"), workspace.agents().join("plugins")).unwrap();
    assert_eq!(workspace.check(), Err(Stage::Plugins));
}

#[test]
fn messages_never_contain_names() {
    for stage in [Stage::Agents, Stage::Hooks, Stage::Mcp, Stage::Plugins] {
        assert!(!stage.message().contains(SECRET));
    }
}
