use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Reason {
    User,
    Automatic,
    ReviewRead,
    ReviewTurn,
    UnknownTool,
    InvalidOptions,
    NoAllowOption,
    MissingDetails,
    SandboxBypass,
    TooLarge,
    NoRejectOption,
    Busy,
    ReviewUnavailable,
    Expired,
    Cancelled,
    ActionChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    Allowed,
    Rejected,
    Cancelled,
}

pub(crate) const MAX_ACTION_BYTES: usize = 65_536;

pub(crate) fn display_action(action: &Value) -> Option<(String, bool)> {
    let mut display = action.clone();
    let object = display.as_object_mut()?;
    let omitted = object
        .get("args")
        .zip(object.get("rawInput"))
        .is_some_and(|(args, input)| args == input);
    if omitted {
        object.remove("args");
    }
    Some((serde_json::to_string(&display).ok()?, omitted))
}

pub(super) fn bypass_input(input: &Value) -> bool {
    let mut pending = vec![input];
    while let Some(value) = pending.pop() {
        match value {
            Value::Object(object) => {
                if object
                    .get("BypassSandbox")
                    .is_some_and(|value| value != &Value::Bool(false))
                {
                    return true;
                }
                pending.extend(object.values());
            }
            Value::Array(values) => pending.extend(values),
            _ => (),
        }
    }
    false
}

pub(super) struct Approval {
    pub details: String,
    pub allow: String,
    pub reject: String,
}

pub(super) fn prepare(request: &Value) -> Result<Approval, Reason> {
    let options = options(request)?;
    let allow = options.allow.ok_or(Reason::NoAllowOption)?.to_owned();
    let call = request
        .get("toolCall")
        .and_then(Value::as_object)
        .ok_or(Reason::MissingDetails)?;
    let id = call
        .get("toolCallId")
        .and_then(Value::as_str)
        .ok_or(Reason::MissingDetails)?;
    if id.is_empty() || id.len() > 256 {
        return Err(Reason::MissingDetails);
    }
    let input = call
        .get("rawInput")
        .filter(|value| value.is_object())
        .ok_or(Reason::MissingDetails)?;
    if bypass_input(input) || call.get("args").is_some_and(bypass_input) {
        return Err(Reason::SandboxBypass);
    }
    if display_action(&request["toolCall"])
        .ok_or(Reason::MissingDetails)?
        .0
        .len()
        > MAX_ACTION_BYTES
    {
        return Err(Reason::TooLarge);
    }
    let details = serde_json::to_string(call).map_err(|_| Reason::MissingDetails)?;
    let reject = options.reject.ok_or(Reason::NoRejectOption)?.to_owned();
    Ok(Approval {
        details,
        allow,
        reject,
    })
}

pub(super) struct Options<'a> {
    pub allow: Option<&'a str>,
    pub reject: Option<&'a str>,
}

pub(super) fn options(request: &Value) -> Result<Options<'_>, Reason> {
    let mut ids = std::collections::HashSet::new();
    let mut allow = None;
    let mut allow_count = 0;
    let mut reject = None;
    for option in request
        .get("options")
        .and_then(Value::as_array)
        .ok_or(Reason::InvalidOptions)?
    {
        let kind = option
            .get("kind")
            .and_then(Value::as_str)
            .ok_or(Reason::InvalidOptions)?;
        let id = option
            .get("optionId")
            .and_then(Value::as_str)
            .ok_or(Reason::InvalidOptions)?;
        if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) || !ids.insert(id) {
            return Err(Reason::InvalidOptions);
        }
        match kind {
            "allow_once" => {
                allow_count += 1;
                allow = Some(id);
            }
            "reject_once" if reject.replace(id).is_some() => return Err(Reason::InvalidOptions),
            _ => (),
        }
    }
    Ok(Options {
        allow: if allow_count == 1 { allow } else { None },
        reject,
    })
}

pub(super) fn allow_once(request: &Value) -> Option<&str> {
    options(request).ok()?.allow
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_write_input_opens_review() {
        let path = format!("/workspace/{}/file.txt", "directory/".repeat(8));
        let input = json!({"path":path,"content":"x"});
        let request = json!({"toolCall":{"toolCallId":"call-1","args":input,"rawInput":input,"locations":[{"path":path}],"content":[{"type":"diff","path":path,"newText":"x"}]},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]});
        assert!(serde_json::to_string(&request["toolCall"]).unwrap().len() > 512);
        assert!(prepare(&request).is_ok());
    }

    #[test]
    fn review_bound_counts_compact_utf8_after_duplicate_args_removed() {
        let mut request = json!({"toolCall":{"toolCallId":"c","rawInput":{"data":""}},"options":[{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"}]});
        let base = serde_json::to_string(&request["toolCall"]).unwrap().len();
        request["toolCall"]["rawInput"]["data"] = json!("x".repeat(65_535 - base));
        request["toolCall"]["args"] = request["toolCall"]["rawInput"].clone();
        assert!(prepare(&request).is_ok());
        request["toolCall"]["rawInput"]["data"] = json!("x".repeat(65_537 - base));
        request["toolCall"]["args"] = request["toolCall"]["rawInput"].clone();
        assert!(prepare(&request).is_err());
    }

    #[test]
    fn automatic_approval_requires_one_allow_once() {
        assert_eq!(
            allow_once(&json!({"options":[{"kind":"allow_once","optionId":"yes"}]})),
            Some("yes")
        );
        assert_eq!(allow_once(&json!({"options":[]})), None);
        assert_eq!(
            allow_once(
                &json!({"options":[{"kind":"allow_once","optionId":"a"},{"kind":"allow_once","optionId":"b"}]})
            ),
            None
        );
    }

    #[test]
    fn malformed_options_never_allow_or_select_a_rejection() {
        for options in [
            json!([{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"},{"optionId":"other"}]),
            json!([{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"},{"kind":true,"optionId":"other"}]),
            json!([{"kind":"allow_once","optionId":"same"},{"kind":"reject_once","optionId":"same"}]),
            json!([{"kind":"allow_once","optionId":"yes"},{"kind":"reject_once","optionId":"no"},{"kind":"reject_once","optionId":"no2"}]),
        ] {
            let request = json!({"options": options});
            assert!(super::options(&request).is_err());
            assert!(allow_once(&request).is_none());
        }
    }

    #[test]
    fn permission_requires_complete_bounded_action_and_once_options() {
        let request = json!({"toolCall":{"toolCallId":"call-1","title":"Read file","rawInput":{"path":"notes.txt"}},"options":[{"optionId":"yes","kind":"allow_once","name":"Allow"},{"optionId":"no","kind":"reject_once","name":"Reject"}]});
        let approval = prepare(&request).unwrap();
        assert!(approval.details.contains("notes.txt"));
        assert_eq!(approval.allow, "yes");
        assert_eq!(approval.reject, "no");
        let mut missing = request.clone();
        missing["toolCall"]
            .as_object_mut()
            .unwrap()
            .remove("rawInput");
        assert!(prepare(&missing).is_err());
        let mut large = request.clone();
        large["toolCall"]["rawInput"] = json!({"path":"x".repeat(65_537)});
        assert!(prepare(&large).is_err());
        let mut bypass = request;
        bypass["toolCall"]["rawInput"] = json!({"BypassSandbox":true});
        assert!(prepare(&bypass).is_err());
    }
}
