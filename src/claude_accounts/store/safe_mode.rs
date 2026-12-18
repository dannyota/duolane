use rustix::fs::{self, RawMode};

#[derive(Clone, Copy)]
pub(crate) enum Kind {
    Directory { ancestor: bool },
    RegularFile,
}

pub(crate) fn mode_is_safe(
    kind: Kind,
    st_uid: u32,
    st_gid: u32,
    st_mode: RawMode,
    uid: u32,
    gid: u32,
) -> bool {
    let sticky_ancestor = matches!(kind, Kind::Directory { ancestor: true })
        && st_mode & 0o1000 != 0
        && (st_uid == 0 || st_uid == uid);
    let write_ok = sticky_ancestor
        || (st_mode & 0o002 == 0
            && (st_mode & 0o020 == 0 || (st_uid == uid && st_uid != 0 && st_gid == gid)));
    let special_ok = match kind {
        Kind::Directory { .. } => true,
        Kind::RegularFile => st_mode & 0o7000 == 0,
    };
    write_ok && special_ok
}

pub(crate) fn stat_is_safe(stat: &fs::Stat, kind: Kind) -> bool {
    mode_is_safe(
        kind,
        stat.st_uid,
        stat.st_gid,
        stat.st_mode,
        rustix::process::getuid().as_raw(),
        rustix::process::getgid().as_raw(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const UID: u32 = 1000;
    const GID: u32 = 1000;
    const DIR: Kind = Kind::Directory { ancestor: false };
    const ANCESTOR: Kind = Kind::Directory { ancestor: true };

    fn safe(kind: Kind, st_uid: u32, st_gid: u32, mode: RawMode) -> bool {
        mode_is_safe(kind, st_uid, st_gid, mode, UID, GID)
    }

    #[test]
    fn group_write_needs_own_user_and_own_group() {
        assert!(safe(DIR, UID, GID, 0o040775));
        assert!(safe(Kind::RegularFile, UID, GID, 0o100664));
        assert!(!safe(DIR, UID, 4242, 0o040775));
        assert!(!safe(Kind::RegularFile, UID, 4242, 0o100664));
        assert!(!safe(DIR, 0, 0, 0o040775));
        assert!(!mode_is_safe(DIR, 0, 0, 0o040775, 0, 0));
        assert!(safe(DIR, UID, GID, 0o040755));
        assert!(safe(Kind::RegularFile, UID, 4242, 0o100644));
    }

    #[test]
    fn other_write_is_never_safe() {
        assert!(!safe(DIR, UID, GID, 0o040757));
        assert!(!safe(Kind::RegularFile, UID, GID, 0o100646));
        assert!(!safe(ANCESTOR, UID, GID, 0o040757));
    }

    #[test]
    fn sticky_ancestor_owned_by_root_or_user_allows_any_write() {
        assert!(safe(ANCESTOR, 0, 0, 0o041777));
        assert!(safe(ANCESTOR, UID, 4242, 0o041777));
        assert!(!safe(DIR, 0, 0, 0o041777));
        assert!(!safe(ANCESTOR, 4242, 4242, 0o041777));
        assert!(!safe(ANCESTOR, 0, 0, 0o040777));
        assert!(!safe(ANCESTOR, 0, GID, 0o040775));
        assert!(safe(ANCESTOR, UID, GID, 0o040775));
    }

    #[test]
    fn special_bits_matter_for_files_only() {
        assert!(!safe(Kind::RegularFile, UID, GID, 0o104644));
        assert!(!safe(Kind::RegularFile, UID, GID, 0o102644));
        assert!(!safe(Kind::RegularFile, UID, GID, 0o101644));
        assert!(safe(DIR, UID, GID, 0o042775));
        assert!(safe(DIR, UID, GID, 0o044755));
    }
}
