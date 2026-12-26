#[cfg(unix)]
pub(crate) mod access_hint;
#[cfg(unix)]
pub(crate) mod identity;
#[cfg(unix)]
pub(crate) mod process;
pub(crate) mod recorded_login;
#[cfg(unix)]
pub(crate) mod signals;
#[cfg(unix)]
pub(crate) mod store;
#[cfg(unix)]
pub(crate) mod tree;

pub(crate) const HANDOFF: &str = "DUOLANE_HANDOFF";
const FIELD_CHARS: usize = 64;

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name != "default"
        && name
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

pub(crate) fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200b}'..='\u{200f}'
                        | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{feff}'
                )
        })
        .take(FIELD_CHARS)
        .collect()
}
