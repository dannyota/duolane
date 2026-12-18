use serde_json::{Value, json};
use std::collections::HashMap;

const MAX_CALLS: usize = 1024;
const MAX_ID_BYTES: usize = 256;
const KINDS: [&str; 10] = [
    "read",
    "edit",
    "delete",
    "move",
    "search",
    "execute",
    "think",
    "fetch",
    "switch_mode",
    "other",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Grant,
    Reject,
    Cancelled,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Violation {
    pub(super) id: Option<String>,
    pub(super) kind: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Decision {
    Granted,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Unseen,
    Pending,
    InProgress,
    Completed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Settled {
    No,
    Done,
    Refused,
}

#[derive(Default)]
struct First {
    name: Option<Value>,
    kind: Option<Value>,
    raw_input: Option<Value>,
    args: Option<Value>,
    locations: Option<Value>,
}

struct Call {
    first: First,
    status: Status,
    settled: Settled,
    asked: bool,
    decision: Option<Decision>,
    conflicted: bool,
    unclassifiable: bool,
}

impl Call {
    fn new() -> Self {
        Self {
            first: First::default(),
            status: Status::Unseen,
            settled: Settled::No,
            asked: false,
            decision: None,
            conflicted: false,
            unclassifiable: false,
        }
    }

    fn is_command(&self) -> bool {
        self.first.name.as_ref().and_then(Value::as_str) == Some("run_command")
            && self.first.kind.as_ref().and_then(Value::as_str) == Some("execute")
    }

    fn is_read(&self) -> bool {
        self.first.name.as_ref().and_then(Value::as_str) == Some("read_file")
            && self.first.kind.as_ref().and_then(Value::as_str) == Some("read")
    }

    fn acp_kind(&self) -> &'static str {
        known_kind(self.first.kind.as_ref().and_then(Value::as_str))
    }

    fn record(&mut self, frame: &Value) -> bool {
        let mut conflict = false;
        for (slot, key) in [
            (&mut self.first.name, "name"),
            (&mut self.first.kind, "kind"),
            (&mut self.first.raw_input, "rawInput"),
            (&mut self.first.args, "args"),
            (&mut self.first.locations, "locations"),
        ] {
            if let Some(field) = frame.get(key) {
                match slot {
                    Some(existing) => conflict |= existing != field,
                    None => *slot = Some(field.clone()),
                }
            }
        }
        conflict
    }

    fn apply(&mut self, frame: &Value, shape: Shape, prompt: Prompt) -> Verdict {
        if self.settled == Settled::Refused {
            return Verdict::Violation;
        }
        if self.record(frame) {
            match self.decision {
                None => self.conflicted = true,
                Some(Decision::Granted) => return Verdict::Violation,
                Some(Decision::Denied) => {}
            }
        }
        let Ok(status) = parse_status(frame) else {
            self.unclassifiable = true;
            return Verdict::Unknown;
        };
        let settled_before = self.settled;
        if shape.request {
            if settled_before != Settled::No {
                return Verdict::Violation;
            }
            if self.asked {
                self.conflicted = true;
            }
            self.asked = true;
        }
        let Some(status) = status else {
            return Verdict::Fine;
        };
        if settled_before != Settled::No {
            return Verdict::from(self.status != status);
        }
        self.status = status;
        match status {
            Status::Unseen | Status::Pending | Status::InProgress => Verdict::Fine,
            Status::Completed => {
                if self.decision == Some(Decision::Granted) {
                    self.settled = Settled::Done;
                    Verdict::Fine
                } else {
                    Verdict::Violation
                }
            }
            Status::Failed => {
                let lone = shape.lone_capable
                    && shape.first_frame
                    && !self.asked
                    && self.decision.is_none()
                    && prompt.active
                    && prompt.denied_command
                    && self.is_command()
                    && frame.get("rawOutput") == Some(&json!({"output": ""}));
                if self.decision.is_some() || self.is_read() {
                    self.settled = Settled::Done;
                    Verdict::Fine
                } else if lone {
                    self.settled = Settled::Refused;
                    Verdict::Fine
                } else {
                    Verdict::Violation
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Fine,
    Violation,
    Unknown,
}

impl From<bool> for Verdict {
    fn from(violated: bool) -> Self {
        if violated {
            Self::Violation
        } else {
            Self::Fine
        }
    }
}

#[derive(Clone, Copy)]
struct Shape {
    request: bool,
    lone_capable: bool,
    first_frame: bool,
}

#[derive(Clone, Copy)]
struct Prompt {
    active: bool,
    denied_command: bool,
}

fn bounded_id(frame: &Value) -> Option<&str> {
    frame
        .get("toolCallId")
        .and_then(Value::as_str)
        .filter(|id| {
            !id.is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
        })
}

fn known_kind(kind: Option<&str>) -> &'static str {
    KINDS
        .iter()
        .find(|known| Some(**known) == kind)
        .copied()
        .unwrap_or("unknown")
}

fn frame_kind(frame: &Value) -> &'static str {
    known_kind(frame.get("kind").and_then(Value::as_str))
}

fn parse_status(frame: &Value) -> Result<Option<Status>, ()> {
    match frame.get("status") {
        None => Ok(None),
        Some(Value::String(status)) => match status.as_str() {
            "pending" => Ok(Some(Status::Pending)),
            "in_progress" => Ok(Some(Status::InProgress)),
            "completed" => Ok(Some(Status::Completed)),
            "failed" => Ok(Some(Status::Failed)),
            _ => Err(()),
        },
        Some(_) => Err(()),
    }
}

#[derive(Default)]
pub(super) struct ReviewTracker {
    calls: HashMap<String, Call>,
    in_prompt: bool,
    denied_command: bool,
    lost: bool,
    violation: Option<Violation>,
}

impl ReviewTracker {
    pub(super) fn begin_prompt(&mut self) {
        self.in_prompt = true;
        self.denied_command = false;
    }

    pub(super) fn end_prompt(&mut self) {
        self.in_prompt = false;
    }

    pub(super) fn violation(&self) -> Option<&Violation> {
        self.violation.as_ref()
    }

    pub(super) fn observe_mode(&mut self, mode: &str) {
        if mode != "default" {
            self.latch(None, "mode");
        }
    }

    pub(super) fn settled(&self) -> bool {
        !self.lost
            && self
                .calls
                .values()
                .all(|call| !call.unclassifiable && call.settled != Settled::No)
    }

    pub(super) fn observe_update(&mut self, update: &Value) {
        let kind = update.get("sessionUpdate").and_then(Value::as_str);
        if matches!(kind, Some("tool_call" | "tool_call_update")) {
            self.observe(update, false, kind == Some("tool_call"));
        }
    }

    pub(super) fn observe_request(&mut self, tool_call: &Value) -> bool {
        self.observe(tool_call, true, false);
        self.in_prompt
            && self.violation.is_none()
            && bounded_id(tool_call)
                .and_then(|id| self.calls.get(id))
                .is_some_and(|call| {
                    !call.conflicted && !call.unclassifiable && call.decision.is_none()
                })
    }

    pub(super) fn observe_setup_call(&mut self, frame: &Value) {
        self.lost = true;
        self.latch(bounded_id(frame), frame_kind(frame));
    }

    pub(super) fn observe_unanswerable(&mut self, tool_call: &Value) {
        self.observe(tool_call, true, false);
        match bounded_id(tool_call) {
            Some(id) => self.violate(id),
            None => self.latch(None, frame_kind(tool_call)),
        }
    }

    pub(super) fn fail_stream(&mut self) {
        self.latch(None, "unknown");
    }

    pub(super) fn finish(&mut self) {
        if self.violation.is_some() || self.settled() {
            return;
        }
        let mut open: Vec<&String> = self
            .calls
            .iter()
            .filter(|(_, call)| call.unclassifiable || call.settled == Settled::No)
            .map(|(id, _)| id)
            .collect();
        open.sort();
        match open.first().map(|id| (*id).clone()) {
            Some(id) => self.violate(&id),
            None => self.latch(None, "unknown"),
        }
    }

    pub(super) fn record_answer(&mut self, id: &str, answer: Answer) {
        let Some(call) = self.calls.get_mut(id) else {
            return;
        };
        match answer {
            Answer::Grant => call.decision = Some(Decision::Granted),
            Answer::Reject | Answer::Cancelled => {
                call.decision.get_or_insert(Decision::Denied);
                if call.is_command() && self.in_prompt {
                    self.denied_command = true;
                }
            }
        }
    }

    fn latch(&mut self, id: Option<&str>, kind: &'static str) {
        if self.violation.is_none() {
            self.violation = Some(Violation {
                id: id.map(str::to_owned),
                kind,
            });
        }
    }

    fn violate(&mut self, id: &str) {
        let kind = self.calls.get(id).map_or("unknown", Call::acp_kind);
        self.latch(Some(id), kind);
    }

    fn observe(&mut self, frame: &Value, request: bool, lone_capable: bool) {
        let Some(id) = bounded_id(frame).map(str::to_owned) else {
            self.lost = true;
            self.latch(None, frame_kind(frame));
            return;
        };
        let first_frame = !self.calls.contains_key(&id);
        if first_frame && self.calls.len() >= MAX_CALLS {
            self.lost = true;
            self.latch(Some(&id), frame_kind(frame));
            return;
        }
        let shape = Shape {
            request,
            lone_capable,
            first_frame,
        };
        let prompt = Prompt {
            active: self.in_prompt,
            denied_command: self.denied_command,
        };
        let verdict = self
            .calls
            .entry(id.clone())
            .or_insert_with(Call::new)
            .apply(frame, shape, prompt);
        match verdict {
            Verdict::Fine => {}
            Verdict::Violation | Verdict::Unknown => self.violate(&id),
        }
    }
}

#[cfg(test)]
#[path = "review_tracker_tests.rs"]
mod tests;
