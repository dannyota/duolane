use serde_json::Value;

pub(super) struct Approval {
    pub details: String,
    pub allow: String,
    pub reject: String,
}

pub(super) fn prepare(request: &Value) -> Option<Approval> {
    let call = request.get("toolCall")?.as_object()?;
    let id = call.get("toolCallId")?.as_str()?;
    if id.is_empty() || id.len() > 256 {
        return None;
    }
    let input = call.get("rawInput")?.as_object()?;
    if input.get("BypassSandbox").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let details = serde_json::to_string(call).ok()?;
    if details.chars().count() > 512 {
        return None;
    }
    let mut allow = None;
    let mut reject = None;
    for option in request.get("options")?.as_array()? {
        let kind = option.get("kind")?.as_str()?;
        let id = option.get("optionId")?.as_str()?;
        if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
            return None;
        }
        let target = match kind {
            "allow_once" => &mut allow,
            "reject_once" => &mut reject,
            _ => continue,
        };
        if target.replace(id.to_owned()).is_some() {
            return None;
        }
    }
    let allow = allow?;
    let reject = reject?;
    if allow == reject {
        return None;
    }
    Some(Approval {
        details,
        allow,
        reject,
    })
}

pub(super) fn allow_once(request: &Value) -> Option<&str> {
    let mut options = request
        .get("options")?
        .as_array()?
        .iter()
        .filter(|option| option.get("kind").and_then(Value::as_str) == Some("allow_once"));
    let id = options.next()?.get("optionId")?.as_str()?;
    if id.is_empty()
        || id.len() > 256
        || id.chars().any(char::is_control)
        || options.next().is_some()
    {
        return None;
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert!(prepare(&missing).is_none());
        let mut large = request.clone();
        large["toolCall"]["rawInput"] = json!({"path":"x".repeat(600)});
        assert!(prepare(&large).is_none());
        let mut bypass = request;
        bypass["toolCall"]["rawInput"] = json!({"BypassSandbox":true});
        assert!(prepare(&bypass).is_none());
    }
}
