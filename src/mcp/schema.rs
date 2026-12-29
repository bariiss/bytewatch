//! Describes what goes into and comes out of a tool in the way of JSON Schema, and
//! checks values against such a description. Only knows the words used here.

use crate::json::{Value, object};

/// A field of an object, with what it must look like.
pub type Field = (&'static str, Value);

fn of_type(name: &str) -> Value {
    object([("type", name.into())])
}

fn with(mut schema: Value, name: &str, value: impl Into<Value>) -> Value {
    if let Value::Object(fields) = &mut schema {
        fields.push((name.to_owned(), value.into()));
    }
    schema
}

pub fn text() -> Value {
    of_type("string")
}

pub fn flag() -> Value {
    of_type("boolean")
}

pub fn number() -> Value {
    with(of_type("number"), "minimum", 0u64)
}

pub fn count() -> Value {
    with(of_type("integer"), "minimum", 0u64)
}

/// A whole number within limits, for a parameter that can be left out.
pub fn between(least: u64, most: u64, default: u64) -> Value {
    let schema = with(of_type("integer"), "minimum", least);
    with(with(schema, "maximum", most), "default", default)
}

pub fn choice(names: &[&str]) -> Value {
    with(text(), "enum", names.to_vec())
}

pub fn list(items: Value) -> Value {
    with(of_type("array"), "items", items)
}

/// Can also be null, when there is nothing to tell.
pub fn maybe(schema: Value) -> Value {
    object([("anyOf", vec![schema, of_type("null")].into())])
}

pub fn about(schema: Value, description: &str) -> Value {
    with(schema, "description", description)
}

/// An object that has all of these fields.
pub fn record(fields: Vec<Field>) -> Value {
    let names: Vec<_> = fields.iter().map(|(name, _)| *name).collect();
    with(with(of_type("object"), "properties", properties(fields)), "required", names)
}

/// What a tool can be told. Everything that is not listed is a mistake.
pub fn parameters(fields: Vec<Field>, required: &[&str]) -> Value {
    let mut schema = with(of_type("object"), "properties", properties(fields));
    if !required.is_empty() {
        schema = with(schema, "required", required.to_vec());
    }
    with(schema, "additionalProperties", false)
}

fn properties(fields: Vec<Field>) -> Value {
    Value::Object(fields.into_iter().map(|(name, schema)| (name.to_owned(), schema)).collect())
}

/// Says in a sentence what is wrong with `value`. `name` is what to call it.
pub fn check(value: &Value, schema: &Value, name: &str) -> Result<(), String> {
    if let Some(choices) = schema.get("anyOf") {
        let results = choices.list().iter().map(|choice| check(value, choice, name));
        // The first choice is the interesting one.
        return results.reduce(|first, other| if other.is_ok() { other } else { first }).unwrap_or(Ok(()));
    }
    let kind = schema.get("type").and_then(Value::text).unwrap_or_default();
    let fits = match (kind, value) {
        ("integer", Value::Number(number)) => number.fract() == 0.0,
        ("string", Value::Text(_))
        | ("boolean", Value::Bool(_))
        | ("number", Value::Number(_))
        | ("array", Value::List(_))
        | ("object", Value::Object(_))
        | ("null", Value::Null) => true,
        _ => false,
    };
    if !fits {
        return Err(format!("{name} must be of type {kind}"));
    }
    if let Some(choices) = schema.get("enum").map(Value::list)
        && !choices.contains(value)
    {
        let choices: Vec<_> = choices.iter().filter_map(Value::text).collect();
        return Err(format!("{name} must be one of: {}", choices.join(", ")));
    }
    if let Some(number) = value.number() {
        let limit = |name| schema.get(name).and_then(Value::number);
        if let Some(least) = limit("minimum").filter(|least| number < *least) {
            return Err(format!("{name} must be at least {least}"));
        }
        if let Some(most) = limit("maximum").filter(|most| number > *most) {
            return Err(format!("{name} must be at most {most}"));
        }
    }
    if let Some(items) = schema.get("items") {
        value.list().iter().try_for_each(|item| check(item, items, &format!("each of {name}")))?;
    }
    if let (Some(properties), Value::Object(fields)) = (schema.get("properties"), value) {
        let mut required = schema.get("required").map_or(&[][..], Value::list).iter().filter_map(Value::text);
        if let Some(missing) = required.find(|name| value.get(name).is_none()) {
            return Err(format!("{missing} is missing"));
        }
        for (name, value) in fields {
            match properties.get(name) {
                Some(schema) => check(value, schema, name)?,
                None if schema.get("additionalProperties") == Some(&Value::Bool(false)) => {
                    return Err(format!("there is no parameter called {name:?}"));
                }
                None => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn says_what_is_wrong() {
        let schema = parameters(
            vec![("limit", between(1, 5, 2)), ("by", choice(&["a", "b"])), ("app", maybe(text()))],
            &["app"],
        );
        for (value, problem) in [
            (r#"{"app": "x", "limit": 5, "by": "b"}"#, None),
            (r#"{"app": null}"#, None),
            (r#"{"limit": 1}"#, Some("app is missing")),
            (r#"{"app": 1}"#, Some("app must be of type string")),
            (r#"{"app": "x", "limit": 0}"#, Some("limit must be at least 1")),
            (r#"{"app": "x", "limit": 6}"#, Some("limit must be at most 5")),
            (r#"{"app": "x", "limit": 1.5}"#, Some("limit must be of type integer")),
            (r#"{"app": "x", "by": "c"}"#, Some("by must be one of: a, b")),
            (r#"{"app": "x", "c": 1}"#, Some("there is no parameter called \"c\"")),
            ("[]", Some("arguments must be of type object")),
        ] {
            let result = check(&parse(value).unwrap(), &schema, "arguments");
            assert_eq!(result.err().as_deref(), problem, "{value}");
        }
        let rows = list(record(vec![("name", text())]));
        assert!(check(&parse(r#"[{"name": "a", "more": 1}]"#).unwrap(), &rows, "rows").is_ok());
        assert!(check(&parse(r#"[{"name": "a"}, {}]"#).unwrap(), &rows, "rows").is_err());
    }
}
