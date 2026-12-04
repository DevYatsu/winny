//! Validates arguments against the small JSON Schema subset tools use:
//! an object with typed properties, `required`, `enum` and `maxLength`, and no
//! additional properties. A full validator would be speculative (YAGNI).

use serde_json::Value;

pub fn validate(schema: &Value, arguments: &Value) -> Result<(), String> {
    let object = arguments
        .as_object()
        .ok_or("arguments must be a JSON object")?;
    for name in schema["required"].as_array().into_iter().flatten() {
        let name = name.as_str().unwrap_or_default();
        if !object.contains_key(name) {
            return Err(format!("missing argument `{name}`"));
        }
    }
    for (name, value) in object {
        let property = schema["properties"]
            .get(name)
            .ok_or_else(|| format!("unknown argument `{name}`"))?;
        check(name, property, value)?;
    }
    Ok(())
}

fn check(name: &str, property: &Value, value: &Value) -> Result<(), String> {
    let expected = property["type"].as_str().unwrap_or_default();
    let matches = match expected {
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "boolean" => value.is_boolean(),
        // An unsupported type fails closed.
        _ => false,
    };
    if !matches {
        return Err(format!("argument `{name}` must be of type {expected}"));
    }
    if let Some(allowed) = property["enum"].as_array()
        && !allowed.contains(value)
    {
        return Err(format!(
            "argument `{name}` is not one of the allowed values"
        ));
    }
    if let (Some(max), Some(text)) = (property["maxLength"].as_u64(), value.as_str())
        && text.chars().count() as u64 > max
    {
        return Err(format!("argument `{name}` is longer than {max} characters"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn accepts_matching_and_rejects_other_arguments() {
        let schema = json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["play", "pause"]},
                "note": {"type": "string", "maxLength": 3},
            },
            "required": ["action"],
        });
        assert!(validate(&schema, &json!({"action": "play"})).is_ok());
        for bad in [
            json!([]),
            json!({}),
            json!({"action": "stop"}),
            json!({"action": 1}),
            json!({"action": "play", "extra": "x"}),
            json!({"action": "play", "note": "long"}),
        ] {
            assert!(validate(&schema, &bad).is_err(), "{bad}");
        }
    }
}
