use serde_json::{Map, Value};

const PASS_THROUGH: &[&str] = &[
    "type",
    "title",
    "description",
    "enum",
    "format",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "prefixItems",
    "minItems",
    "maxItems",
    "minimum",
    "maximum",
    "anyOf",
    "oneOf",
    "$ref",
    "$defs",
    "$id",
];

const MAX_ANNOTATION_BYTES: usize = 512;

pub fn convert_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let existing = map.get("description").and_then(Value::as_str).unwrap_or("");
            let mut description = existing.to_string();
            let mut out = Map::new();
            let mut const_value: Option<Value> = None;

            for (key, value) in map {
                if key == "description" {
                    continue;
                }
                match key.as_str() {
                    "const" => {
                        const_value = Some(value.clone());
                    }
                    "$schema" | "$comment" => {}
                    "default" => {
                        append(&mut description, &format!("Default: {}", compact(value)));
                    }
                    "examples" => {
                        append(&mut description, &format!("Examples: {}", compact(value)));
                    }
                    "properties" => {
                        out.insert(key.clone(), convert_map_values(value));
                    }
                    "$defs" => {
                        out.insert(key.clone(), convert_map_values(value));
                    }
                    "items" => {
                        out.insert(key.clone(), convert_nested(value));
                    }
                    "prefixItems" | "anyOf" | "oneOf" => {
                        out.insert(key.clone(), convert_array(value));
                    }
                    "additionalProperties" => {
                        if value.is_object() {
                            out.insert(key.clone(), convert_schema(value));
                        } else {
                            out.insert(key.clone(), value.clone());
                        }
                    }
                    other if PASS_THROUGH.contains(&other) => {
                        out.insert(key.clone(), value.clone());
                    }
                    _ => {
                        append(
                            &mut description,
                            &format!("Constraint: {key} {}", compact(value)),
                        );
                    }
                }
            }

            if let Some(value) = const_value {
                out.insert("enum".into(), Value::Array(vec![value]));
            }
            if !description.is_empty() {
                out.insert("description".into(), Value::String(description));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(convert_schema).collect()),
        other => other.clone(),
    }
}

fn convert_map_values(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(name, schema)| (name.clone(), convert_schema(schema)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn convert_nested(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(convert_schema).collect()),
        Value::Object(_) => convert_schema(value),
        other => other.clone(),
    }
}

fn convert_array(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(convert_schema).collect()),
        other => other.clone(),
    }
}

fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

fn append(description: &mut String, line: &str) {
    let line = truncate_bytes(line, MAX_ANNOTATION_BYTES);
    if !description.is_empty() {
        description.push_str("\n\n");
    }
    description.push_str(&line);
}

fn truncate_bytes(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_string();
    }
    let mut end = 0;
    for (index, character) in text.char_indices() {
        if index + character.len_utf8() > limit {
            break;
        }
        end = index + character.len_utf8();
    }
    text[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn property_names_are_not_treated_as_schema_keywords() {
        let schema = json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string", "pattern": "^[a-z]+$"},
                "const": {"const": "fixed"}
            }
        });
        let converted = convert_schema(&schema);
        assert_eq!(converted["properties"]["pattern"]["type"], json!("string"));
        assert_eq!(
            converted["properties"]["pattern"]["description"],
            json!("Constraint: pattern \"^[a-z]+$\"")
        );
        assert_eq!(converted["properties"]["const"]["enum"], json!(["fixed"]));
        assert!(converted["properties"]["const"].get("const").is_none());
    }

    #[test]
    fn defaults_examples_and_constraints_join_the_description() {
        let schema = json!({
            "type": "object",
            "description": "base",
            "default": {"a": 1},
            "examples": [1, 2],
            "$comment": "drop",
            "allOf": [{"type": "string"}],
            "x-custom": "value"
        });
        let converted = convert_schema(&schema);
        let description = converted["description"].as_str().unwrap();
        assert!(description.starts_with("base"));
        assert!(description.contains("Default: {\"a\":1}"));
        assert!(description.contains("Examples: [1,2]"));
        assert!(description.contains("Constraint: allOf [{\"type\":\"string\"}]"));
        assert!(description.contains("Constraint: x-custom \"value\""));
        assert!(converted.get("$comment").is_none());
        assert!(converted.get("default").is_none());
        assert!(converted.get("allOf").is_none());
    }

    #[test]
    fn supported_keywords_pass_through_and_nested_defs_are_converted() {
        let schema = json!({
            "type": "object",
            "additionalProperties": false,
            "$defs": {
                "item": {"type": "string", "minLength": 1}
            },
            "properties": {
                "items": {"type": "array", "items": {"$ref": "#/$defs/item"}}
            }
        });
        let converted = convert_schema(&schema);
        assert_eq!(converted["additionalProperties"], json!(false));
        assert_eq!(converted["$defs"]["item"]["type"], json!("string"));
        assert_eq!(
            converted["$defs"]["item"]["description"],
            json!("Constraint: minLength 1")
        );
        assert_eq!(
            converted["properties"]["items"]["items"]["$ref"],
            json!("#/$defs/item")
        );
    }

    #[test]
    fn long_constraints_are_bounded_by_utf8_bytes() {
        let schema = json!({"type": "string", "pattern": "é".repeat(1000)});
        let converted = convert_schema(&schema);
        let description = converted["description"].as_str().unwrap();
        assert!(description.len() <= MAX_ANNOTATION_BYTES);
        assert!(description.is_char_boundary(description.len()));
    }
}
