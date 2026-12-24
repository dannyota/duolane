use tokio::time::Instant;

pub(super) fn expired_at(deadline: Option<Instant>) -> Option<Instant> {
    deadline.filter(|end| Instant::now() >= *end)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReviewEvent {
    Violation,
    Cancelled,
    TurnTimedOut,
    SetupTimedOut,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ReviewFacts {
    pub(super) violation: Option<Instant>,
    pub(super) cancelled: Option<Instant>,
    pub(super) turn_timed_out: Option<Instant>,
    pub(super) setup_timed_out: Option<Instant>,
}

impl ReviewFacts {
    pub(super) fn earliest(self) -> Option<ReviewEvent> {
        [
            self.violation.map(|at| (at, 0u8, ReviewEvent::Violation)),
            self.cancelled.map(|at| (at, 1u8, ReviewEvent::Cancelled)),
            self.turn_timed_out
                .map(|at| (at, 2u8, ReviewEvent::TurnTimedOut)),
            self.setup_timed_out
                .map(|at| (at, 3u8, ReviewEvent::SetupTimedOut)),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|&(at, rank, _)| (at, rank))
        .map(|(_, _, event)| event)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ReviewRaw {
    Completed(Option<String>),
    PromptCancelled,
    Unconfirmed,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ReviewResolution {
    pub(super) status: &'static str,
    pub(super) stop_reason: Option<String>,
    pub(super) error: Option<String>,
    pub(super) emit_violation: bool,
    pub(super) keep_quota: bool,
}

impl ReviewResolution {
    fn of(status: &'static str, stop_reason: Option<String>, error: Option<String>) -> Self {
        Self {
            status,
            stop_reason,
            error,
            emit_violation: false,
            keep_quota: false,
        }
    }
}

pub(super) fn resolve_turn(
    facts: ReviewFacts,
    raw: ReviewRaw,
    setup_timeout_error: &'static str,
) -> ReviewResolution {
    match facts.earliest() {
        Some(ReviewEvent::Violation) => ReviewResolution {
            emit_violation: true,
            ..ReviewResolution::of("failed", Some("review_policy_violation".to_owned()), None)
        },
        Some(event @ (ReviewEvent::Cancelled | ReviewEvent::TurnTimedOut)) => {
            let base = if event == ReviewEvent::TurnTimedOut {
                "timed_out"
            } else {
                "cancelled"
            };
            match raw {
                ReviewRaw::Unconfirmed => {
                    ReviewResolution::of("cancellation_unconfirmed", None, None)
                }
                ReviewRaw::PromptCancelled => {
                    ReviewResolution::of(base, Some("cancelled".to_owned()), None)
                }
                ReviewRaw::Completed(_) | ReviewRaw::Error(_) => {
                    ReviewResolution::of(base, None, None)
                }
            }
        }
        Some(ReviewEvent::SetupTimedOut) => {
            ReviewResolution::of("failed", None, Some(setup_timeout_error.to_owned()))
        }
        None => match raw {
            ReviewRaw::Completed(stop_reason) => ReviewResolution {
                keep_quota: true,
                ..ReviewResolution::of("completed", stop_reason, None)
            },
            ReviewRaw::PromptCancelled => {
                ReviewResolution::of("cancelled", Some("cancelled".to_owned()), None)
            }
            ReviewRaw::Unconfirmed => ReviewResolution::of("cancellation_unconfirmed", None, None),
            ReviewRaw::Error(error) => ReviewResolution::of("failed", None, Some(error)),
        },
    }
}

pub(super) fn resolve_lifecycle(
    facts: ReviewFacts,
    succeeded: bool,
    fs_waiting: bool,
) -> Option<&'static str> {
    let fs_or = |fallback| {
        if fs_waiting {
            "project directory is not responding"
        } else {
            fallback
        }
    };
    match facts.earliest() {
        Some(ReviewEvent::Violation) => Some("review policy unavailable"),
        Some(ReviewEvent::Cancelled)
            if succeeded || facts.setup_timed_out.is_some() || facts.violation.is_some() =>
        {
            Some(fs_or("service stopping"))
        }
        Some(ReviewEvent::SetupTimedOut) => Some(fs_or("operation timed out")),
        _ => None,
    }
}
