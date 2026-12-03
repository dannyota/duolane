use super::Session;
use anyhow::{Result, anyhow, bail};
use serde_json::Value;

pub(super) fn checked(value: &Value, max: usize) -> Option<String> {
    let value = value.as_str()?;
    if value.is_empty() || value.len() > max || value.chars().any(char::is_control) {
        return None;
    }
    Some(value.to_owned())
}

pub(super) fn optional(value: Option<&Value>, max: usize) -> Option<String> {
    value.and_then(|v| checked(v, max))
}

#[derive(Default)]
pub(super) struct ConfigOptions {
    pub(super) model: Option<String>,
    pub(super) model_options: Vec<String>,
    pub(super) model_config_id: Option<String>,
    pub(super) effort: Option<String>,
    pub(super) effort_options: Vec<String>,
    pub(super) effort_config_id: Option<String>,
    pub(super) mode_config_id: Option<String>,
    pub(super) mode_config_invalid: bool,
}

fn select_values(option: &Value, label: &str) -> Result<Vec<String>> {
    let mut values = Vec::new();
    if let Some(choices) = option.get("options").and_then(Value::as_array) {
        if choices.len() > 256 {
            bail!("too many {label} options");
        }
        for choice in choices {
            if let Some(value) = optional(choice.get("value"), 256) {
                if values.len() >= 256 {
                    bail!("too many {label} options");
                }
                values.push(value);
            } else if let Some(group) = choice.get("options").and_then(Value::as_array) {
                if values.len() + group.len() > 256 {
                    bail!("too many {label} options");
                }
                for item in group {
                    if let Some(value) = optional(item.get("value"), 256) {
                        values.push(value);
                    }
                }
            }
        }
    }
    Ok(values)
}

pub(super) fn parse_config_options(
    value: &Value,
    model_id: Option<&str>,
    effort_id: Option<&str>,
) -> Result<Option<ConfigOptions>> {
    let Some(options) = value.get("configOptions").and_then(Value::as_array) else {
        return Ok(None);
    };
    if options.len() > 128 {
        bail!("too many session options");
    }
    let mut parsed = ConfigOptions::default();
    for option in options {
        let option_id = option.get("id").and_then(Value::as_str);
        let category = option.get("category").and_then(Value::as_str);
        if (category == Some("mode") || option_id == Some("mode"))
            && option
                .get("options")
                .and_then(Value::as_array)
                .is_some_and(|choices| {
                    choices.iter().any(|choice| {
                        choice.get("value").and_then(Value::as_str) == Some("default")
                            || choice.get("options").and_then(Value::as_array).is_some_and(
                                |group| {
                                    group.iter().any(|item| {
                                        item.get("value").and_then(Value::as_str) == Some("default")
                                    })
                                },
                            )
                    })
                })
        {
            let config = optional(option.get("id"), 256);
            if parsed.mode_config_id.is_some() || config.is_none() {
                parsed.mode_config_invalid = true;
            }
            parsed.mode_config_id = config;
        }
        if category == Some("model") || (model_id.is_some() && option_id == model_id) {
            if parsed.model_config_id.is_some() {
                bail!("ambiguous model configuration");
            }
            parsed.model_config_id = Some(
                optional(option.get("id"), 256)
                    .ok_or_else(|| anyhow!("invalid model configuration"))?,
            );
            parsed.model = optional(option.get("currentValue"), 256);
            parsed.model_options = select_values(option, "model")?;
        }
        if category == Some("thought_level")
            || option_id == Some("thought_level")
            || (effort_id.is_some() && option_id == effort_id)
        {
            if parsed.effort_config_id.is_some() {
                bail!("ambiguous effort configuration");
            }
            parsed.effort_config_id = Some(
                optional(option.get("id"), 256)
                    .ok_or_else(|| anyhow!("invalid effort configuration"))?,
            );
            parsed.effort = optional(option.get("currentValue"), 256);
            parsed.effort_options = select_values(option, "effort")?;
        }
    }
    Ok(Some(parsed))
}

fn count_option_id(value: &Value, config: &str) -> usize {
    value
        .get("configOptions")
        .and_then(Value::as_array)
        .map_or(0, |options| {
            options
                .iter()
                .filter(|option| option.get("id").and_then(Value::as_str) == Some(config))
                .count()
        })
}

fn apply_optional_model(session: &mut Session, parsed: &ConfigOptions) {
    if parsed.model_config_id.is_some() {
        session.model_config_id = parsed.model_config_id.clone();
        if !parsed.model_options.is_empty() {
            session.model_options = parsed.model_options.clone();
        }
        session.model = parsed.model.clone();
    }
}

fn apply_optional_effort(session: &mut Session, parsed: &ConfigOptions) {
    if parsed.effort_config_id.is_some() {
        session.effort_config_id = parsed.effort_config_id.clone();
        if !parsed.effort_options.is_empty() {
            session.effort_options = parsed.effort_options.clone();
        }
        session.effort = parsed.effort.clone();
    }
}

fn apply_mode(session: &mut Session, parsed: &ConfigOptions) {
    if parsed.mode_config_invalid {
        session.mode_config_invalid = true;
    }
    if parsed.mode_config_id.is_some() {
        session.mode_config_id = parsed.mode_config_id.clone();
    }
}

pub(super) fn apply_model_response(
    session: &mut Session,
    config: &str,
    model: &str,
    response: &Value,
) -> Result<()> {
    let Ok(Some(parsed)) =
        parse_config_options(response, Some(config), session.effort_config_id.as_deref())
    else {
        bail!("model confirmation failed");
    };
    if count_option_id(response, config) != 1
        || parsed.model_config_id.as_deref() != Some(config)
        || parsed.model.as_deref() != Some(model)
    {
        bail!("model confirmation failed");
    }
    session.model_config_id = parsed.model_config_id;
    if !parsed.model_options.is_empty() {
        session.model_options = parsed.model_options;
    }
    session.model = parsed.model;
    session.effort = parsed.effort;
    session.effort_options = parsed.effort_options;
    session.effort_config_id = parsed.effort_config_id;
    if parsed.mode_config_invalid {
        session.mode_config_invalid = true;
    }
    if parsed.mode_config_id.is_some() {
        session.mode_config_id = parsed.mode_config_id;
    }
    Ok(())
}

pub(super) fn apply_effort_response(
    session: &mut Session,
    config: &str,
    effort: &str,
    response: &Value,
) -> Result<()> {
    let parsed =
        match parse_config_options(response, session.model_config_id.as_deref(), Some(config)) {
            Ok(Some(parsed)) => parsed,
            Err(error) if error.to_string().contains("model configuration") => {
                bail!("model confirmation failed");
            }
            _ => bail!("effort confirmation failed"),
        };
    if count_option_id(response, config) != 1
        || parsed.effort_config_id.as_deref() != Some(config)
        || parsed.effort.as_deref() != Some(effort)
    {
        bail!("effort confirmation failed");
    }
    apply_optional_model(session, &parsed);
    apply_mode(session, &parsed);
    session.effort = parsed.effort;
    if !parsed.effort_options.is_empty() {
        session.effort_options = parsed.effort_options;
    }
    Ok(())
}

pub(super) fn apply_review_mode_response(
    session: &mut Session,
    config: &str,
    response: &Value,
) -> Result<()> {
    let parsed = match parse_config_options(
        response,
        session.model_config_id.as_deref(),
        session.effort_config_id.as_deref(),
    ) {
        Ok(Some(parsed)) => parsed,
        Ok(None) => bail!("mode confirmation missing"),
        Err(error) if error.to_string().contains("model configuration") => {
            bail!("model confirmation failed");
        }
        Err(error) if error.to_string().contains("effort configuration") => {
            bail!("effort confirmation failed");
        }
        Err(error) => return Err(error),
    };
    let matches: Vec<_> = response
        .get("configOptions")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("mode confirmation missing"))?
        .iter()
        .filter(|option| option.get("id").and_then(Value::as_str) == Some(config))
        .collect();
    if matches.len() != 1
        || matches[0].get("currentValue").and_then(Value::as_str) != Some("default")
    {
        bail!("mode confirmation failed");
    }
    apply_optional_model(session, &parsed);
    apply_optional_effort(session, &parsed);
    Ok(())
}

pub(in crate::agy) fn verify_turn(
    session: &Session,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<()> {
    if let Some(requested) = model
        && session.model.as_deref() != Some(requested)
    {
        bail!("model confirmation failed");
    }
    if let Some(requested) = effort
        && session.effort.as_deref() != Some(requested)
    {
        bail!("effort confirmation failed");
    }
    Ok(())
}
