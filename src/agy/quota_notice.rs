use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::agy) enum Window {
    FiveHour,
    Weekly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::agy) struct Candidate {
    pub(in crate::agy) countdown: Duration,
    pub(in crate::agy) window: Option<Window>,
    pub(in crate::agy) third_party: bool,
}

pub(in crate::agy) fn parse(text: &str) -> Option<Candidate> {
    let line = text
        .lines()
        .rev()
        .map(|line| line.trim_matches([' ', '\t', '\r']))
        .find(|line| !line.is_empty())?;
    let line = line.strip_prefix('⚠')?;
    let line = line.strip_prefix('\u{fe0f}').unwrap_or(line);
    let lower = line.to_ascii_lowercase();
    let (description, countdown) = lower.rsplit_once("resets in ")?;
    if description
        .chars()
        .last()
        .is_some_and(|c| c.is_ascii_alphanumeric())
    {
        return None;
    }
    let mut clause = description;
    for sentence in description.split_inclusive(['.', '!', '?']) {
        let words: Vec<_> = sentence
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .filter(|word| !word.is_empty())
            .collect();
        if (0..words.len())
            .any(|index| words[index] == "quota" || words[index..].starts_with(&["usage", "limit"]))
        {
            break;
        }
        clause = clause.strip_prefix(sentence)?;
    }
    let words: Vec<_> = clause
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .filter(|word| !word.is_empty())
        .collect();
    let quota = (0..words.len()).find(|&index| {
        words[index] == "quota" || words[index..].starts_with(&["usage", "limit"])
    })?;
    let limit_end = quota
        + 1
        + words[quota + 1..]
            .iter()
            .position(|word| *word == "reached" || *word == "exhausted")?;
    let words = &words[..limit_end];
    let countdown = countdown.strip_suffix('.').unwrap_or(countdown);
    let mut seconds = 0u64;
    let mut number = None::<u64>;
    let mut last = 0;
    for byte in countdown.bytes() {
        if byte.is_ascii_digit() {
            number = Some(
                number
                    .unwrap_or(0)
                    .checked_mul(10)?
                    .checked_add(u64::from(byte - b'0'))?,
            );
        } else {
            let (order, multiplier) = match byte {
                b'h' => (1, 3600),
                b'm' => (2, 60),
                b's' => (3, 1),
                _ => return None,
            };
            if order <= last {
                return None;
            }
            seconds = seconds.checked_add(number.take()?.checked_mul(multiplier)?)?;
            last = order;
        }
    }
    if last == 0 || number.is_some() {
        return None;
    }
    Some(Candidate {
        countdown: Duration::from_secs(seconds),
        window: if words.contains(&"5-hour") {
            Some(Window::FiveHour)
        } else if words.contains(&"weekly") {
            Some(Window::Weekly)
        } else {
            None
        },
        third_party: words.contains(&"third-party"),
    })
}

#[derive(Default)]
pub(super) struct Tail {
    text: String,
    truncated: bool,
}

impl Tail {
    pub(super) fn push(&mut self, text: &str) {
        if text.len() >= 1024 {
            let mut start = text.len() - 1024;
            while !text.is_char_boundary(start) {
                start += 1;
            }
            let incomplete = if start > 0 {
                text.as_bytes()[start - 1] != b'\n'
            } else if self.text.is_empty() {
                self.truncated
            } else {
                !self.text.ends_with('\n')
            };
            self.text.clear();
            self.text.push_str(&text[start..]);
            self.truncated = incomplete;
            return;
        }
        self.text.push_str(text);
        if self.text.len() > 1024 {
            let mut start = self.text.len() - 1024;
            while !self.text.is_char_boundary(start) {
                start += 1;
            }
            self.truncated = self.text.as_bytes()[start - 1] != b'\n';
            self.text.drain(..start);
        }
    }

    pub(super) fn candidate(&self) -> Option<Candidate> {
        let text = if self.truncated {
            self.text.split_once('\n')?.1
        } else {
            &self.text
        };
        parse(text)
    }
}
