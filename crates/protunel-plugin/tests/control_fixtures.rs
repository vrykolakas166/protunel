use protunel_plugin::{HostToPlugin, PluginToHost};
use serde_json::Value;

fn valid(schema: &Value, rule: &Value, value: &Value) -> bool {
    if let Some(reference) = rule.get("$ref").and_then(Value::as_str) {
        let name = reference
            .strip_prefix("#/$defs/")
            .expect("local schema reference");
        return valid(schema, &schema["$defs"][name], value);
    }
    if let Some(variants) = rule.get("oneOf").and_then(Value::as_array) {
        if variants.iter().filter(|v| valid(schema, v, value)).count() != 1 {
            return false;
        }
    }
    if let Some(rules) = rule.get("allOf").and_then(Value::as_array) {
        if !rules.iter().all(|v| valid(schema, v, value)) {
            return false;
        }
    }
    if let Some(condition) = rule.get("if") {
        let branch = if valid(schema, condition, value) {
            "then"
        } else {
            "else"
        };
        if let Some(branch_rule) = rule.get(branch) {
            if !valid(schema, branch_rule, value) {
                return false;
            }
        }
    }
    if let Some(negated) = rule.get("not") {
        if valid(schema, negated, value) {
            return false;
        }
    }
    if let Some(expected) = rule.get("const") {
        if expected != value {
            return false;
        }
    }
    if let Some(choices) = rule.get("enum").and_then(Value::as_array) {
        if !choices.contains(value) {
            return false;
        }
    }
    if let Some(kind) = rule.get("type").and_then(Value::as_str) {
        let matches = match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => panic!("unsupported schema type: {kind}"),
        };
        if !matches {
            return false;
        }
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = rule.get("required").and_then(Value::as_array) {
            if !required
                .iter()
                .all(|key| object.contains_key(key.as_str().unwrap()))
            {
                return false;
            }
        }
        let properties = rule.get("properties").and_then(Value::as_object);
        for (key, field) in object {
            if let Some(definition) = properties.and_then(|p| p.get(key)) {
                if !valid(schema, definition, field) {
                    return false;
                }
            } else if rule.get("additionalProperties") == Some(&Value::Bool(false)) {
                return false;
            } else if let Some(extra) = rule.get("additionalProperties") {
                if extra.is_object() && !valid(schema, extra, field) {
                    return false;
                }
            }
            if let Some(names) = rule.get("propertyNames") {
                if !valid(schema, names, &Value::String(key.clone())) {
                    return false;
                }
            }
        }
        if let Some(min) = rule.get("minProperties").and_then(Value::as_u64) {
            if object.len() < min as usize {
                return false;
            }
        }
    }
    if let Some(array) = value.as_array() {
        if let Some(items) = rule.get("items") {
            if !array.iter().all(|item| valid(schema, items, item)) {
                return false;
            }
        }
        if let Some(min) = rule.get("minItems").and_then(Value::as_u64) {
            if array.len() < min as usize {
                return false;
            }
        }
        if let Some(max) = rule.get("maxItems").and_then(Value::as_u64) {
            if array.len() > max as usize {
                return false;
            }
        }
        if rule.get("uniqueItems") == Some(&Value::Bool(true)) {
            for (index, item) in array.iter().enumerate() {
                if array[index + 1..].contains(item) {
                    return false;
                }
            }
        }
        if let Some(contains) = rule.get("contains") {
            if !array.iter().any(|item| valid(schema, contains, item)) {
                return false;
            }
        }
    }
    if let Some(string) = value.as_str() {
        if let Some(min) = rule.get("minLength").and_then(Value::as_u64) {
            if string.chars().count() < min as usize {
                return false;
            }
        }
        if let Some(max) = rule.get("maxLength").and_then(Value::as_u64) {
            if string.chars().count() > max as usize {
                return false;
            }
        }
    }
    if let Some(number) = value.as_f64() {
        if let Some(min) = rule.get("minimum").and_then(Value::as_f64) {
            if number < min {
                return false;
            }
        }
        if let Some(max) = rule.get("maximum").and_then(Value::as_f64) {
            if number > max {
                return false;
            }
        }
    }
    true
}

#[test]
fn control_fixtures_match_rust_types_and_directional_schema() {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../docs/schemas/plugin-messages.schema.json"
    ))
    .unwrap();
    let corpus = include_str!("../../../docs/protocol-fixtures/control.jsonl");
    for (index, line) in corpus.lines().enumerate() {
        let fixture: Value = serde_json::from_str(line).unwrap();
        let name = fixture["name"].as_str().unwrap();
        let message = &fixture["message"];
        let (definition, accepted, round_trip) = match fixture["direction"].as_str().unwrap() {
            "host" => {
                let parsed = serde_json::from_value::<HostToPlugin>(message.clone());
                (
                    "HostToPluginMessage",
                    parsed.is_ok(),
                    parsed.ok().map(|v| serde_json::to_value(v).unwrap()),
                )
            }
            "plugin" => {
                let parsed = serde_json::from_value::<PluginToHost>(message.clone());
                (
                    "PluginToHostMessage",
                    parsed.is_ok(),
                    parsed.ok().map(|v| serde_json::to_value(v).unwrap()),
                )
            }
            other => panic!("unknown fixture direction {other}"),
        };
        assert_eq!(
            accepted,
            fixture["receiverAccepts"].as_bool().unwrap(),
            "fixture {index}: {name} Rust receiver"
        );
        assert_eq!(
            valid(&schema, &schema["$defs"][definition], message),
            fixture["senderValid"].as_bool().unwrap(),
            "fixture {index}: {name} schema"
        );
        if fixture["senderValid"].as_bool().unwrap() {
            assert_eq!(
                round_trip.unwrap(),
                *message,
                "fixture {index}: {name} round trip"
            );
        }
    }
}
