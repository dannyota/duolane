use super::live_usage::{LiveClaudeUsage, LiveFailure, LiveWindow};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const URL: &str = "https://api.anthropic.com/api/oauth/usage";
const LIMIT: usize = 64 * 1024;
const LONGEST_SHORT_REFUSAL: Duration = Duration::from_secs(5);
const SHORTEST_WAIT: Duration = Duration::from_secs(1);

struct UsageDns(hickory_resolver::TokioResolver);

impl reqwest::dns::Resolve for UsageDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let resolver = self.0.clone();
        Box::pin(async move {
            let lookup = resolver.lookup_ip(name.as_str()).await?;
            let addresses: Vec<_> = lookup
                .iter()
                .map(|ip| std::net::SocketAddr::new(ip, 0))
                .collect();
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum HttpUsage {
    Usage(LiveClaudeUsage),
    Unauthorized,
    Fallback,
}

#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum ResponseKey {
    FiveHour,
    SevenDay,
    Error,
    Type,
    #[serde(other)]
    Other,
}

struct Response<'a> {
    five_hour: Option<&'a RawValue>,
    seven_day: Option<&'a RawValue>,
    has_error: bool,
    is_type_error: bool,
}

impl<'de> Deserialize<'de> for Response<'de> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ResponseVisitor;

        impl<'de> serde::de::Visitor<'de> for ResponseVisitor {
            type Value = Response<'de>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut five_hour = None;
                let mut seven_day = None;
                let mut has_error = false;
                let mut type_seen = false;
                let mut is_type_error = false;
                while let Some(key) = map.next_key::<ResponseKey>()? {
                    match key {
                        ResponseKey::FiveHour => {
                            if five_hour.is_some() {
                                return Err(serde::de::Error::duplicate_field("five_hour"));
                            }
                            five_hour = Some(map.next_value::<&'de RawValue>()?);
                        }
                        ResponseKey::SevenDay => {
                            if seven_day.is_some() {
                                return Err(serde::de::Error::duplicate_field("seven_day"));
                            }
                            seven_day = Some(map.next_value::<&'de RawValue>()?);
                        }
                        ResponseKey::Error => {
                            if has_error {
                                return Err(serde::de::Error::duplicate_field("error"));
                            }
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                            has_error = true;
                        }
                        ResponseKey::Type => {
                            if type_seen {
                                return Err(serde::de::Error::duplicate_field("type"));
                            }
                            let raw = map.next_value::<&'de RawValue>()?;
                            type_seen = true;
                            is_type_error =
                                serde_json::from_str::<String>(raw.get()).ok().as_deref()
                                    == Some("error");
                        }
                        ResponseKey::Other => {
                            let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                Ok(Response {
                    five_hour,
                    seven_day,
                    has_error,
                    is_type_error,
                })
            }
        }

        deserializer.deserialize_map(ResponseVisitor)
    }
}

#[derive(Deserialize)]
struct Window<'a> {
    #[serde(borrow)]
    utilization: Option<&'a RawValue>,
    #[serde(borrow, default, deserialize_with = "raw_field")]
    resets_at: Option<&'a RawValue>,
}

fn raw_field<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<&'de RawValue>, D::Error> {
    <&RawValue>::deserialize(deserializer).map(Some)
}

fn window(
    raw: Option<&RawValue>,
    observed: Timestamp,
    seconds: i64,
) -> Result<Option<LiveWindow>, LiveFailure> {
    let Some(raw) = raw else { return Ok(None) };
    if !raw.get().trim_start().starts_with('{') {
        return Ok(None);
    }
    let value: Window<'_> =
        serde_json::from_str(raw.get()).map_err(|_| LiveFailure::NotAvailable)?;
    let Some(used) = value
        .utilization
        .and_then(|v| serde_json::from_str::<f64>(v.get()).ok())
        .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
    else {
        return Ok(None);
    };
    let Some(reset) = value.resets_at else {
        return Ok(None);
    };
    let resets_at = if reset.get() == "null" {
        if used != 0.0 && used != 100.0 {
            return Ok(None);
        }
        None
    } else {
        let Some(reset) = serde_json::from_str::<String>(reset.get())
            .ok()
            .and_then(|s| {
                time::OffsetDateTime::parse(&s, &time::format_description::well_known::Rfc3339).ok()
            })
            .and_then(|t| Timestamp::from_nanosecond(t.unix_timestamp_nanos()).ok())
        else {
            return Ok(None);
        };
        let Some(end) = observed
            .checked_add(jiff::SignedDuration::from_secs(seconds))
            .ok()
        else {
            return Ok(None);
        };
        let observed_secs = u64::try_from(observed.as_second()).unwrap_or(0);
        if super::roster::timestamp_reset_passed(reset, observed_secs) || reset > end {
            return Ok(None);
        }
        Some(reset)
    };
    Ok(Some(LiveWindow {
        used_percent: used.floor() as u8,
        resets_at,
    }))
}

fn is_null(raw: Option<&RawValue>) -> bool {
    raw.is_some_and(|value| value.get() == "null")
}

fn parse_usage(bytes: &[u8], observed: Timestamp) -> Result<HttpUsage, LiveFailure> {
    let response: Response<'_> =
        serde_json::from_slice(bytes).map_err(|_| LiveFailure::NotAvailable)?;
    let five_hour = window(response.five_hour, observed, 5 * 3600)?;
    let seven_day = window(response.seven_day, observed, 7 * 24 * 3600)?;
    if five_hour.is_some() || seven_day.is_some() {
        return Ok(HttpUsage::Usage(LiveClaudeUsage {
            observed,
            five_hour,
            seven_day,
        }));
    }
    if response.has_error || response.is_type_error {
        return Err(LiveFailure::NotAvailable);
    }
    let five_null = is_null(response.five_hour);
    let seven_null = is_null(response.seven_day);
    if five_null && seven_null {
        return Ok(HttpUsage::Usage(LiveClaudeUsage {
            observed,
            five_hour: None,
            seven_day: None,
        }));
    }
    if (response.five_hour.is_none() || five_null) && (response.seven_day.is_none() || seven_null) {
        return Ok(HttpUsage::Fallback);
    }
    Err(LiveFailure::NotAvailable)
}

fn rejected_usage(
    headers: &reqwest::header::HeaderMap,
    observed: Timestamp,
) -> Result<LiveClaudeUsage, LiveFailure> {
    fn header<'a>(
        headers: &'a reqwest::header::HeaderMap,
        name: &str,
    ) -> Result<Option<&'a str>, LiveFailure> {
        let mut values = headers.get_all(name).iter();
        let Some(value) = values.next() else {
            return Ok(None);
        };
        if values.next().is_some() {
            return Err(LiveFailure::NotAvailable);
        }
        Ok(Some(value.to_str().map_err(|_| LiveFailure::NotAvailable)?))
    }
    let status = header(headers, "anthropic-ratelimit-unified-status")?;
    let claim = header(headers, "anthropic-ratelimit-unified-representative-claim")?;
    let window = |period: &str,
                  kind: &str,
                  seconds: i64|
     -> Result<Option<LiveWindow>, LiveFailure> {
        let specific = header(
            headers,
            &format!("anthropic-ratelimit-unified-{period}-status"),
        )?;
        if specific.is_some_and(|value| value != "rejected")
            && status == Some("rejected")
            && claim == Some(kind)
        {
            return Err(LiveFailure::NotAvailable);
        }
        let rejected =
            specific == Some("rejected") || status == Some("rejected") && claim == Some(kind);
        if !rejected {
            return Ok(None);
        }
        let specific_reset = header(
            headers,
            &format!("anthropic-ratelimit-unified-{period}-reset"),
        )?;
        let general_reset = if status == Some("rejected") && claim == Some(kind) {
            header(headers, "anthropic-ratelimit-unified-reset")?
        } else {
            None
        };
        if specific_reset.is_some() && general_reset.is_some() && specific_reset != general_reset {
            return Err(LiveFailure::NotAvailable);
        }
        let reset = specific_reset
            .or(general_reset)
            .map(|value| {
                let seconds_since_epoch = value
                    .parse::<i64>()
                    .map_err(|_| LiveFailure::NotAvailable)?;
                let reset = Timestamp::from_second(seconds_since_epoch)
                    .map_err(|_| LiveFailure::NotAvailable)?;
                let end = observed
                    .checked_add(jiff::SignedDuration::from_secs(seconds))
                    .map_err(|_| LiveFailure::NotAvailable)?;
                let observed_secs = u64::try_from(observed.as_second()).unwrap_or(0);
                if super::roster::timestamp_reset_passed(reset, observed_secs) || reset > end {
                    return Err(LiveFailure::NotAvailable);
                }
                Ok(reset)
            })
            .transpose()?;
        Ok(Some(LiveWindow {
            used_percent: 100,
            resets_at: reset,
        }))
    };
    let five_hour = window("5h", "five_hour", 18_000)?;
    let seven_day = window("7d", "seven_day", 604_800)?;
    if five_hour.is_none() && seven_day.is_none() {
        return Err(LiveFailure::CheckThrottled(retry_after(headers)));
    }
    Ok(LiveClaudeUsage {
        observed,
        five_hour,
        seven_day,
    })
}

enum RetryAfter {
    Absent,
    Unusable,
    After(Duration),
}

fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> RetryAfter {
    let mut values = headers.get_all(reqwest::header::RETRY_AFTER).iter();
    let Some(value) = values.next() else {
        return RetryAfter::Absent;
    };
    if values.next().is_some() {
        return RetryAfter::Unusable;
    }
    value
        .to_str()
        .ok()
        .filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|text| text.parse::<u64>().ok())
        .map_or(RetryAfter::Unusable, |seconds| {
            RetryAfter::After(Duration::from_secs(seconds))
        })
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    match parse_retry_after(headers) {
        RetryAfter::After(wait) => Some(wait.min(Duration::from_secs(3600))),
        RetryAfter::Absent | RetryAfter::Unusable => None,
    }
}

fn short_refusal_wait(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    match parse_retry_after(headers) {
        RetryAfter::Absent => Some(SHORTEST_WAIT),
        RetryAfter::After(wait) if wait <= LONGEST_SHORT_REFUSAL => Some(wait.max(SHORTEST_WAIT)),
        RetryAfter::After(_) | RetryAfter::Unusable => None,
    }
}

pub(super) fn fetch_usage(token: &str, cancel: &AtomicBool) -> Result<HttpUsage, LiveFailure> {
    fetch_at(token, cancel, URL, Duration::from_secs(10))
}

fn fetch_at(
    token: &str,
    cancel: &AtomicBool,
    url: &str,
    timeout: Duration,
) -> Result<HttpUsage, LiveFailure> {
    fetch_at_inner(
        token,
        cancel,
        url,
        timeout,
        None,
        #[cfg(test)]
        None,
    )
}

fn fetch_at_inner(
    token: &str,
    cancel: &AtomicBool,
    url: &str,
    timeout: Duration,
    resolver: Option<Arc<dyn reqwest::dns::Resolve>>,
    #[cfg(test)] clock: Option<tokio::sync::oneshot::Receiver<Duration>>,
) -> Result<HttpUsage, LiveFailure> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| LiveFailure::NotAvailable)?;
    runtime.block_on(async {
        #[cfg(test)]
        let clock_guard = match clock {
            Some(clock) => Some(tests::hold_clock(clock).await),
            None => None,
        };
        let result = match resolver {
            Some(resolver) => {
                fetch_async_with_resolver(token, cancel, url, timeout, resolver).await
            }
            None => fetch_async(token, cancel, url, timeout).await,
        };
        #[cfg(test)]
        drop(clock_guard);
        result
    })
}

async fn fetch_async(
    token: &str,
    cancel: &AtomicBool,
    url: &str,
    timeout: Duration,
) -> Result<HttpUsage, LiveFailure> {
    if cancel.load(Ordering::Relaxed) {
        return Err(LiveFailure::NotAvailable);
    }
    let resolver = hickory_resolver::TokioResolver::builder_tokio()
        .and_then(|builder| builder.build())
        .map_err(|_| LiveFailure::NotAvailable)?;
    fetch_async_with_resolver(token, cancel, url, timeout, Arc::new(UsageDns(resolver))).await
}

#[cfg(test)]
fn fetch_at_with_resolver(
    token: &str,
    cancel: &AtomicBool,
    url: &str,
    timeout: Duration,
    resolver: Arc<dyn reqwest::dns::Resolve>,
) -> Result<HttpUsage, LiveFailure> {
    fetch_at_inner(token, cancel, url, timeout, Some(resolver), None)
}

#[cfg(test)]
fn fetch_at_with_clock(
    token: &str,
    cancel: &AtomicBool,
    url: &str,
    timeout: Duration,
    resolver: Arc<dyn reqwest::dns::Resolve>,
    clock: tokio::sync::oneshot::Receiver<Duration>,
) -> Result<HttpUsage, LiveFailure> {
    fetch_at_inner(token, cancel, url, timeout, Some(resolver), Some(clock))
}

async fn fetch_async_with_resolver(
    token: &str,
    cancel: &AtomicBool,
    url: &str,
    timeout: Duration,
    resolver: Arc<dyn reqwest::dns::Resolve>,
) -> Result<HttpUsage, LiveFailure> {
    if cancel.load(Ordering::Relaxed) {
        return Err(LiveFailure::NotAvailable);
    }
    let bearer = zeroize::Zeroizing::new(format!("Bearer {token}"));
    let mut authorization =
        reqwest::header::HeaderValue::from_str(&bearer).map_err(|_| LiveFailure::NotAvailable)?;
    drop(bearer);
    authorization.set_sensitive(true);
    let client = crate::tls::client_builder()
        .dns_resolver(resolver)
        .no_proxy()
        .no_gzip()
        .no_brotli()
        .no_zstd()
        .no_deflate()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| LiveFailure::NotAvailable)?;
    let first = unless_cancelled(cancel, ask(&client, &authorization, url, timeout)).await?;
    let Some(wait) = first.ask_again_after else {
        return first.usage;
    };
    #[cfg(test)]
    retry_tests::waiting(wait);
    unless_cancelled(cancel, tokio::time::sleep(wait)).await?;
    unless_cancelled(cancel, ask(&client, &authorization, url, timeout))
        .await?
        .usage
}

struct Answer {
    usage: Result<HttpUsage, LiveFailure>,
    ask_again_after: Option<Duration>,
}

async fn ask(
    client: &reqwest::Client,
    authorization: &reqwest::header::HeaderValue,
    url: &str,
    timeout: Duration,
) -> Answer {
    let mut ask_again_after = None;
    let operation = async {
        let mut response = client
            .get(url)
            .header(reqwest::header::AUTHORIZATION, authorization.clone())
            .header("anthropic-beta", "oauth-2025-04-20")
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, "duolane")
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    LiveFailure::TimedOut
                } else {
                    LiveFailure::NotAvailable
                }
            })?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(HttpUsage::Unauthorized);
        }
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let usage = rejected_usage(response.headers(), Timestamp::now());
            if matches!(usage, Err(LiveFailure::CheckThrottled(_))) {
                ask_again_after = short_refusal_wait(response.headers());
            }
            return usage.map(HttpUsage::Usage);
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            return Err(LiveFailure::AccessDisabled);
        }
        if response.status() != reqwest::StatusCode::OK {
            return Err(LiveFailure::NotAvailable);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| LiveFailure::NotAvailable)?
        {
            if chunk.len() > LIMIT - bytes.len() {
                return Err(LiveFailure::NotAvailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        parse_usage(&bytes, Timestamp::now())
    };
    let usage = tokio::time::timeout(timeout, operation)
        .await
        .unwrap_or(Err(LiveFailure::TimedOut));
    Answer {
        usage,
        ask_again_after,
    }
}

async fn unless_cancelled<T>(
    cancel: &AtomicBool,
    future: impl Future<Output = T>,
) -> Result<T, LiveFailure> {
    tokio::pin!(future);
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep(Duration::from_millis(50)) => if cancel.load(Ordering::Relaxed) { return Err(LiveFailure::NotAvailable) },
            output = &mut future => return if cancel.load(Ordering::Relaxed) { Err(LiveFailure::NotAvailable) } else { Ok(output) },
        }
    }
}

#[cfg(test)]
#[path = "usage_http_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "usage_http_retry_tests.rs"]
mod retry_tests;
