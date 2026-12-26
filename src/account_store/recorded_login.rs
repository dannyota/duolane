use ring::digest::{Context, SHA256};

pub struct Confirmed {
    pub(crate) identity: String,
    pub(crate) login: String,
}

impl Confirmed {
    pub fn from_args(identity: Option<String>, login: Option<String>) -> Option<Self> {
        identity.map(|identity| Self {
            identity,
            login: login.unwrap_or_default(),
        })
    }
}

pub(crate) enum RecordedLogin<'a> {
    Unchecked,
    Unreadable,
    Absent,
    Present(&'a [Option<&'a str>]),
}

impl RecordedLogin<'_> {
    pub(crate) fn digest(&self) -> String {
        let claims = match self {
            Self::Unchecked => return "unchecked".into(),
            Self::Unreadable => return "unreadable".into(),
            Self::Absent => return "absent".into(),
            Self::Present(claims) => *claims,
        };
        let mut context = Context::new(&SHA256);
        context.update(b"duolane:recorded-login\0");
        for claim in claims {
            context.update(&[u8::from(claim.is_some())]);
            let bytes = claim.unwrap_or_default().as_bytes();
            context.update(&(bytes.len() as u64).to_be_bytes());
            context.update(bytes);
        }
        let digest = context.finish();
        digest
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::RecordedLogin::{Absent, Present, Unchecked, Unreadable};

    #[test]
    fn every_recorded_login_has_its_own_digest() {
        let values = [
            Unchecked,
            Unreadable,
            Absent,
            Present(&[]),
            Present(&[None, None]),
            Present(&[Some(""), None]),
            Present(&[Some("one"), None]),
            Present(&[None, Some("one")]),
            Present(&[Some("on"), Some("e")]),
            Present(&[Some("one"), Some("a@x.test")]),
        ];
        let digests: std::collections::HashSet<String> =
            values.iter().map(|value| value.digest()).collect();
        assert!(digests.len() == values.len());
        assert!(digests.iter().all(|digest| !digest.contains("one")));
        assert!(Present(&[Some("one")]).digest() == Present(&[Some("one")]).digest());
    }
}
