//! Writing `.expected.json` files the way the TypeScript recorder does
//! (`JSON.stringify(toGoldenJson(value), null, 2) + "\n"`).
//!
//! The corpus parsers return `serde_json::Value`. TypeScript writes keys in the order the parser
//! built the record; since wave 6 the workspace enables `serde_json`'s `preserve_order` (GPUI
//! needs it), so a `Value` keeps that order too (before, objects iterated keys sorted). To keep
//! re-recorded files byte-identical where nothing changed, the writer still takes the key order
//! from a template: the file being replaced, or the same case in the checked-in corpus. Keys
//! the template does not have follow in the value's own order.

use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};
use serde_json::{Number, Value};

/// A JSON value whose objects keep their key order.
#[derive(Debug, Clone, PartialEq)]
pub enum OrderedJson {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number.
    Number(Number),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<OrderedJson>),
    /// An object, keys in document order.
    Object(Vec<(String, OrderedJson)>),
}

impl OrderedJson {
    /// Parses JSON text keeping the key order. `None` when `text` is not JSON.
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }
}

struct OrderedVisitor;

impl<'de> Visitor<'de> for OrderedVisitor {
    type Value = OrderedJson;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E: de::Error>(self) -> Result<OrderedJson, E> {
        Ok(OrderedJson::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<OrderedJson, E> {
        Ok(OrderedJson::Null)
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<OrderedJson, E> {
        Ok(OrderedJson::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<OrderedJson, E> {
        Ok(OrderedJson::Number(v.into()))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<OrderedJson, E> {
        Ok(OrderedJson::Number(v.into()))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<OrderedJson, E> {
        Number::from_f64(v)
            .map(OrderedJson::Number)
            .ok_or_else(|| E::custom("non-finite number"))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<OrderedJson, E> {
        Ok(OrderedJson::String(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<OrderedJson, E> {
        Ok(OrderedJson::String(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<OrderedJson, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element()? {
            items.push(item);
        }
        Ok(OrderedJson::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OrderedJson, A::Error> {
        let mut entries: Vec<(String, OrderedJson)> = Vec::new();
        while let Some((key, value)) = map.next_entry::<String, OrderedJson>()? {
            // A repeated key keeps its first position and its last value, as `JSON.parse` does.
            match entries.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = value,
                None => entries.push((key, value)),
            }
        }
        Ok(OrderedJson::Object(entries))
    }
}

impl<'de> Deserialize<'de> for OrderedJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(OrderedVisitor)
    }
}

/// An integral double as `JSON.stringify` writes it (`3`, not `3.0`). Other doubles keep the
/// shortest round-trip digits of `serde_json`, which match JavaScript except for exponent
/// notation (`1e21` instead of `1e+21`, from 1e21 up or below 1e-6); such numbers do not occur
/// in the corpora.
fn integral(n: &Number) -> Option<i128> {
    let f = n.as_f64().filter(|_| n.is_f64())?;
    if f.fract() != 0.0 || f.abs() >= 1e21 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "f is integral and |f| < 1e21 < 2^70, so it fits in i128 exactly"
    )]
    Some(f as i128)
}

impl Serialize for OrderedJson {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(b) => serializer.serialize_bool(*b),
            Self::Number(n) => match integral(n) {
                Some(i) => serializer.serialize_i128(i),
                None => n.serialize(serializer),
            },
            Self::String(s) => serializer.serialize_str(s),
            Self::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(item)?;
                }
                seq.end()
            }
            Self::Object(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (k, v) in entries {
                    map.serialize_entry(k, v)?;
                }
                map.end()
            }
        }
    }
}

/// `value` with the key order of `template` (recursively; array items follow the template item
/// at the same index, or its last item).
pub fn arrange(value: &Value, template: Option<&OrderedJson>) -> OrderedJson {
    match value {
        Value::Null => OrderedJson::Null,
        Value::Bool(b) => OrderedJson::Bool(*b),
        Value::Number(n) => OrderedJson::Number(n.clone()),
        Value::String(s) => OrderedJson::String(s.clone()),
        Value::Array(items) => {
            let template_items = match template {
                Some(OrderedJson::Array(t)) => t.as_slice(),
                _ => &[],
            };
            OrderedJson::Array(
                items
                    .iter()
                    .enumerate()
                    .map(|(i, item)| arrange(item, template_items.get(i).or(template_items.last())))
                    .collect(),
            )
        }
        Value::Object(map) => {
            let template_entries = match template {
                Some(OrderedJson::Object(t)) => t.as_slice(),
                _ => &[],
            };
            let mut out = Vec::with_capacity(map.len());
            for (k, t) in template_entries {
                if let Some(v) = map.get(k) {
                    out.push((k.clone(), arrange(v, Some(t))));
                }
            }
            for (k, v) in map {
                if !template_entries.iter().any(|(tk, _)| tk == k) {
                    out.push((k.clone(), arrange(v, None)));
                }
            }
            OrderedJson::Object(out)
        }
    }
}

/// The text of an `.expected.json` file: two-space indentation and a final newline, keys in the
/// order of `template`.
///
/// # Errors
///
/// Only if serialisation fails, which plain JSON values do not.
pub fn expected_json_text(
    value: &Value,
    template: Option<&OrderedJson>,
) -> serde_json::Result<String> {
    let mut text = serde_json::to_string_pretty(&arrange(value, template))?;
    text.push('\n');
    Ok(text)
}
