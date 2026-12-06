use anyhow::{Result, bail};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Limits {
    pub default: u64,
    pub max: u64,
}

impl Limits {
    pub fn parse(
        default: Option<u64>,
        max: Option<u64>,
        env: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Result<Self> {
        fn value(
            flag: Option<u64>,
            name: &str,
            fallback: u64,
            env: &impl Fn(&str) -> Option<std::ffi::OsString>,
        ) -> Result<u64> {
            let value = match flag {
                Some(n) => n,
                None => match env(name) {
                    Some(raw) => raw
                        .to_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        .ok_or_else(|| {
                            anyhow::anyhow!("{name} must be an integer from 0 to 86400")
                        })?,
                    None => fallback,
                },
            };
            if value > 86400 {
                bail!("{name} must be an integer from 0 to 86400");
            }
            Ok(value)
        }
        let max = value(max, "DUOLANE_AGY_MAX_TURN_TIMEOUT_SECS", 0, &env)?;
        let limits = Self {
            default: value(default, "DUOLANE_AGY_TURN_TIMEOUT_SECS", max, &env)?,
            max,
        };
        if limits.max != 0 && (limits.default == 0 || limits.default > limits.max) {
            bail!("turn timeout exceeds ceiling of {} seconds", limits.max);
        }
        Ok(limits)
    }

    pub fn timeout(self, requested: Option<u64>) -> Result<Option<Duration>> {
        let value = requested.unwrap_or(self.default);
        if self.max != 0 && (value == 0 || value > self.max) {
            bail!("turn timeout exceeds ceiling of {} seconds", self.max);
        }
        if value == 0 {
            return Ok(None);
        }
        let duration = Duration::from_secs(value);
        if std::time::Instant::now().checked_add(duration).is_none() {
            bail!("turn timeout is too large");
        }
        Ok(Some(duration))
    }
}

pub(super) fn is_ceiling_error(message: &str) -> bool {
    let Some(number) = message
        .strip_prefix("turn timeout exceeds ceiling of ")
        .and_then(|s| s.strip_suffix(" seconds"))
    else {
        return false;
    };
    number.len() <= 5
        && number
            .parse::<u64>()
            .ok()
            .is_some_and(|n| (1..=86400).contains(&n) && n.to_string() == number)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unconfigured_turn_has_no_limit() {
        let limits = Limits::parse(None, None, |_| None).unwrap();
        assert_eq!(limits.timeout(None).unwrap(), None);
        assert_eq!(
            limits.timeout(Some(2000)).unwrap(),
            Some(Duration::from_secs(2000))
        );
        assert_eq!(Limits::default().timeout(None).unwrap(), None);
    }

    #[test]
    fn ceiling_alone_becomes_implicit_timeout() {
        let limits = Limits::parse(None, Some(40), |_| None).unwrap();
        assert_eq!(limits.timeout(None).unwrap(), Some(Duration::from_secs(40)));
        assert!(limits.timeout(Some(0)).is_err());
        assert!(limits.timeout(Some(41)).is_err());
        assert_eq!(
            limits.timeout(Some(10)).unwrap(),
            Some(Duration::from_secs(10))
        );
        let env = |name: &str| (name == "DUOLANE_AGY_MAX_TURN_TIMEOUT_SECS").then(|| "30".into());
        assert_eq!(
            Limits::parse(None, None, env)
                .unwrap()
                .timeout(None)
                .unwrap(),
            Some(Duration::from_secs(30))
        );
    }

    #[test]
    fn default_applies() {
        assert_eq!(
            Limits {
                default: 42,
                max: 100
            }
            .timeout(None)
            .unwrap(),
            Some(Duration::from_secs(42))
        );
    }
    #[test]
    fn refusal_names_ceiling() {
        assert!(
            Limits {
                default: 1,
                max: 23
            }
            .timeout(Some(24))
            .unwrap_err()
            .to_string()
            .contains("23")
        );
    }
    #[test]
    fn zero_refused_with_ceiling() {
        assert!(
            Limits {
                default: 1,
                max: 40
            }
            .timeout(Some(0))
            .is_err()
        );
    }
    #[test]
    fn zero_accepted_without_ceiling() {
        assert_eq!(
            Limits { default: 1, max: 0 }.timeout(Some(0)).unwrap(),
            None
        );
    }
    #[test]
    fn parses_flags_and_environment() {
        let env = |name: &str| match name {
            "DUOLANE_AGY_TURN_TIMEOUT_SECS" => Some("20".into()),
            "DUOLANE_AGY_MAX_TURN_TIMEOUT_SECS" => Some("40".into()),
            _ => None,
        };
        assert_eq!(
            Limits::parse(None, None, env).unwrap(),
            Limits {
                default: 20,
                max: 40
            }
        );
        assert_eq!(
            Limits::parse(Some(30), Some(50), env).unwrap(),
            Limits {
                default: 30,
                max: 50
            }
        );
        assert!(Limits::parse(None, None, |_| Some("bad".into())).is_err());
        assert!(Limits::parse(Some(86401), None, |_| None).is_err());
        assert!(Limits::parse(Some(50), Some(40), |_| None).is_err());
        assert!(Limits::parse(Some(0), Some(40), |_| None).is_err());
    }
}
