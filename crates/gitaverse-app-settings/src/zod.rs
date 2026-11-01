//! Validation of untyped JSON input with zod's rules and messages (the settings catalogue, the
//! keybinding and theme files and the profile records are checked against `unknown` input in
//! TS). Each check returns the first problem as zod's `issues[0]`: an optional dotted path and
//! a message worded as zod words it.

use serde_json::{Map, Value};

use crate::errors::js_len;

/// One validation problem: where (a dotted path, empty at the root) and what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Issue {
    pub(crate) path: Vec<String>,
    pub(crate) message: String,
}

impl Issue {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            path: Vec::new(),
            message: message.into(),
        }
    }

    /// Prefixes the path with `segment` (the issue happened inside that field).
    #[must_use]
    pub(crate) fn at(mut self, segment: impl Into<String>) -> Self {
        self.path.insert(0, segment.into());
        self
    }
}

pub(crate) type Check<T> = Result<T, Issue>;

/// zod's name of a JSON type (`received ...`).
pub(crate) fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn expected(what: &str, v: &Value) -> Issue {
    Issue::new(format!("Expected {what}, received {}", type_name(v)))
}

/// A field that must be present (zod `Required` for a missing one).
pub(crate) fn required<'a>(map: &'a Map<String, Value>, key: &str) -> Check<&'a Value> {
    map.get(key)
        .ok_or_else(|| Issue::new("Required").at(key.to_owned()))
}

pub(crate) fn object(v: &Value) -> Check<&Map<String, Value>> {
    v.as_object().ok_or_else(|| expected("object", v))
}

/// `.strict()`: keys outside `allowed` are an issue.
pub(crate) fn strict(map: &Map<String, Value>, allowed: &[&str]) -> Check<()> {
    let extra: Vec<String> = map
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .map(|k| format!("'{k}'"))
        .collect();
    if extra.is_empty() {
        Ok(())
    } else {
        Err(Issue::new(format!(
            "Unrecognized key(s) in object: {}",
            extra.join(", ")
        )))
    }
}

pub(crate) fn string(v: &Value) -> Check<&str> {
    v.as_str().ok_or_else(|| expected("string", v))
}

/// `z.string().min(min).max(max)` (lengths in UTF-16 code units).
pub(crate) fn string_len(v: &Value, min: usize, max: usize) -> Check<&str> {
    let s = string(v)?;
    check_len(s, min, max)?;
    Ok(s)
}

/// The `.min`/`.max` checks of a string.
pub(crate) fn check_len(s: &str, min: usize, max: usize) -> Check<()> {
    let len = js_len(s);
    if len < min {
        return Err(Issue::new(format!(
            "String must contain at least {min} character(s)"
        )));
    }
    if len > max {
        return Err(Issue::new(format!(
            "String must contain at most {max} character(s)"
        )));
    }
    Ok(())
}

pub(crate) fn boolean(v: &Value) -> Check<bool> {
    v.as_bool().ok_or_else(|| expected("boolean", v))
}

/// `z.enum(options)`.
pub(crate) fn one_of<'a>(v: &'a Value, options: &[&str]) -> Check<&'a str> {
    let quoted = options
        .iter()
        .map(|o| format!("'{o}'"))
        .collect::<Vec<_>>()
        .join(" | ");
    let Some(s) = v.as_str() else {
        return Err(Issue::new(format!(
            "Expected {quoted}, received {}",
            type_name(v)
        )));
    };
    if options.contains(&s) {
        Ok(s)
    } else {
        Err(Issue::new(format!(
            "Invalid enum value. Expected {quoted}, received '{s}'"
        )))
    }
}

/// `z.array(...).max(max)`.
pub(crate) fn array(v: &Value, max: usize) -> Check<&Vec<Value>> {
    let items = v.as_array().ok_or_else(|| expected("array", v))?;
    if items.len() > max {
        return Err(Issue::new(format!(
            "Array must contain at most {max} element(s)"
        )));
    }
    Ok(items)
}

/// `z.number().int().min(min).max(max)`.
pub(crate) fn int(v: &Value, min: i64, max: i64) -> Check<i64> {
    let Value::Number(n) = v else {
        return Err(expected("number", v));
    };
    let Some(i) = n.as_i64() else {
        // A float (or an integer beyond i64, which no setting allows).
        return Err(Issue::new("Expected integer, received float"));
    };
    if i < min {
        return Err(Issue::new(format!(
            "Number must be greater than or equal to {min}"
        )));
    }
    if i > max {
        return Err(Issue::new(format!(
            "Number must be less than or equal to {max}"
        )));
    }
    Ok(i)
}

/// `z.number().min(min).max(max)` (integers and fractions; Rust addition).
pub(crate) fn number(v: &Value, min: f64, max: f64) -> Check<f64> {
    let Some(x) = v.as_f64() else {
        return Err(expected("number", v));
    };
    if x < min {
        return Err(Issue::new(format!(
            "Number must be greater than or equal to {min}"
        )));
    }
    if x > max {
        return Err(Issue::new(format!(
            "Number must be less than or equal to {max}"
        )));
    }
    Ok(x)
}

/// Checks every element with `f`, reporting the first problem at its index.
pub(crate) fn each<T>(items: &[Value], f: impl Fn(&Value) -> Check<T>) -> Check<Vec<T>> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| f(item).map_err(|e| e.at(i.to_string())))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn messages_follow_zod() {
        assert_eq!(
            boolean(&json!("x")).unwrap_err().message,
            "Expected boolean, received string"
        );
        assert_eq!(
            one_of(&json!("huge"), &["a", "b"]).unwrap_err().message,
            "Invalid enum value. Expected 'a' | 'b', received 'huge'"
        );
        assert_eq!(
            one_of(&json!(3), &["a"]).unwrap_err().message,
            "Expected 'a', received number"
        );
        assert_eq!(
            int(&json!(1.5), 0, 9).unwrap_err().message,
            "Expected integer, received float"
        );
        assert_eq!(
            int(&json!(-1), 0, 9).unwrap_err().message,
            "Number must be greater than or equal to 0"
        );
        assert_eq!(
            int(&json!(10), 0, 9).unwrap_err().message,
            "Number must be less than or equal to 9"
        );
        assert_eq!(
            array(&json!([1, 2]), 1).unwrap_err().message,
            "Array must contain at most 1 element(s)"
        );
        assert_eq!(
            string_len(&json!(""), 1, 2).unwrap_err().message,
            "String must contain at least 1 character(s)"
        );
        let map = json!({"a": 1, "b": 2});
        assert_eq!(
            strict(map.as_object().unwrap(), &["a"])
                .unwrap_err()
                .message,
            "Unrecognized key(s) in object: 'b'"
        );
        let issue = required(map.as_object().unwrap(), "c").unwrap_err();
        assert_eq!(
            (issue.path, issue.message.as_str()),
            (vec!["c".to_owned()], "Required")
        );
        assert_eq!(
            each(&[json!(1), json!("x")], |v| int(v, 0, 9))
                .unwrap_err()
                .path,
            vec!["1".to_owned()]
        );
        assert_eq!(
            object(&json!([])).unwrap_err().message,
            "Expected object, received array"
        );
    }
}
