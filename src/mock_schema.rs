use serde_json::{Map, Number, Value};

const MAX_DEPTH: usize = 16;

/// Smallest value that satisfies the commonly used subset of JSON Schema: required
/// properties only, `minItems`, `enum`/`const`, `minimum`, `minLength`, local `$ref`, the
/// first `oneOf`/`anyOf`/`allOf` branch. Unknown or too deep parts become `null`.
pub(crate) fn minimal_value(schema: &Value, root: &Value, depth: usize) -> Value {
    if depth > MAX_DEPTH {
        return Value::Null;
    }
    if let Some(v) = schema.get("const") {
        return v.clone();
    }
    if let Some(v) = first(schema, "enum") {
        return v.clone();
    }
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        return match r.strip_prefix('#').and_then(|p| root.pointer(p)) {
            Some(target) => minimal_value(target, root, depth + 1),
            None => Value::Null,
        };
    }
    for key in ["oneOf", "anyOf", "allOf"] {
        if let Some(branch) = first(schema, key) {
            return minimal_value(branch, root, depth + 1);
        }
    }
    match schema_type(schema) {
        Some("object") => object(schema, root, depth),
        Some("array") => array(schema, root, depth),
        Some("string") => {
            let n = uint(schema, "minLength").min(4096);
            Value::String("a".repeat(n))
        }
        Some("integer") => Value::from(lower_bound(schema).ceil() as i64),
        Some("number") => Number::from_f64(lower_bound(schema)).map_or(Value::Null, Value::Number),
        Some("boolean") => Value::Bool(false),
        _ => Value::Null,
    }
}

fn first<'a>(schema: &'a Value, key: &str) -> Option<&'a Value> {
    schema.get(key)?.as_array()?.first()
}

fn uint(schema: &Value, key: &str) -> usize {
    schema
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}

fn schema_type(schema: &Value) -> Option<&str> {
    match schema.get("type") {
        Some(Value::String(t)) => Some(t),
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .or_else(|| a.first().and_then(Value::as_str)),
        _ => schema.get("properties").map(|_| "object"),
    }
}

fn object(schema: &Value, root: &Value, depth: usize) -> Value {
    let props = schema.get("properties").and_then(Value::as_object);
    let mut map = Map::new();
    for name in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let v = props
            .and_then(|p| p.get(name))
            .map_or(Value::Null, |s| minimal_value(s, root, depth + 1));
        map.insert(name.to_owned(), v);
    }
    Value::Object(map)
}

fn array(schema: &Value, root: &Value, depth: usize) -> Value {
    let item = schema.get("items").filter(|i| i.is_object());
    let n = uint(schema, "minItems").min(64);
    Value::Array(
        (0..n)
            .map(|_| item.map_or(Value::Null, |i| minimal_value(i, root, depth + 1)))
            .collect(),
    )
}

/// Smallest number allowed by `minimum`/`exclusiveMinimum`/`maximum`, preferring 0.
fn lower_bound(schema: &Value) -> f64 {
    let num = |k: &str| schema.get(k).and_then(Value::as_f64);
    if let Some(m) = num("minimum") {
        return m;
    }
    if let Some(e) = num("exclusiveMinimum") {
        return e.floor() + 1.0;
    }
    match num("maximum") {
        Some(m) if m < 0.0 => m.floor(),
        _ => 0.0,
    }
}
