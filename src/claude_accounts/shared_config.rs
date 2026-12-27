pub(super) mod copies;
mod links;
pub(super) mod migration;
pub(super) mod paths;

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use super::{LaunchEnvironment, plugins_overridden, shared_plugins_dir};

use copies::{CopyMetadata, DesiredCopy, DesiredMcp};
use links::LinkPlan;
use migration::CopyConflict;
use paths::{COPIED_FILES, check_profile_root, resolve_checked_dir, resolve_checked_home};

struct Plan {
    link_plan: LinkPlan,
    copy_conflicts: Vec<CopyConflict>,
    desired_copies: BTreeMap<&'static str, DesiredCopy>,
    desired_mcp: DesiredMcp,
    metadata: CopyMetadata,
    metadata_exists: bool,
    environment: LaunchEnvironment,
}

impl Plan {
    fn conflict_paths(&self, profile_path: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for conflict in &self.link_plan.conflicts {
            out.push(profile_path.join(conflict.kind.relative_display()));
        }
        for conflict in &self.copy_conflicts {
            out.push(profile_path.join(conflict.name));
        }
        out
    }

    fn has_conflicts(&self) -> bool {
        !self.link_plan.conflicts.is_empty() || !self.copy_conflicts.is_empty()
    }
}

fn build_plan(profile_dir: &File, home: &Path, intercept_port: u16) -> Result<Plan> {
    check_profile_root(profile_dir)?;
    let canonical_home = resolve_checked_home(home)?;
    let logical_claude = canonical_home.join(".claude");
    let link_plan = links::plan_links(profile_dir, &logical_claude)?;
    if !plugins_overridden() {
        let checked = shared_plugins_dir(&canonical_home);
        resolve_checked_dir(&checked, false).with_context(|| {
            format!(
                "unsafe plugins folder {}",
                crate::text::filter_terminal_text(&checked.to_string_lossy())
            )
        })?;
    }
    let (metadata, metadata_exists) = copies::load_metadata(profile_dir)?;

    let mut extra_no_proxy = Vec::new();
    let desired_copies = copies::read_desired_copies(&logical_claude, |bytes, path| {
        let (sanitized, hosts) =
            crate::intercept::settings_env::validate_and_sanitize_named_settings(
                bytes,
                path,
                intercept_port,
            )?;
        extra_no_proxy = hosts;
        Ok(sanitized)
    })?;

    let mut copy_conflicts = Vec::new();
    for name in COPIED_FILES {
        let limit = copies::limit_for_copy(name);
        if desired_copies.contains_key(name) {
            if metadata.files.contains_key(name) {
                let _ = copies::read_profile_file(profile_dir, name, limit)?;
            } else if let Some(dest_id) = copies::inspect_profile_file_meta(profile_dir, name)? {
                copy_conflicts.push(CopyConflict { name, dest_id });
            }
        } else if metadata.files.contains_key(name) {
            let _ = copies::read_profile_file(profile_dir, name, limit)?;
        }
    }

    let desired_mcp = copies::read_desired_mcp(&canonical_home)?;
    copies::check_profile_claude_json(profile_dir)?;

    Ok(Plan {
        link_plan,
        copy_conflicts,
        desired_copies,
        desired_mcp,
        metadata,
        metadata_exists,
        environment: LaunchEnvironment {
            extra_no_proxy,
            plugins_dir: Some(shared_plugins_dir(home)),
        },
    })
}

fn format_conflict_list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| crate::text::filter_terminal_text(&p.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(", ")
}

fn apply_remaining(profile_dir: &File, plan: &mut Plan, warn: &mut dyn FnMut(&str)) -> Result<()> {
    for stale in &plan.link_plan.to_unlink {
        links::apply_stale_link(profile_dir, stale)?;
    }
    for pending in &plan.link_plan.to_create {
        links::apply_pending_link(profile_dir, pending)?;
    }
    for name in COPIED_FILES {
        match plan.desired_copies.get(name) {
            Some(item) => {
                copies::publish_single_copy(profile_dir, item, &mut plan.metadata, warn)?;
            }
            None => {
                copies::remove_stale_managed_copy(profile_dir, name, &mut plan.metadata, warn)?;
            }
        }
    }
    copies::sync_mcp_servers(
        profile_dir,
        &plan.desired_mcp,
        &mut plan.metadata,
        plan.metadata_exists,
        warn,
    )?;
    Ok(())
}

pub(crate) fn check_before_stop(
    profile_dir: &File,
    profile_path: &Path,
    profile_name: &str,
    home: &Path,
    intercept_port: u16,
    intercept_password: &str,
) -> Result<()> {
    let plan = build_plan(profile_dir, home, intercept_port)?;
    if plan.has_conflicts() {
        let listed = format_conflict_list(&plan.conflict_paths(profile_path));
        let safe_name = crate::text::filter_terminal_text(profile_name);
        bail!(
            "profile {safe_name:?} has existing configuration that requires migration ({listed}); launch it normally with `duolane claude` first"
        );
    }
    let effective_label = profile_path.join("settings.json").display().to_string();
    if let Some(desired) = plan.desired_copies.get("settings.json") {
        let _ = crate::intercept::settings_env::check_effective_user_settings_bytes(
            &desired.bytes,
            &effective_label,
            intercept_port,
            intercept_password,
            false,
        )?;
    } else if !plan.metadata.files.contains_key("settings.json")
        && let Some(kept) =
            copies::read_profile_file(profile_dir, "settings.json", copies::MAX_SETTINGS_BYTES)?
    {
        let _ = crate::intercept::settings_env::check_effective_user_settings_bytes(
            &kept.bytes,
            &effective_label,
            intercept_port,
            intercept_password,
            false,
        )?;
    }
    Ok(())
}

pub(crate) fn prepare_for_switch(
    profile_dir: &File,
    profile_path: &Path,
    profile_name: &str,
    home: &Path,
    intercept_port: u16,
) -> Result<LaunchEnvironment> {
    prepare_for_switch_with(
        profile_dir,
        profile_path,
        profile_name,
        home,
        intercept_port,
        &mut |msg| eprintln!("{msg}"),
    )
}

fn prepare_for_switch_with(
    profile_dir: &File,
    profile_path: &Path,
    profile_name: &str,
    home: &Path,
    intercept_port: u16,
    warn: &mut dyn FnMut(&str),
) -> Result<LaunchEnvironment> {
    let mut plan = build_plan(profile_dir, home, intercept_port)?;
    if plan.has_conflicts() {
        let listed = format_conflict_list(&plan.conflict_paths(profile_path));
        let safe_name = crate::text::filter_terminal_text(profile_name);
        bail!(
            "profile {safe_name:?} has existing configuration that requires migration ({listed}); launch it normally with `duolane claude` first"
        );
    }
    apply_remaining(profile_dir, &mut plan, warn)?;
    Ok(plan.environment)
}

pub(crate) fn prepare_for_launch(
    profile_dir: &File,
    profile_path: &Path,
    profile_name: &str,
    home: &Path,
    intercept_port: u16,
    after_confirm: impl FnOnce() -> Result<()>,
) -> Result<LaunchEnvironment> {
    prepare_for_launch_with(
        profile_dir,
        profile_path,
        home,
        intercept_port,
        |conflicts| {
            let approved =
                migration::prompt_migration_confirmation(profile_name, profile_path, conflicts)?;
            after_confirm()?;
            Ok(approved)
        },
        &mut |msg| eprintln!("{msg}"),
    )
}

pub(crate) fn prepare_for_launch_with(
    profile_dir: &File,
    profile_path: &Path,
    home: &Path,
    intercept_port: u16,
    confirm: impl FnOnce(&[PathBuf]) -> Result<bool>,
    warn: &mut dyn FnMut(&str),
) -> Result<LaunchEnvironment> {
    let mut plan = build_plan(profile_dir, home, intercept_port)?;
    if plan.has_conflicts() {
        let conflicts = plan.conflict_paths(profile_path);
        ensure!(confirm(&conflicts)?, "configuration migration declined");
        migration::migrate_conflicts(
            profile_dir,
            &plan.link_plan.conflicts,
            &plan.copy_conflicts,
            &plan.desired_copies,
            &mut plan.metadata,
            warn,
        )?;
    }
    apply_remaining(profile_dir, &mut plan, warn)?;
    Ok(plan.environment)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn make_profile(root: &Path) -> (PathBuf, File) {
        let profile = root.join("profile");
        std::fs::create_dir(&profile).unwrap();
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fd = File::open(&profile).unwrap();
        (profile, fd)
    }

    #[test]
    fn migration_prompts_once_moves_conflicts_to_backup_keeps_native_skills_and_plugins() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let claude = home.join(".claude");
        std::fs::create_dir_all(claude.join("agents")).unwrap();
        std::fs::create_dir_all(claude.join("skills/shared-skill")).unwrap();
        std::fs::write(
            claude.join("settings.json"),
            r#"{"model":"opus","env":{"HTTPS_PROXY":"http://duolane:toy@127.0.0.1:18766","NO_PROXY":"corp.example"}}"#,
        )
        .unwrap();
        std::fs::write(claude.join("statusline.sh"), b"#!/bin/sh\necho default\n").unwrap();
        std::fs::set_permissions(
            claude.join("statusline.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let (profile, profile_fd) = make_profile(&root);
        std::fs::create_dir_all(profile.join("agents")).unwrap();
        std::fs::write(profile.join("agents/old.md"), b"old-agent").unwrap();
        std::fs::create_dir_all(profile.join("skills/shared-skill")).unwrap();
        std::fs::write(profile.join("skills/shared-skill/old.md"), b"old-skill").unwrap();
        std::fs::create_dir_all(profile.join("skills/synced")).unwrap();
        std::fs::write(profile.join("skills/synced/keep.md"), b"account-synced").unwrap();
        std::fs::create_dir_all(profile.join("plugins/data")).unwrap();
        std::fs::write(profile.join("plugins/data/keep.json"), b"{}").unwrap();
        std::fs::write(profile.join("settings.json"), b"{\"model\":\"old\"}\n").unwrap();
        std::fs::set_permissions(
            profile.join("settings.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        std::fs::write(profile.join("statusline.sh"), b"#!/bin/sh\necho old\n").unwrap();
        std::fs::set_permissions(
            profile.join("statusline.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(profile.join("CLAUDE.md"), b"# Unrelated local file\n").unwrap();

        let switch_err =
            check_before_stop(&profile_fd, &profile, "backup", &home, 18766, "toy").unwrap_err();
        assert!(switch_err.to_string().contains("migration"));
        assert!(!profile.join(".duolane-config").exists());

        let declined = prepare_for_launch_with(
            &profile_fd,
            &profile,
            &home,
            18766,
            |_| Ok(false),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(declined.to_string().contains("declined"));
        assert_eq!(
            std::fs::read(profile.join("settings.json")).unwrap(),
            b"{\"model\":\"old\"}\n"
        );
        assert!(!profile.join(".duolane-config").exists());

        let mut prompt_calls = 0;
        let mut prompted = Vec::new();
        let extra = prepare_for_launch_with(
            &profile_fd,
            &profile,
            &home,
            18766,
            |conflicts| {
                prompt_calls += 1;
                prompted = conflicts.to_vec();
                Ok(true)
            },
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(prompt_calls, 1);
        assert_eq!(
            prompted,
            vec![
                profile.join("agents"),
                profile.join("skills/shared-skill"),
                profile.join("settings.json"),
                profile.join("statusline.sh"),
            ]
        );
        assert_eq!(extra.extra_no_proxy, vec!["corp.example"]);

        assert_eq!(
            std::fs::read_link(profile.join("agents")).unwrap(),
            claude.join("agents")
        );
        assert_eq!(
            std::fs::read_link(profile.join("skills/shared-skill")).unwrap(),
            claude.join("skills/shared-skill")
        );
        assert_eq!(
            std::fs::read(profile.join("skills/synced/keep.md")).unwrap(),
            b"account-synced"
        );
        assert_eq!(
            std::fs::read(profile.join("plugins/data/keep.json")).unwrap(),
            b"{}"
        );
        assert_eq!(
            std::fs::read(profile.join("CLAUDE.md")).unwrap(),
            b"# Unrelated local file\n"
        );
        let copied_settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(profile.join("settings.json")).unwrap()).unwrap();
        assert_eq!(copied_settings["model"], "opus");
        assert!(copied_settings.get("env").is_none());

        let backup_runs: Vec<_> = std::fs::read_dir(profile.join(".duolane-config/backups"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(backup_runs.len(), 1);
        let run = &backup_runs[0];
        assert_eq!(
            std::fs::read(run.join("agents/old.md")).unwrap(),
            b"old-agent"
        );
        assert_eq!(
            std::fs::read(run.join("skills/shared-skill/old.md")).unwrap(),
            b"old-skill"
        );
        assert_eq!(
            std::fs::read(run.join("settings.json")).unwrap(),
            b"{\"model\":\"old\"}\n"
        );
        assert_eq!(
            std::fs::metadata(run.join("settings.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(run.join("statusline.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        check_before_stop(&profile_fd, &profile, "backup", &home, 18766, "toy").unwrap();
        let switch_extra =
            prepare_for_switch_with(&profile_fd, &profile, "backup", &home, 18766, &mut |_| {})
                .unwrap();
        assert_eq!(switch_extra.extra_no_proxy, vec!["corp.example"]);
    }

    #[test]
    fn named_preparation_carries_the_default_plugins_folder_only_when_it_is_safe() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let plugins = home.join(".claude/plugins");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let (profile, profile_fd) = make_profile(&root);
        let prepare =
            || prepare_for_switch_with(&profile_fd, &profile, "backup", &home, 18766, &mut |_| {});
        let check = || check_before_stop(&profile_fd, &profile, "backup", &home, 18766, "toy");

        assert_eq!(prepare().unwrap().plugins_dir, Some(plugins.clone()));
        check().unwrap();
        assert!(!plugins.exists());

        let linked_home = root.join("linked-home");
        std::os::unix::fs::symlink(&home, &linked_home).unwrap();
        let safe = root.join("safe-plugins");
        std::fs::create_dir(&safe).unwrap();
        std::fs::set_permissions(&safe, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&safe, &plugins).unwrap();
        let linked = prepare_for_switch_with(
            &profile_fd,
            &profile,
            "backup",
            &linked_home,
            18766,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(
            linked.plugins_dir,
            Some(linked_home.join(".claude/plugins"))
        );
        std::fs::remove_file(&plugins).unwrap();

        std::fs::create_dir(&plugins).unwrap();
        std::fs::set_permissions(&plugins, std::fs::Permissions::from_mode(0o777)).unwrap();
        for error in [check().unwrap_err(), prepare().err().unwrap()] {
            assert!(format!("{error:#}").contains(&plugins.display().to_string()));
        }
    }

    #[test]
    fn invalid_or_duplicate_key_keybindings_refused_before_migration_and_copy() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let claude = home.join(".claude");
        std::fs::create_dir_all(&claude).unwrap();
        let (profile, profile_fd) = make_profile(&root);
        std::fs::write(profile.join("keybindings.json"), b"{\"bindings\":[]}\n").unwrap();

        for bad in [
            b"{invalid".as_slice(),
            b"[]".as_slice(),
            b"{\"bindings\":[{\"a\":1,\"a\":2}]}".as_slice(),
        ] {
            std::fs::write(claude.join("keybindings.json"), bad).unwrap();
            let err = prepare_for_launch_with(
                &profile_fd,
                &profile,
                &home,
                18766,
                |_| panic!("migration confirmation must not run for invalid keybindings.json"),
                &mut |_| {},
            )
            .unwrap_err();
            assert!(!err.to_string().is_empty());
            assert_eq!(
                std::fs::read(profile.join("keybindings.json")).unwrap(),
                b"{\"bindings\":[]}\n"
            );
            assert!(!profile.join(".duolane-config").exists());
        }

        std::fs::write(
            claude.join("keybindings.json"),
            b"{\"bindings\":[{\"context\":\"Chat\"}]}\n",
        )
        .unwrap();
        prepare_for_launch_with(
            &profile_fd,
            &profile,
            &home,
            18766,
            |_| Ok(true),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(
            std::fs::read(profile.join("keybindings.json")).unwrap(),
            b"{\"bindings\":[{\"context\":\"Chat\"}]}\n"
        );
    }
}
