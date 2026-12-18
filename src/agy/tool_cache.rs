use super::permissions;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Default)]
struct FirstFields {
    name: Option<Value>,
    kind: Option<Value>,
    raw_input: Option<Value>,
    args: Option<Value>,
    locations: Option<Value>,
}

fn oversized_value(value: &Value) -> bool {
    let mut check = value.clone();
    if let Some(object) = check.as_object_mut() {
        object.remove("sessionUpdate");
    }
    permissions::display_action(&check)
        .is_none_or(|(details, _)| details.len() > permissions::MAX_ACTION_BYTES)
}

#[derive(Default)]
pub(super) struct ToolCache {
    entries: VecDeque<Value>,
    first: HashMap<String, FirstFields>,
    pub(super) flagged: HashSet<String>,
    pub(super) unclassifiable: bool,
    lost: HashMap<String, bool>,
    pub(super) loss_overflow: bool,
    conflicted: HashSet<String>,
    conflict_overflow: bool,
}

impl ToolCache {
    pub(super) fn observe(&mut self, call: &Value) {
        if !["rawInput", "args"]
            .iter()
            .any(|key| call.get(*key).is_some_and(permissions::bypass_input))
        {
            return;
        }
        let Some(id) = call
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
        else {
            self.unclassifiable = true;
            return;
        };
        if self.flagged.len() < 1024 {
            self.flagged.insert(id.to_owned());
        }
        if self.flagged.len() >= 1024 {
            self.unclassifiable = true;
        }
    }

    pub(super) fn consistent(&self, request: &Value) -> bool {
        let Some(call) = request.get("toolCall").filter(|call| call.is_object()) else {
            return false;
        };
        let Some(id) = call
            .get("toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
        else {
            return false;
        };
        if request
            .get("toolCallId")
            .is_some_and(|outer| outer.as_str() != Some(id))
        {
            return false;
        }
        let cached = self.entries.iter().find(|item| item["toolCallId"] == id);
        for key in ["rawInput", "args"] {
            let own = call.get(key);
            let previous = cached.and_then(|item| item.get(key));
            if key == "rawInput"
                && (own.is_some_and(|v| !v.is_object()) || previous.is_some_and(|v| !v.is_object()))
            {
                return false;
            }
            if own.zip(previous).is_some_and(|(a, b)| a != b) {
                return false;
            }
        }
        true
    }

    pub(super) fn complete(&self, request: &Value) -> bool {
        if !self.consistent(request) {
            return false;
        }
        let call = &request["toolCall"];
        let id = call["toolCallId"].as_str().unwrap_or("");
        call.get("rawInput")
            .or_else(|| {
                self.entries
                    .iter()
                    .find(|item| item["toolCallId"] == id)
                    .and_then(|item| item.get("rawInput"))
            })
            .is_some()
    }

    pub(super) fn unsafe_call(&self, request: &Value) -> bool {
        let call = &request["toolCall"];
        self.unclassifiable
            || call
                .get("toolCallId")
                .and_then(Value::as_str)
                .is_some_and(|id| self.flagged.contains(id))
            || ["rawInput", "args"]
                .iter()
                .any(|key| call.get(*key).is_some_and(permissions::bypass_input))
    }

    fn mark_lost(&mut self, action: &Value) {
        let Some(id) = action.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let input = action.get("rawInput").is_some() || action.get("args").is_some();
        if let Some(previous) = self.lost.get_mut(id) {
            *previous |= input;
        } else if self.lost.len() < 1024 {
            self.lost.insert(id.to_owned(), input);
        } else {
            self.loss_overflow = true;
        }
    }

    fn drop_and_mark_lost(&mut self, id: &str, action: &Value) {
        if let Some(pos) = self
            .entries
            .iter()
            .position(|item| item["toolCallId"] == id)
            && let Some(existing) = self.entries.remove(pos)
        {
            self.mark_lost(&existing);
        }
        self.first.remove(id);
        self.mark_lost(action);
    }

    pub(super) fn lost_call(&self, request: &Value) -> Option<bool> {
        request
            .get("toolCall")?
            .get("toolCallId")?
            .as_str()
            .and_then(|id| self.lost.get(id).copied())
    }

    pub(super) fn classifiable(&mut self, request: &Value) -> bool {
        if let Some(call) = request.get("toolCall") {
            self.observe(call);
        }
        !self.loss_overflow
            && self.lost_call(request).is_none()
            && self.complete(request)
            && !self.unsafe_call(request)
    }

    fn mark_conflicted(&mut self, id: &str) {
        if self.conflicted.contains(id) {
            return;
        }
        if self.conflicted.len() < 1024 {
            self.conflicted.insert(id.to_owned());
        } else {
            self.conflict_overflow = true;
        }
    }

    fn record_first(&mut self, id: &str, value: &Value) {
        let mut conflict = false;
        let record = self.first.entry(id.to_owned()).or_default();
        for (slot, key) in [
            (&mut record.name, "name"),
            (&mut record.kind, "kind"),
            (&mut record.raw_input, "rawInput"),
            (&mut record.args, "args"),
            (&mut record.locations, "locations"),
        ] {
            if let Some(field) = value.get(key) {
                if let Some(existing) = slot.as_ref() {
                    if existing != field {
                        conflict = true;
                    }
                } else {
                    *slot = Some(field.clone());
                }
            }
        }
        if conflict {
            self.mark_conflicted(id);
        }
    }

    fn conflicted_call(&self, request: &Value) -> bool {
        self.conflict_overflow
            || request
                .get("toolCall")
                .and_then(|call| call.get("toolCallId"))
                .and_then(Value::as_str)
                .is_some_and(|id| self.conflicted.contains(id))
    }

    pub(super) fn review_read_candidate(&mut self, request: &mut Value) -> Option<String> {
        if let Some(call) = request.get("toolCall") {
            self.update(call);
        }
        let id = request
            .get("toolCall")
            .and_then(|call| call.get("toolCallId"))
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))?
            .to_owned();
        let mut merged = request.clone();
        self.merge(&mut merged);
        if permissions::display_action(&merged["toolCall"])
            .is_none_or(|(details, _)| details.len() > permissions::MAX_ACTION_BYTES)
        {
            self.drop_and_mark_lost(&id, &merged["toolCall"]);
            return None;
        }
        let opts = permissions::options(request).ok()?;
        let allow = opts.allow?.to_owned();
        opts.reject?;
        if self.loss_overflow
            || self.lost_call(request).is_some()
            || self.conflicted_call(request)
            || !self.complete(request)
            || self.unsafe_call(request)
        {
            return None;
        }
        *request = merged;
        Some(allow)
    }

    pub(super) fn update(&mut self, value: &Value) {
        self.observe(value);
        let Some(id) = value.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
            return;
        }
        if self.lost.contains_key(id) {
            self.drop_and_mark_lost(id, value);
            return;
        }
        if oversized_value(value) {
            self.drop_and_mark_lost(id, value);
            return;
        }
        self.record_first(id, value);
        let mut action = self
            .entries
            .iter()
            .find(|item| item["toolCallId"] == id)
            .cloned()
            .unwrap_or_else(|| json!({"toolCallId":id}));
        for key in [
            "title",
            "name",
            "kind",
            "rawInput",
            "args",
            "locations",
            "content",
        ] {
            if let Some(field) = value.get(key) {
                action[key] = field.clone();
            }
        }
        self.entries.retain(|item| item["toolCallId"] != id);
        if permissions::display_action(&action)
            .is_none_or(|(details, _)| details.len() > permissions::MAX_ACTION_BYTES)
        {
            self.first.remove(id);
            self.mark_lost(&action);
            return;
        }
        if self.entries.len() == 32
            && let Some(evicted) = self.entries.pop_front()
        {
            if let Some(evicted_id) = evicted.get("toolCallId").and_then(Value::as_str) {
                self.first.remove(evicted_id);
            }
            self.mark_lost(&evicted);
        }
        self.entries.push_back(action);
    }

    pub(super) fn merge(&self, request: &mut Value) {
        let Some(call) = request.get_mut("toolCall").and_then(Value::as_object_mut) else {
            return;
        };
        let Some(id) = call.get("toolCallId").and_then(Value::as_str) else {
            return;
        };
        let Some(cached) = self
            .entries
            .iter()
            .find(|item| item["toolCallId"] == id)
            .and_then(Value::as_object)
        else {
            return;
        };
        for (key, value) in cached {
            call.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
}
