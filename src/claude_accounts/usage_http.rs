use super::live_usage::{LiveClaudeUsage, LiveFailure, LiveWindow};
use jiff::Timestamp;
use serde::Deserialize;
use serde_json::value::RawValue;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const URL: &str = "https://api.anthropic.com/api/oauth/usage";
const LIMIT: usize = 64 * 1024;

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

pub(super) enum HttpUsage {
    Usage(LiveClaudeUsage),
    Unauthorized,
}

#[derive(Deserialize)]
struct Response<'a> {
    #[serde(borrow)]
    five_hour: Option<&'a RawValue>,
    #[serde(borrow)]
    seven_day: Option<&'a RawValue>,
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
        if reset <= observed || reset > end {
            return Ok(None);
        }
        Some(reset)
    };
    Ok(Some(LiveWindow {
        used_percent: used.floor() as u8,
        resets_at,
    }))
}

fn parse_usage(bytes: &[u8], observed: Timestamp) -> Result<LiveClaudeUsage, LiveFailure> {
    let response: Response<'_> =
        serde_json::from_slice(bytes).map_err(|_| LiveFailure::NotAvailable)?;
    let five_hour = window(response.five_hour, observed, 5 * 3600)?;
    let seven_day = window(response.seven_day, observed, 7 * 24 * 3600)?;
    if five_hour.is_none() && seven_day.is_none() {
        return Err(LiveFailure::NotAvailable);
    }
    Ok(LiveClaudeUsage {
        observed,
        five_hour,
        seven_day,
    })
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
                if reset <= observed || reset > end {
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
        return Err(LiveFailure::NotAvailable);
    }
    Ok(LiveClaudeUsage {
        observed,
        five_hour,
        seven_day,
    })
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
    let operation = async {
        let mut response = client
            .get(url)
            .header(reqwest::header::AUTHORIZATION, authorization)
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
            return Ok(HttpUsage::Usage(rejected_usage(
                response.headers(),
                Timestamp::now(),
            )?));
        }
        if !response.status().is_success() {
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
        Ok(HttpUsage::Usage(parse_usage(&bytes, Timestamp::now())?))
    };
    let operation = tokio::time::timeout(timeout, operation);
    tokio::pin!(operation);
    loop {
        tokio::select! {
            biased;
            _ = tokio::time::sleep(Duration::from_millis(50)) => if cancel.load(Ordering::Relaxed) { return Err(LiveFailure::NotAvailable) },
            result = &mut operation => return if cancel.load(Ordering::Relaxed) { Err(LiveFailure::NotAvailable) } else { result.unwrap_or(Err(LiveFailure::TimedOut)) },
        }
    }
}

#[cfg(test)]
#[path = "usage_http_tests.rs"]
mod tests;
