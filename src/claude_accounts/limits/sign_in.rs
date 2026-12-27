use super::*;
#[cfg(test)]
use std::path::Path;

pub(super) fn since_sign_in(
    mut profiles: BTreeMap<String, Limits>,
    seen: &BTreeMap<String, [u64; 2]>,
    signed_in: &BTreeMap<String, u64>,
) -> BTreeMap<String, Limits> {
    profiles.retain(|name, limits| {
        let Some(&at) = signed_in.get(name) else {
            return true;
        };
        let seen = seen.get(name).copied();
        let [five_hour, seven_day] = seen.unwrap_or([limits.observed_at; 2]);
        limits.five_hour = limits.five_hour.filter(|_| five_hour > at);
        limits.seven_day = limits.seven_day.filter(|_| seven_day > at);
        limits.five_hour.is_some() || limits.seven_day.is_some()
    });
    profiles
}

pub(super) fn merge_signed_in(
    into: &mut BTreeMap<String, u64>,
    from: impl IntoIterator<Item = (String, u64)>,
    now: u64,
) {
    for (name, at) in from {
        if !crate::claude_accounts::valid_profile_tag(&name) || at > now {
            continue;
        }
        let current = into.entry(name).or_insert(at);
        *current = (*current).max(at);
    }
    while into.len() > MAX_PROFILES {
        let Some(oldest) = into
            .iter()
            .min_by_key(|(_, at)| **at)
            .map(|(name, _)| name.clone())
        else {
            break;
        };
        into.remove(&oldest);
    }
}

pub(super) fn decode_signed_in(bytes: &[u8], now: u64) -> BTreeMap<String, u64> {
    let mut signed_in = BTreeMap::new();
    if let Ok(document) = serde_json::from_slice::<DocumentRead>(bytes)
        && let Some(map) = document.signed_in.as_object()
    {
        merge_signed_in(
            &mut signed_in,
            map.iter()
                .filter_map(|(name, value)| Some((name.clone(), value.as_u64()?))),
            now,
        );
    }
    signed_in
}

#[cfg(test)]
pub(in crate::claude_accounts) fn read_signed_in(
    state_dir: &Path,
    now: u64,
) -> BTreeMap<String, u64> {
    read_file(state_dir)
        .map(|bytes| decode_signed_in(&bytes, now))
        .unwrap_or_default()
}

pub(crate) fn record_sign_in(name: &str) {
    let current = now();
    if let Err(error) = write_in(
        &crate::paths::state_dir(),
        BTreeMap::new(),
        &BTreeMap::new(),
        BTreeMap::new(),
        BTreeMap::from([(name.to_owned(), current)]),
        current,
    ) {
        warn_not_saved(&error);
    }
}
