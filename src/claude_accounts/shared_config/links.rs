use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use rustix::fs::{self, AtFlags, FileType};
use rustix::io::Errno;

use super::paths::{
    ExpectKind, FileId, LINKED_DIRS, LinkDestState, OpenedSource, check_profile_root,
    create_managed_link, current_uid, file_id, inspect_link_dest, is_shared_skill_name,
    list_dir_entries, open_profile_skills, read_link_raw, resolve_source, unlink_stale_link,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum LinkTargetKind {
    FixedDir(String),
    SkillEntry(OsString),
}

impl LinkTargetKind {
    pub(super) fn relative_display(&self) -> PathBuf {
        match self {
            Self::FixedDir(name) => PathBuf::from(name),
            Self::SkillEntry(name) => Path::new("skills").join(name),
        }
    }

    fn expect_kind(&self) -> ExpectKind {
        match self {
            Self::FixedDir(_) => ExpectKind::Directory,
            Self::SkillEntry(_) => ExpectKind::FileOrDirectory,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct PendingLink {
    pub(super) kind: LinkTargetKind,
    pub(super) target: PathBuf,
    pub(super) source_id: FileId,
}

#[derive(Clone, Debug)]
pub(super) struct StaleLink {
    pub(super) kind: LinkTargetKind,
    pub(super) target: PathBuf,
    pub(super) link_id: FileId,
}

#[derive(Clone, Debug)]
pub(super) struct LinkConflict {
    pub(super) kind: LinkTargetKind,
    pub(super) target: PathBuf,
    pub(super) source_id: FileId,
}

pub(super) struct LinkPlan {
    pub(super) to_create: Vec<PendingLink>,
    pub(super) to_unlink: Vec<StaleLink>,
    pub(super) conflicts: Vec<LinkConflict>,
}

fn check_stale_entry(
    parent_dir: &File,
    name: &OsStr,
    expected_target: &Path,
    expect_kind: ExpectKind,
) -> Result<Option<FileId>> {
    let stat = match fs::statat(parent_dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    if FileType::from_raw_mode(stat.st_mode) != FileType::Symlink {
        return Ok(None);
    }
    ensure!(stat.st_uid == current_uid(), "profile link has wrong owner");
    let raw = read_link_raw(parent_dir, name)?;
    ensure!(
        raw.as_slice() == expected_target.as_os_str().as_bytes(),
        "profile link target mismatch for {:?}",
        name
    );
    ensure!(
        resolve_source(expected_target, expect_kind)?.is_none(),
        "source appeared during link inspection"
    );
    Ok(Some(file_id(&stat)))
}

pub(super) fn plan_links(profile_dir: &File, logical_claude: &Path) -> Result<LinkPlan> {
    check_profile_root(profile_dir)?;
    let claude_present = resolve_source(logical_claude, ExpectKind::Directory)?.is_some();

    let mut to_create = Vec::new();
    let mut to_unlink = Vec::new();
    let mut conflicts = Vec::new();

    for item in LINKED_DIRS {
        let target = logical_claude.join(item);
        let source = if claude_present {
            resolve_source(&target, ExpectKind::Directory)?
        } else {
            None
        };
        let kind = LinkTargetKind::FixedDir(item.to_owned());
        match source {
            Some(opened) => {
                match inspect_link_dest(profile_dir, OsStr::new(item), &target, false)? {
                    LinkDestState::MatchingLink(_) => {}
                    LinkDestState::Absent => to_create.push(PendingLink {
                        kind,
                        target,
                        source_id: opened.id(),
                    }),
                    LinkDestState::ExistingReal => conflicts.push(LinkConflict {
                        kind,
                        target,
                        source_id: opened.id(),
                    }),
                }
            }
            None => {
                if let Some(link_id) = check_stale_entry(
                    profile_dir,
                    OsStr::new(item),
                    &target,
                    ExpectKind::Directory,
                )? {
                    to_unlink.push(StaleLink {
                        kind,
                        target,
                        link_id,
                    });
                }
            }
        }
    }

    let source_skills_path = logical_claude.join("skills");
    let mut source_skills: BTreeMap<OsString, (PathBuf, FileId)> = BTreeMap::new();
    if claude_present
        && let Some(opened) = resolve_source(&source_skills_path, ExpectKind::Directory)?
    {
        let OpenedSource::Directory(skills_fd, _) = opened else {
            bail!("skills source is not a directory");
        };
        for entry in list_dir_entries(&skills_fd)? {
            if !is_shared_skill_name(&entry) {
                continue;
            }
            let target = source_skills_path.join(&entry);
            let child =
                resolve_source(&target, ExpectKind::FileOrDirectory)?.with_context(|| {
                    format!("skill source {:?} disappeared during preparation", entry)
                })?;
            source_skills.insert(entry, (target, child.id()));
        }
    }

    let profile_skills = open_profile_skills(profile_dir, false)?;

    for (entry, (target, source_id)) in &source_skills {
        let kind = LinkTargetKind::SkillEntry(entry.clone());
        match &profile_skills {
            Some(skills_dir) => match inspect_link_dest(skills_dir, entry, target, true)? {
                LinkDestState::MatchingLink(_) => {}
                LinkDestState::Absent => to_create.push(PendingLink {
                    kind,
                    target: target.clone(),
                    source_id: *source_id,
                }),
                LinkDestState::ExistingReal => conflicts.push(LinkConflict {
                    kind,
                    target: target.clone(),
                    source_id: *source_id,
                }),
            },
            None => to_create.push(PendingLink {
                kind,
                target: target.clone(),
                source_id: *source_id,
            }),
        }
    }

    if let Some(skills_dir) = &profile_skills {
        for entry in list_dir_entries(skills_dir)? {
            if !is_shared_skill_name(&entry) || source_skills.contains_key(&entry) {
                continue;
            }
            let expected_target = source_skills_path.join(&entry);
            if let Some(link_id) = check_stale_entry(
                skills_dir,
                &entry,
                &expected_target,
                ExpectKind::FileOrDirectory,
            )? {
                to_unlink.push(StaleLink {
                    kind: LinkTargetKind::SkillEntry(entry),
                    target: expected_target,
                    link_id,
                });
            }
        }
    }

    Ok(LinkPlan {
        to_create,
        to_unlink,
        conflicts,
    })
}

pub(super) fn apply_pending_link(profile_dir: &File, item: &PendingLink) -> Result<()> {
    match &item.kind {
        LinkTargetKind::FixedDir(name) => create_managed_link(
            profile_dir,
            OsStr::new(name),
            &item.target,
            item.kind.expect_kind(),
            item.source_id,
        ),
        LinkTargetKind::SkillEntry(name) => {
            let skills_dir =
                open_profile_skills(profile_dir, true)?.context("profile skills unavailable")?;
            create_managed_link(
                &skills_dir,
                name,
                &item.target,
                item.kind.expect_kind(),
                item.source_id,
            )
        }
    }
}

pub(super) fn apply_stale_link(profile_dir: &File, item: &StaleLink) -> Result<()> {
    match &item.kind {
        LinkTargetKind::FixedDir(name) => unlink_stale_link(
            profile_dir,
            OsStr::new(name),
            &item.target,
            item.link_id,
            item.kind.expect_kind(),
        ),
        LinkTargetKind::SkillEntry(name) => {
            let skills_dir =
                open_profile_skills(profile_dir, false)?.context("profile skills missing")?;
            unlink_stale_link(
                &skills_dir,
                name,
                &item.target,
                item.link_id,
                item.kind.expect_kind(),
            )
        }
    }
}

#[cfg(test)]
fn sync_links_without_conflicts(profile_dir: &File, home: &Path) -> Result<()> {
    let canonical_home = super::paths::resolve_checked_home(home)?;
    let logical_claude = canonical_home.join(".claude");
    let plan = plan_links(profile_dir, &logical_claude)?;
    ensure!(
        plan.conflicts.is_empty(),
        "profile has existing configuration that requires migration"
    );
    for stale in &plan.to_unlink {
        apply_stale_link(profile_dir, stale)?;
    }
    for link in &plan.to_create {
        apply_pending_link(profile_dir, link)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn make_profile(root: &Path) -> (PathBuf, File) {
        let profile = root.join("profile");
        std::fs::create_dir(&profile).unwrap();
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700)).unwrap();
        let fd = File::open(&profile).unwrap();
        (profile, fd)
    }

    #[test]
    fn shared_links_matrix_skills_filtering_and_plugins_isolation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let claude = home.join(".claude");
        std::fs::create_dir_all(&claude).unwrap();
        for dir in LINKED_DIRS {
            std::fs::create_dir_all(claude.join(dir)).unwrap();
            std::fs::set_permissions(claude.join(dir), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        std::fs::create_dir_all(claude.join("skills/alpha")).unwrap();
        std::fs::create_dir_all(claude.join("skills/synced")).unwrap();
        std::fs::create_dir_all(claude.join("skills/SYNCED-custom")).unwrap();
        std::fs::create_dir_all(claude.join("skills/Synced")).unwrap();
        std::fs::create_dir_all(claude.join("skills/.trash")).unwrap();
        std::fs::write(claude.join("skills/.DS_Store"), b"x").unwrap();
        std::fs::create_dir_all(claude.join("plugins/cache/toy")).unwrap();
        std::fs::write(claude.join("plugins/installed_plugins.json"), b"{}").unwrap();

        let (profile, profile_fd) = make_profile(&root);
        std::fs::create_dir_all(profile.join("skills/synced")).unwrap();
        std::fs::write(profile.join("skills/synced/account.md"), b"private").unwrap();
        std::fs::create_dir_all(profile.join("skills/.trash")).unwrap();
        std::fs::create_dir_all(profile.join("skills/profile-only")).unwrap();
        std::fs::create_dir_all(profile.join("plugins/data")).unwrap();
        std::fs::write(profile.join("plugins/data/local.txt"), b"keep").unwrap();

        sync_links_without_conflicts(&profile_fd, &home).unwrap();

        for dir in LINKED_DIRS {
            let link = profile.join(dir);
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "{dir}"
            );
            assert_eq!(std::fs::read_link(&link).unwrap(), claude.join(dir));
        }
        assert!(
            !std::fs::symlink_metadata(profile.join("skills"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_link(profile.join("skills/alpha")).unwrap(),
            claude.join("skills/alpha")
        );
        assert_eq!(
            std::fs::read_link(profile.join("skills/SYNCED-custom")).unwrap(),
            claude.join("skills/SYNCED-custom")
        );
        assert!(
            !std::fs::symlink_metadata(profile.join("skills/synced"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read(profile.join("skills/synced/account.md")).unwrap(),
            b"private"
        );
        assert!(
            !std::fs::symlink_metadata(profile.join("skills/.trash"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!profile.join("skills/.DS_Store").exists());
        assert!(profile.join("skills/profile-only").is_dir());
        assert!(
            !std::fs::symlink_metadata(profile.join("plugins"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(!profile.join("plugins/cache").exists());
        assert!(!profile.join("plugins/installed_plugins.json").exists());
        assert_eq!(
            std::fs::read(profile.join("plugins/data/local.txt")).unwrap(),
            b"keep"
        );

        sync_links_without_conflicts(&profile_fd, &home).unwrap();
    }

    #[test]
    fn shared_links_retain_dot_claude_symlink_and_reject_unsafe_sources() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let dotfiles = root.join("dotfiles/claude");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(dotfiles.join("agents")).unwrap();
        std::fs::create_dir_all(root.join("dotfiles/real-hooks")).unwrap();
        symlink(root.join("dotfiles/real-hooks"), dotfiles.join("hooks")).unwrap();
        symlink(&dotfiles, home.join(".claude")).unwrap();

        let (profile, profile_fd) = make_profile(&root);
        sync_links_without_conflicts(&profile_fd, &home).unwrap();

        assert_eq!(
            std::fs::read_link(profile.join("agents")).unwrap(),
            home.join(".claude/agents")
        );
        assert_eq!(
            std::fs::read_link(profile.join("hooks")).unwrap(),
            home.join(".claude/hooks")
        );

        symlink("loop-b", dotfiles.join("loop-a")).unwrap();
        symlink("loop-a", dotfiles.join("loop-b")).unwrap();
        symlink("loop-a", dotfiles.join("commands")).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        std::fs::remove_file(dotfiles.join("commands")).unwrap();

        symlink(root.join("missing-target"), dotfiles.join("commands")).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        std::fs::remove_file(dotfiles.join("commands")).unwrap();

        std::fs::create_dir(dotfiles.join("commands")).unwrap();
        std::fs::set_permissions(
            dotfiles.join("commands"),
            std::fs::Permissions::from_mode(0o775),
        )
        .unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        std::fs::set_permissions(
            dotfiles.join("commands"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        sync_links_without_conflicts(&profile_fd, &home).unwrap();
    }

    #[test]
    fn stale_managed_links_unlink_safely_and_wrong_targets_are_errors() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let claude = home.join(".claude");
        std::fs::create_dir_all(claude.join("agents")).unwrap();
        std::fs::create_dir_all(claude.join("skills/alpha")).unwrap();
        std::fs::create_dir_all(claude.join("skills/beta")).unwrap();

        let (profile, profile_fd) = make_profile(&root);
        sync_links_without_conflicts(&profile_fd, &home).unwrap();

        std::fs::remove_dir(claude.join("agents")).unwrap();
        std::fs::remove_dir(claude.join("skills/beta")).unwrap();
        sync_links_without_conflicts(&profile_fd, &home).unwrap();

        assert!(std::fs::symlink_metadata(profile.join("agents")).is_err());
        assert!(std::fs::symlink_metadata(profile.join("skills/beta")).is_err());
        assert_eq!(
            std::fs::read_link(profile.join("skills/alpha")).unwrap(),
            claude.join("skills/alpha")
        );

        let foreign = root.join("foreign");
        std::fs::create_dir(&foreign).unwrap();
        std::fs::write(foreign.join("keep"), b"data").unwrap();
        symlink(&foreign, profile.join("agents")).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        assert!(
            std::fs::symlink_metadata(profile.join("agents"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(foreign.join("keep")).unwrap(), b"data");
        std::fs::remove_file(profile.join("agents")).unwrap();

        symlink(claude.join("skills/alpha"), profile.join("skills/gamma")).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        assert!(
            std::fs::symlink_metadata(profile.join("skills/gamma"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        std::fs::remove_file(profile.join("skills/gamma")).unwrap();

        symlink(claude.join("skills/synced"), profile.join("skills/synced")).unwrap();
        sync_links_without_conflicts(&profile_fd, &home).unwrap();
        assert!(
            std::fs::symlink_metadata(profile.join("skills/synced"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn shared_links_reject_unsafe_profile_canonical_target_long_chain_and_unsafe_stale_source() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let home = root.join("home");
        let dotfiles = root.join("dotfiles/claude");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(dotfiles.join("agents")).unwrap();
        std::fs::create_dir_all(dotfiles.join("skills/alpha")).unwrap();
        symlink(&dotfiles, home.join(".claude")).unwrap();

        let (profile, profile_fd) = make_profile(&root);
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700)).unwrap();

        symlink(dotfiles.join("agents"), profile.join("agents")).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        assert_eq!(
            std::fs::read_link(profile.join("agents")).unwrap(),
            dotfiles.join("agents")
        );
        std::fs::remove_file(profile.join("agents")).unwrap();

        let other_skills = root.join("other-skills");
        std::fs::create_dir(&other_skills).unwrap();
        symlink(&other_skills, profile.join("skills")).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        std::fs::remove_file(profile.join("skills")).unwrap();

        sync_links_without_conflicts(&profile_fd, &home).unwrap();
        std::fs::remove_dir(dotfiles.join("skills/alpha")).unwrap();
        std::fs::set_permissions(
            dotfiles.join("skills"),
            std::fs::Permissions::from_mode(0o775),
        )
        .unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
        assert!(
            std::fs::symlink_metadata(profile.join("skills/alpha"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        std::fs::set_permissions(
            dotfiles.join("skills"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();

        let chain_dir = root.join("chain");
        std::fs::create_dir(&chain_dir).unwrap();
        std::fs::create_dir(chain_dir.join("end")).unwrap();
        let mut prev = chain_dir.join("end");
        for i in 0..42 {
            let link = chain_dir.join(format!("l{i}"));
            symlink(&prev, &link).unwrap();
            prev = link;
        }
        symlink(&prev, dotfiles.join("commands")).unwrap();
        assert!(sync_links_without_conflicts(&profile_fd, &home).is_err());
    }
}
