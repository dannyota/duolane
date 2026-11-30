const ALPHABET: &[u8] = b"ACDEFHJKMNPRTUVWXY3479";

pub(super) fn valid(ch: char) -> bool {
    ch.is_ascii() && ALPHABET.contains(&(ch.to_ascii_uppercase() as u8))
}

pub(super) struct ApprovalCode(String);

impl ApprovalCode {
    pub(super) fn new() -> Self {
        let mut code = String::with_capacity(4);
        let limit = 256 / ALPHABET.len() * ALPHABET.len();
        while code.len() < 4 {
            let random = uuid::Uuid::new_v4();
            for &byte in random
                .as_bytes()
                .iter()
                .take(6)
                .chain(random.as_bytes().iter().skip(9))
            {
                if usize::from(byte) < limit {
                    code.push(char::from(ALPHABET[usize::from(byte) % ALPHABET.len()]));
                    if code.len() == 4 {
                        break;
                    }
                }
            }
        }
        Self(code)
    }

    pub(super) fn matches(&self, typed: &str) -> bool {
        self.0.eq_ignore_ascii_case(typed)
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_codes_use_the_complete_alphabet() {
        let mut seen = [false; 256];
        for _ in 0..4096 {
            let code = ApprovalCode::new();
            assert_eq!(code.as_str().len(), 4);
            for byte in code.as_str().bytes() {
                assert!(ALPHABET.contains(&byte));
                seen[usize::from(byte)] = true;
            }
            assert!(code.matches(&code.as_str().to_ascii_lowercase()));
            assert!(!code.matches("!!!!"));
        }
        assert!(ALPHABET.iter().all(|&byte| seen[usize::from(byte)]));
    }
}
