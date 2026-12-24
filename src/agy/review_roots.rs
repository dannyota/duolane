use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    io::Read,
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::{sync::watch, time::Instant};

const MAX_LINK_BYTES: u64 = 4096;
const MAX_WORKTREE_ENTRIES: usize = 64;
const MAX_RAW_PATH_BYTES: usize = 4096;
const MAX_LOCATIONS: usize = 16;
const MAX_MEDIA_TOKEN_BYTES: usize = 64;
const MAX_CONTENT_LAYERS: usize = 8;
const MAX_FPS: f64 = 240.0;
const ROOT_LOAD_TIMEOUT: Duration = Duration::from_secs(2);
const PATH_RESOLVE_TIMEOUT: Duration = Duration::from_secs(1);

#[cfg(test)]
pub(super) type RootLoader = std::sync::Arc<dyn Fn(&Path) -> Vec<PathBuf> + Send + Sync>;
#[cfg(test)]
tokio::task_local! {
    pub(super) static TEST_ROOT_LOADER: RootLoader;
}

pub(super) enum ReadDecision {
    Allow,
    Reject,
    Interrupted,
}

enum LoadOutcome {
    Loaded(Vec<PathBuf>),
    Interrupted,
}

enum ResolveOutcome {
    Resolved(HashMap<PathBuf, PathBuf>),
    Failed,
    Interrupted,
}

fn read_link_file(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_LINK_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_LINK_BYTES + 1).read_to_end(&mut buf).ok()?;
    if buf.len() > MAX_LINK_BYTES as usize {
        return None;
    }
    if let Some(stripped) = buf.strip_suffix(b"\r\n") {
        buf.truncate(stripped.len());
    } else if let Some(stripped) = buf.strip_suffix(b"\n") {
        buf.truncate(stripped.len());
    }
    if buf.is_empty() || buf.contains(&0) {
        return None;
    }
    Some(buf)
}

fn bytes_to_path(bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(bytes)))
}

fn parse_gitdir_link(bytes: &[u8]) -> Option<PathBuf> {
    let rest = bytes.strip_prefix(b"gitdir: ")?;
    bytes_to_path(rest)
}

fn resolve_against(base: &Path, raw: &Path) -> Option<PathBuf> {
    if raw.as_os_str().is_empty() {
        return None;
    }
    std::fs::canonicalize(base.join(raw)).ok()
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

fn single_normal_component(path: &Path) -> Option<&OsStr> {
    let mut parts = path.components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(name)), None) => Some(name),
        _ => None,
    }
}

fn common_dir(w: &Path) -> Option<PathBuf> {
    let w_git = w.join(".git");
    let meta = std::fs::symlink_metadata(&w_git).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    if meta.file_type().is_dir() {
        return std::fs::canonicalize(&w_git).ok();
    }
    let raw_gitdir = parse_gitdir_link(&read_link_file(&w_git)?)?;
    let g = resolve_against(w, &raw_gitdir)?;
    let raw_common = bytes_to_path(&read_link_file(&g.join("commondir"))?)?;
    let c = resolve_against(&g, &raw_common)?;
    let worktrees = c.join("worktrees");
    if !is_real_dir(&worktrees) || !is_real_dir(&g) {
        return None;
    }
    let rel = g.strip_prefix(&worktrees).ok()?;
    single_normal_component(rel)?;
    let raw_back = bytes_to_path(&read_link_file(&g.join("gitdir"))?)?;
    let resolved_back = resolve_against(&g, &raw_back)?;
    let resolved_w_git = std::fs::canonicalize(&w_git).ok()?;
    if resolved_back != resolved_w_git {
        return None;
    }
    Some(c)
}

fn worktree_root(c: &Path, e: &Path, w: &Path, home: &Path) -> Option<PathBuf> {
    let raw_common = bytes_to_path(&read_link_file(&e.join("commondir"))?)?;
    if resolve_against(e, &raw_common)? != c {
        return None;
    }
    let raw_gitdir_bytes = read_link_file(&e.join("gitdir"))?;
    if !(raw_gitdir_bytes == b".git" || raw_gitdir_bytes.ends_with(b"/.git")) {
        return None;
    }
    let raw_gitdir = bytes_to_path(&raw_gitdir_bytes)?;
    let candidate = e.join(&raw_gitdir);
    let r_raw = candidate.parent()?;
    let r = std::fs::canonicalize(r_raw).ok()?;
    let r_git = r.join(".git");
    let r_target = parse_gitdir_link(&read_link_file(&r_git)?)?;
    if resolve_against(&r, &r_target)? != e {
        return None;
    }
    if r == w || r == Path::new("/") || home.starts_with(&r) {
        return None;
    }
    Some(r)
}

pub(super) fn load_roots_with_home(workspace: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let Some(home_raw) = home.filter(|path| path.is_absolute()) else {
        return Vec::new();
    };
    let Ok(home) = std::fs::canonicalize(home_raw) else {
        return Vec::new();
    };
    let Ok(w) = std::fs::canonicalize(workspace) else {
        return Vec::new();
    };
    let Some(c) = common_dir(&w) else {
        return Vec::new();
    };
    let worktrees = c.join("worktrees");
    if !is_real_dir(&worktrees) {
        return Vec::new();
    }
    let Ok(dir) = std::fs::read_dir(&worktrees) else {
        return Vec::new();
    };
    let mut seen = 0usize;
    let mut names = Vec::new();
    for entry in dir {
        seen += 1;
        if seen > MAX_WORKTREE_ENTRIES {
            return Vec::new();
        }
        let Ok(entry) = entry else {
            continue;
        };
        names.push(entry.file_name());
    }
    let mut roots = Vec::new();
    for name in names {
        if single_normal_component(Path::new(&name)).is_none() {
            continue;
        }
        let entry_path = worktrees.join(&name);
        if !is_real_dir(&entry_path) {
            continue;
        }
        let Ok(e) = std::fs::canonicalize(&entry_path) else {
            continue;
        };
        if let Some(root) = worktree_root(&c, &e, &w, &home)
            && !roots.contains(&root)
        {
            roots.push(root);
        }
    }
    roots
}

pub(super) fn load_roots(workspace: &Path) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    load_roots_with_home(workspace, home.as_deref())
}

pub(super) fn valid_raw_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= MAX_RAW_PATH_BYTES
        && !path.as_bytes().contains(&0)
        && path[1..]
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn valid_non_negative_int(value: &Value) -> bool {
    value.as_i64().is_some_and(|number| number >= 0)
}

fn valid_media_token(value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        !text.is_empty()
            && text.len() <= MAX_MEDIA_TOKEN_BYTES
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

fn valid_cell_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'$')
}

fn valid_visible_cells(value: &Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    if text.is_empty() || text.len() > MAX_MEDIA_TOKEN_BYTES {
        return false;
    }
    match text.split_once(':') {
        Some((start, end)) => valid_cell_part(start) && valid_cell_part(end),
        None => valid_cell_part(text),
    }
}

fn valid_media_options(value: &Value) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    object.iter().all(|(key, value)| match key.as_str() {
        "StartPage" | "EndPage" | "StartTime" | "EndTime" | "SheetIndex" => {
            valid_non_negative_int(value)
        }
        "FPS" => value
            .as_f64()
            .is_some_and(|number| number.is_finite() && number > 0.0 && number <= MAX_FPS),
        "MediaResolution" => valid_media_token(value),
        "VisibleCells" => valid_visible_cells(value),
        "ContentLayers" => value.as_array().is_some_and(|items| {
            items.len() <= MAX_CONTENT_LAYERS && items.iter().all(valid_media_token)
        }),
        _ => false,
    })
}

pub(super) fn extract_read_paths(call: &Value) -> Option<Vec<PathBuf>> {
    if call.get("name").and_then(Value::as_str) != Some("read_file")
        || call.get("kind").and_then(Value::as_str) != Some("read")
    {
        return None;
    }
    let raw_input = call.get("rawInput").filter(|value| value.is_object())?;
    if call.get("args").is_some_and(|args| args != raw_input) {
        return None;
    }
    let input = raw_input.as_object()?;
    let path = input.get("Path")?.as_str()?;
    for (key, value) in input {
        match key.as_str() {
            "Path" => {}
            "StartLine" | "EndLine" | "ByteOffset" => {
                if !valid_non_negative_int(value) {
                    return None;
                }
            }
            "AudioOptions" | "DocumentOptions" | "ImageOptions" | "SpreadsheetOptions"
            | "VideoOptions" => {
                if !valid_media_options(value) {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if let Some(locations) = call.get("locations") {
        let list = locations.as_array()?;
        if list.len() > MAX_LOCATIONS
            || list
                .iter()
                .any(|item| item.get("path").and_then(Value::as_str) != Some(path))
        {
            return None;
        }
    }
    valid_raw_path(path).then(|| vec![PathBuf::from(path)])
}

async fn load_roots_async(
    workspace: PathBuf,
    deadline: Option<Instant>,
    cancel: &mut watch::Receiver<Option<Instant>>,
) -> LoadOutcome {
    if cancel.borrow().is_some() || deadline.is_some_and(|end| Instant::now() >= end) {
        return LoadOutcome::Interrupted;
    }
    let limit = deadline.map_or(Instant::now() + ROOT_LOAD_TIMEOUT, |end| {
        (Instant::now() + ROOT_LOAD_TIMEOUT).min(end)
    });
    #[cfg(test)]
    let loader = TEST_ROOT_LOADER.try_with(Clone::clone).ok();
    let Some(receiver) = super::session::spawn_resolver_job(move || {
        #[cfg(test)]
        if let Some(loader) = loader {
            return loader(&workspace);
        }
        load_roots(&workspace)
    }) else {
        return LoadOutcome::Loaded(Vec::new());
    };
    let outcome = tokio::select! {
        biased;
        _ = cancel.wait_for(Option::is_some) => LoadOutcome::Interrupted,
        result = tokio::time::timeout_at(limit, receiver) => match result {
            Ok(Ok(roots)) => LoadOutcome::Loaded(roots),
            Ok(Err(_)) => LoadOutcome::Loaded(Vec::new()),
            Err(_) => {
                if deadline.is_some_and(|end| Instant::now() >= end) {
                    LoadOutcome::Interrupted
                } else {
                    LoadOutcome::Loaded(Vec::new())
                }
            }
        },
    };
    if cancel.borrow().is_some() || deadline.is_some_and(|end| Instant::now() >= end) {
        LoadOutcome::Interrupted
    } else {
        outcome
    }
}

async fn resolve_paths_async(
    paths: Vec<PathBuf>,
    deadline: Option<Instant>,
    cancel: &mut watch::Receiver<Option<Instant>>,
) -> ResolveOutcome {
    if cancel.borrow().is_some() || deadline.is_some_and(|end| Instant::now() >= end) {
        return ResolveOutcome::Interrupted;
    }
    let distinct: HashSet<PathBuf> = paths.into_iter().collect();
    let limit = deadline.map_or(Instant::now() + PATH_RESOLVE_TIMEOUT, |end| {
        (Instant::now() + PATH_RESOLVE_TIMEOUT).min(end)
    });
    let mut jobs = tokio::task::JoinSet::new();
    for path in distinct.iter().cloned() {
        let Some(mut receiver) =
            super::session::start_path_resolution(path.clone(), std::fs::canonicalize)
        else {
            return ResolveOutcome::Failed;
        };
        jobs.spawn(async move {
            let result = receiver
                .wait_for(Option::is_some)
                .await
                .ok()
                .and_then(|value| value.clone());
            (path, result)
        });
    }
    let mut resolved = HashMap::with_capacity(distinct.len());
    while !jobs.is_empty() {
        tokio::select! {
            biased;
            _ = cancel.wait_for(Option::is_some) => return ResolveOutcome::Interrupted,
            next = tokio::time::timeout_at(limit, jobs.join_next()) => match next {
                Ok(Some(Ok((path, Some(Ok(actual)))))) => {
                    resolved.insert(path, actual);
                }
                Ok(Some(_)) => return ResolveOutcome::Failed,
                Ok(None) => break,
                Err(_) => {
                    return if deadline.is_some_and(|end| Instant::now() >= end) {
                        ResolveOutcome::Interrupted
                    } else {
                        ResolveOutcome::Failed
                    };
                }
            },
        }
    }
    if cancel.borrow().is_some() || deadline.is_some_and(|end| Instant::now() >= end) {
        return ResolveOutcome::Interrupted;
    }
    if resolved.len() != distinct.len() {
        return ResolveOutcome::Failed;
    }
    ResolveOutcome::Resolved(resolved)
}

pub(super) async fn evaluate_review_read(
    call: &Value,
    workspace: &Path,
    roots_slot: &mut Option<Vec<PathBuf>>,
    deadline: Option<Instant>,
    cancel: &mut watch::Receiver<Option<Instant>>,
) -> ReadDecision {
    let Some(paths) = extract_read_paths(call) else {
        return ReadDecision::Reject;
    };
    let resolved = match resolve_paths_async(paths, deadline, cancel).await {
        ResolveOutcome::Interrupted => return ReadDecision::Interrupted,
        ResolveOutcome::Failed => return ReadDecision::Reject,
        ResolveOutcome::Resolved(resolved) => resolved,
    };
    if resolved
        .values()
        .all(|actual| actual.starts_with(workspace))
    {
        return ReadDecision::Allow;
    }
    if roots_slot.is_none() {
        match load_roots_async(workspace.to_path_buf(), deadline, cancel).await {
            LoadOutcome::Interrupted => return ReadDecision::Interrupted,
            LoadOutcome::Loaded(roots) => *roots_slot = Some(roots),
        }
    }
    let roots = roots_slot.as_deref().unwrap_or(&[]);
    if roots.is_empty() {
        return if cancel.borrow().is_some() || deadline.is_some_and(|end| Instant::now() >= end) {
            ReadDecision::Interrupted
        } else {
            ReadDecision::Reject
        };
    }
    if resolved.values().all(|actual| {
        actual.starts_with(workspace) || roots.iter().any(|root| actual.starts_with(root))
    }) {
        ReadDecision::Allow
    } else {
        ReadDecision::Reject
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    fn make_worktree(common: &Path, name: &str, worktree: &Path, relative: bool) {
        let entry = common.join("worktrees").join(name);
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::create_dir_all(worktree).unwrap();
        if relative {
            let rel_entry = relative_path(worktree, &entry);
            let rel_git = relative_path(&entry, &worktree.join(".git"));
            std::fs::write(
                worktree.join(".git"),
                format!("gitdir: {}\n", rel_entry.display()),
            )
            .unwrap();
            std::fs::write(entry.join("commondir"), "../..\n").unwrap();
            std::fs::write(entry.join("gitdir"), format!("{}\n", rel_git.display())).unwrap();
        } else {
            std::fs::write(
                worktree.join(".git"),
                format!("gitdir: {}\n", entry.display()),
            )
            .unwrap();
            std::fs::write(entry.join("commondir"), "../..\n").unwrap();
            std::fs::write(
                entry.join("gitdir"),
                format!("{}\n", worktree.join(".git").display()),
            )
            .unwrap();
        }
    }

    fn relative_path(from: &Path, to: &Path) -> PathBuf {
        let from_parts: Vec<_> = from.components().collect();
        let to_parts: Vec<_> = to.components().collect();
        let common = from_parts
            .iter()
            .zip(to_parts.iter())
            .take_while(|(a, b)| a == b)
            .count();
        let mut rel = PathBuf::new();
        for _ in common..from_parts.len() {
            rel.push("..");
        }
        for part in &to_parts[common..] {
            rel.push(part);
        }
        rel
    }

    #[test]
    fn loads_linked_worktrees_from_main_and_linked_and_relative_links() {
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let repo = home.join("repo");
        let common = repo.join(".git");
        std::fs::create_dir_all(common.join("worktrees")).unwrap();
        let wt_abs = home.join("wt-abs");
        let wt_rel = home.join("wt-rel");
        make_worktree(&common, "abs", &wt_abs, false);
        make_worktree(&common, "rel", &wt_rel, true);

        let mut from_main = load_roots_with_home(&repo, Some(&home));
        from_main.sort();
        assert_eq!(from_main, vec![wt_abs.clone(), wt_rel.clone()]);

        let from_linked = load_roots_with_home(&wt_abs, Some(&home));
        assert_eq!(from_linked, vec![wt_rel.clone()]);
        assert!(!from_linked.contains(&repo));
        assert!(!from_linked.contains(&wt_abs));

        let from_rel_linked = load_roots_with_home(&wt_rel, Some(&home));
        assert_eq!(from_rel_linked, vec![wt_abs]);
    }

    #[test]
    fn rejects_invalid_home_subfolder_and_missing_git() {
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let repo = home.join("repo");
        let common = repo.join(".git");
        let subdir = repo.join("sub");
        std::fs::create_dir_all(&subdir).unwrap();
        let wt = home.join("wt");
        make_worktree(&common, "wt", &wt, false);

        assert!(load_roots_with_home(&repo, None).is_empty());
        assert!(load_roots_with_home(&repo, Some(Path::new("relative/home"))).is_empty());
        assert!(load_roots_with_home(&repo, Some(&base.join("missing-home"))).is_empty());
        assert!(load_roots_with_home(&subdir, Some(&home)).is_empty());
        assert!(load_roots_with_home(&home.join("plain"), Some(&home)).is_empty());

        let symlink_repo = home.join("sym-repo");
        std::fs::create_dir_all(&symlink_repo).unwrap();
        symlink(&common, symlink_repo.join(".git")).unwrap();
        assert!(load_roots_with_home(&symlink_repo, Some(&home)).is_empty());
    }

    #[test]
    fn skips_home_and_ancestors_and_removed_and_foreign_and_symlink_entries() {
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let ancestor = base.join("users");
        let home = ancestor.join("owner");
        std::fs::create_dir_all(&home).unwrap();
        let repo = home.join("repo");
        let common = repo.join(".git");
        let ok_wt = home.join("ok-wt");
        let removed_wt = home.join("removed-wt");
        make_worktree(&common, "ok", &ok_wt, false);
        make_worktree(&common, "removed", &removed_wt, false);
        std::fs::remove_dir_all(&removed_wt).unwrap();
        make_worktree(&common, "home-root", &home, false);
        make_worktree(&common, "ancestor-root", &ancestor, false);

        let other_repo = home.join("other-repo");
        let other_wt = home.join("other-wt");
        make_worktree(&other_repo.join(".git"), "other", &other_wt, false);
        let foreign_entry = common.join("worktrees").join("foreign");
        std::fs::create_dir_all(&foreign_entry).unwrap();
        std::fs::write(foreign_entry.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            foreign_entry.join("gitdir"),
            format!("{}\n", other_wt.join(".git").display()),
        )
        .unwrap();

        let sym_target = home.join("sym-entry-target");
        let sym_wt = home.join("sym-wt");
        std::fs::create_dir_all(&sym_target).unwrap();
        std::fs::create_dir_all(&sym_wt).unwrap();
        std::fs::write(
            sym_target.join("commondir"),
            format!("{}\n", common.display()),
        )
        .unwrap();
        std::fs::write(
            sym_target.join("gitdir"),
            format!("{}\n", sym_wt.join(".git").display()),
        )
        .unwrap();
        std::fs::write(
            sym_wt.join(".git"),
            format!("gitdir: {}\n", sym_target.display()),
        )
        .unwrap();
        symlink(&sym_target, common.join("worktrees").join("sym-entry")).unwrap();

        let sym_dotgit_wt = home.join("sym-dotgit-wt");
        let sym_dotgit_real = home.join("real-git-file");
        let sym_dotgit_entry = common.join("worktrees").join("sym-dotgit");
        std::fs::create_dir_all(&sym_dotgit_wt).unwrap();
        std::fs::create_dir_all(&sym_dotgit_entry).unwrap();
        std::fs::write(
            &sym_dotgit_real,
            format!("gitdir: {}\n", sym_dotgit_entry.display()),
        )
        .unwrap();
        symlink(&sym_dotgit_real, sym_dotgit_wt.join(".git")).unwrap();
        std::fs::write(sym_dotgit_entry.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            sym_dotgit_entry.join("gitdir"),
            format!("{}\n", sym_dotgit_wt.join(".git").display()),
        )
        .unwrap();

        assert_eq!(
            worktree_root(&common, &sym_target, &repo, &home),
            Some(sym_wt)
        );
        assert_eq!(load_roots_with_home(&repo, Some(&home)), vec![ok_wt]);

        let sym_worktrees_repo = home.join("sym-wt-dir-repo");
        let sym_c = sym_worktrees_repo.join(".git");
        let real_wt_dir = home.join("real-wt-dir");
        let real_wt_entry = real_wt_dir.join("wt");
        let sym_wt2 = home.join("sym-wt2");
        std::fs::create_dir_all(&sym_c).unwrap();
        std::fs::create_dir_all(&real_wt_entry).unwrap();
        std::fs::create_dir_all(&sym_wt2).unwrap();
        std::fs::write(
            real_wt_entry.join("commondir"),
            format!("{}\n", sym_c.display()),
        )
        .unwrap();
        std::fs::write(
            real_wt_entry.join("gitdir"),
            format!("{}\n", sym_wt2.join(".git").display()),
        )
        .unwrap();
        std::fs::write(
            sym_wt2.join(".git"),
            format!("gitdir: {}\n", real_wt_entry.display()),
        )
        .unwrap();
        symlink(&real_wt_dir, sym_c.join("worktrees")).unwrap();
        assert_eq!(
            worktree_root(&sym_c, &real_wt_entry, &sym_worktrees_repo, &home),
            Some(sym_wt2)
        );
        assert!(load_roots_with_home(&sym_worktrees_repo, Some(&home)).is_empty());
    }

    #[test]
    fn rejects_hostile_linked_workspaces() {
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let repo = home.join("repo");
        let common = repo.join(".git");
        let wt1 = home.join("wt1");
        let wt2 = home.join("wt2");
        make_worktree(&common, "wt1", &wt1, false);
        make_worktree(&common, "wt2", &wt2, false);

        let outside_g = common.join("not-worktrees").join("evil");
        let evil_ws = home.join("evil-ws");
        std::fs::create_dir_all(&outside_g).unwrap();
        std::fs::create_dir_all(&evil_ws).unwrap();
        std::fs::write(outside_g.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            outside_g.join("gitdir"),
            format!("{}\n", evil_ws.join(".git").display()),
        )
        .unwrap();
        std::fs::write(
            evil_ws.join(".git"),
            format!("gitdir: {}\n", outside_g.display()),
        )
        .unwrap();
        assert!(load_roots_with_home(&evil_ws, Some(&home)).is_empty());

        let spoof_ws = home.join("spoof-ws");
        std::fs::create_dir_all(&spoof_ws).unwrap();
        std::fs::write(
            spoof_ws.join(".git"),
            format!(
                "gitdir: {}\n",
                common.join("worktrees").join("wt1").display()
            ),
        )
        .unwrap();
        assert!(load_roots_with_home(&spoof_ws, Some(&home)).is_empty());
    }

    #[test]
    fn enforces_64_entry_cap_4kib_limit_and_regular_file_check() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(temp.path()).unwrap();
        let home = base.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let repo = home.join("repo");
        let common = repo.join(".git");
        let ok_wt = home.join("wt-0");
        make_worktree(&common, "wt-0", &ok_wt, false);
        for i in 1..64 {
            std::fs::create_dir_all(common.join("worktrees").join(format!("e-{i}"))).unwrap();
        }
        assert_eq!(
            load_roots_with_home(&repo, Some(&home)),
            vec![ok_wt.clone()]
        );
        std::fs::create_dir_all(common.join("worktrees").join("e-64")).unwrap();
        assert!(load_roots_with_home(&repo, Some(&home)).is_empty());
        std::fs::remove_dir(common.join("worktrees").join("e-64")).unwrap();

        let fit_file = base.join("fit-4096");
        let over_file = base.join("over-4097");
        std::fs::write(&fit_file, format!("{}\n", "a".repeat(4095))).unwrap();
        std::fs::write(&over_file, format!("{}\n", "a".repeat(4096))).unwrap();
        assert_eq!(read_link_file(&fit_file).unwrap().len(), 4095);
        assert!(read_link_file(&over_file).is_none());

        let big_wt = home.join("big-wt");
        let big_entry = common.join("worktrees").join("e-1");
        std::fs::create_dir_all(&big_wt).unwrap();
        std::fs::write(
            big_entry.join("commondir"),
            format!("{}../..\n", "./".repeat(2048)),
        )
        .unwrap();
        std::fs::write(
            big_entry.join("gitdir"),
            format!("{}\n", big_wt.join(".git").display()),
        )
        .unwrap();
        std::fs::write(
            big_wt.join(".git"),
            format!("gitdir: {}\n", big_entry.display()),
        )
        .unwrap();
        assert!(read_link_file(&big_entry.join("commondir")).is_none());
        assert_eq!(
            load_roots_with_home(&repo, Some(&home)),
            vec![ok_wt.clone()]
        );

        let fifo_wt = home.join("fifo-wt");
        let fifo_entry = common.join("worktrees").join("e-2");
        std::fs::create_dir_all(&fifo_wt).unwrap();
        std::fs::write(fifo_entry.join("commondir"), "../..\r\n").unwrap();
        std::fs::write(
            fifo_entry.join("gitdir"),
            format!("{}\r\n", fifo_wt.join(".git").display()),
        )
        .unwrap();
        let fifo_path = fifo_wt.join(".git");
        let fifo_c = std::ffi::CString::new(fifo_path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
        let mut writer = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&fifo_path)
            .unwrap();
        writer
            .write_all(format!("gitdir: {}\n", fifo_entry.display()).as_bytes())
            .unwrap();
        assert_eq!(load_roots_with_home(&repo, Some(&home)), vec![ok_wt]);
        drop(writer);
    }

    #[test]
    fn raw_path_and_shape_checks_reject_hostile_inputs() {
        assert!(valid_raw_path("/a/b/.hidden/..dots"));
        for bad in [
            "",
            "relative/path",
            "https://example.com/a",
            "search query",
            "/",
            "//a/b",
            "/a//b",
            "/a/b/",
            "/a/./b",
            "/a/../b",
            "/.",
            "/..",
            &format!("/{}", "a".repeat(4096)),
        ] {
            assert!(!valid_raw_path(bad));
        }

        let read = |input: Value| json!({"name":"read_file","kind":"read","rawInput":input});
        let ok = json!({"name":"read_file","kind":"read","rawInput":{"Path":"/a/b","StartLine":0,"EndLine":9223372036854775807i64,"ByteOffset":3},"args":{"Path":"/a/b","StartLine":0,"EndLine":9223372036854775807i64,"ByteOffset":3},"locations":[{"path":"/a/b"}]});
        assert_eq!(extract_read_paths(&ok).unwrap().len(), 1);
        assert_eq!(
            extract_read_paths(&read(json!({"Path":"/a/b"})))
                .unwrap()
                .len(),
            1
        );

        for call in [
            json!({"name":"grep_search","kind":"read","rawInput":{"Path":"/a/b"}}),
            json!({"name":"read_file","kind":"search","rawInput":{"Path":"/a/b"}}),
            json!({"kind":"read","rawInput":{"Path":"/a/b"}}),
            json!({"name":"read_file","rawInput":{"Path":"/a/b"}}),
            read(json!({"path":"/a/b"})),
            read(json!({"Path":"/a/b","Query":"x"})),
            read(json!({"Path":7})),
            read(json!({"StartLine":1})),
            read(json!({"Path":"/a/b","StartLine":-1})),
            read(json!({"Path":"/a/b","StartLine":1.5})),
            read(json!({"Path":"/a/b","EndLine":9223372036854775808u64})),
            read(json!({"Path":"/a/b","ByteOffset":"1"})),
            json!({"name":"read_file","kind":"read","rawInput":["/a/b"]}),
            json!({"name":"read_file","kind":"read","rawInput":{"Path":"/a/b"},"args":{"Path":"/a/c"}}),
            json!({"name":"read_file","kind":"read","rawInput":{"Path":"/a/b"},"locations":(0..17).map(|i| json!({"path":format!("/a/{i}")})).collect::<Vec<_>>()}),
            json!({"name":"read_file","kind":"read","rawInput":{"Path":"/a/b"},"locations":[{}]}),
            json!({"name":"read_file","kind":"read","rawInput":{"Path":"/a/b"},"locations":[{"path":"/a/../b"}]}),
            json!({"name":"read_file","kind":"read","rawInput":{"Path":"/a/link"},"locations":[{"path":"/a/target"}]}),
            read(json!({"Path":"relative.txt"})),
        ] {
            assert!(extract_read_paths(&call).is_none(), "{call}");
        }
    }

    #[test]
    fn media_options_accept_documented_shapes_and_reject_hostile_values() {
        let read = |input: Value| {
            json!({
                "name": "read_file",
                "kind": "read",
                "rawInput": input,
                "args": input,
            })
        };
        let image = read(json!({
            "Path": "/a/photo.png",
            "ImageOptions": {"MediaResolution": "low"},
        }));
        assert_eq!(
            extract_read_paths(&image),
            Some(vec![PathBuf::from("/a/photo.png")])
        );

        let document = read(json!({
            "Path": "/a/spec.pdf",
            "DocumentOptions": {
                "StartPage": 1,
                "EndPage": 10,
                "MediaResolution": "medium",
                "ContentLayers": ["page_image", "page_text"],
            },
        }));
        assert_eq!(
            extract_read_paths(&document),
            Some(vec![PathBuf::from("/a/spec.pdf")])
        );

        let sheet = read(json!({
            "Path": "/a/sheet.xlsx",
            "SpreadsheetOptions": {
                "SheetIndex": 1,
                "VisibleCells": "$A$1:$D$10",
            },
        }));
        assert_eq!(
            extract_read_paths(&sheet),
            Some(vec![PathBuf::from("/a/sheet.xlsx")])
        );

        let single_cell = read(json!({
            "Path": "/a/sheet.xlsx",
            "SpreadsheetOptions": {"VisibleCells": "A1"},
        }));
        assert_eq!(
            extract_read_paths(&single_cell),
            Some(vec![PathBuf::from("/a/sheet.xlsx")])
        );

        let audio = read(json!({
            "Path": "/a/clip.mp3",
            "AudioOptions": {"StartTime": 0, "EndTime": 5_000},
        }));
        assert_eq!(
            extract_read_paths(&audio),
            Some(vec![PathBuf::from("/a/clip.mp3")])
        );

        let video = read(json!({
            "Path": "/a/clip.mp4",
            "VideoOptions": {
                "StartTime": 0,
                "EndTime": 60_000,
                "FPS": 0.2,
                "MediaResolution": "low",
                "ContentLayers": ["frames"],
            },
        }));
        assert_eq!(
            extract_read_paths(&video),
            Some(vec![PathBuf::from("/a/clip.mp4")])
        );

        let long_token = "a".repeat(65);
        for input in [
            json!({"Path": "/a/photo.png", "ImageOptions": {"Path": "/etc/hosts"}}),
            json!({"Path": "/a/photo.png", "ImageOptions": "low"}),
            json!({"Path": "/a/spec.pdf", "DocumentOptions": {"StartPage": -1}}),
            json!({"Path": "/a/photo.png", "ImageOptions": {"MediaResolution": ""}}),
            json!({"Path": "/a/photo.png", "ImageOptions": {"MediaResolution": long_token}}),
            json!({"Path": "/a/photo.png", "ImageOptions": {"MediaResolution": "low-res"}}),
            json!({"Path": "/a/sheet.xlsx", "SpreadsheetOptions": {"VisibleCells": "Sheet1!A1:D10"}}),
            json!({"Path": "/a/sheet.xlsx", "SpreadsheetOptions": {"VisibleCells": "[other.xlsx]Sheet1!A1"}}),
            json!({"Path": "/a/sheet.xlsx", "SpreadsheetOptions": {"VisibleCells": "A1:B2:C3"}}),
            json!({"Path": "/a/sheet.xlsx", "SpreadsheetOptions": {"VisibleCells": long_token}}),
            json!({"Path": "/a/clip.mp4", "VideoOptions": {"FPS": 0}}),
            json!({"Path": "/a/clip.mp4", "VideoOptions": {"FPS": 241}}),
            json!({"Path": "/a/spec.pdf", "DocumentOptions": {"ContentLayers": ["a", "b", "c", "d", "e", "f", "g", "h", "i"]}}),
            json!({"Path": "/a/spec.pdf", "DocumentOptions": {"ContentLayers": ["page-image"]}}),
        ] {
            assert!(
                extract_read_paths(&read(input.clone())).is_none(),
                "{input}"
            );
        }
    }
}
