//! A `serde_json::Value` deserializer with zod's object semantics: a named struct (TS
//! `z.object`) and an internally tagged enum (TS `z.discriminatedUnion`) are read from JSON
//! objects only. `serde_json`'s own value deserializer also reads a struct from an array, as
//! positional fields, so `["r1"]` would decode as `{ repoId: "r1" }`; zod refuses every
//! non-object.
//!
//! Everything else behaves as `serde_json::from_value` (the same visitor calls, the same error
//! texts), and nested values are read through this deserializer again, so the rule holds at
//! every depth serde reaches through it. Values serde buffers first (untagged enums, the
//! variants of internally tagged enums, `flatten`) are read by serde's own content deserializer,
//! which still reads arrays as structs: the struct types reached that way opt in with
//! [`object_only!`](crate::object_only).

use std::fmt;

use serde::de::{
    self, DeserializeOwned, DeserializeSeed, EnumAccess, Expected, IntoDeserializer, MapAccess,
    SeqAccess, Unexpected, VariantAccess, Visitor,
};
use serde::forward_to_deserialize_any;
use serde_json::{Error, Map, Number, Value};

/// Decodes `value` into `T` with zod's object semantics (see the module documentation).
///
/// # Errors
///
/// The serde error, as `serde_json::from_value` reports it.
pub(crate) fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    T::deserialize(Strict(value))
}

/// The deserializer: an owned JSON value.
pub(crate) struct Strict(pub(crate) Value);

fn unexpected(value: &Value) -> Unexpected<'_> {
    match value {
        Value::Null => Unexpected::Unit,
        Value::Bool(b) => Unexpected::Bool(*b),
        Value::Number(n) => n.as_u64().map_or_else(
            || {
                n.as_i64().map_or_else(
                    || Unexpected::Float(n.as_f64().unwrap_or(f64::NAN)),
                    Unexpected::Signed,
                )
            },
            Unexpected::Unsigned,
        ),
        Value::String(s) => Unexpected::Str(s),
        Value::Array(_) => Unexpected::Seq,
        Value::Object(_) => Unexpected::Map,
    }
}

fn invalid_type(value: &Value, expected: &dyn Expected) -> Error {
    de::Error::invalid_type(unexpected(value), expected)
}

/// True when `visitor` is the one serde derives for an internally tagged enum: it reads the
/// tag from a map or, positionally, from the first element of a sequence. Its `expecting` text
/// is the only public trace of it.
fn is_internally_tagged<'de, V: Visitor<'de>>(visitor: &V) -> bool {
    struct Expecting<'a, V>(&'a V);
    impl<'de, V: Visitor<'de>> fmt::Display for Expecting<'_, V> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.expecting(f)
        }
    }
    Expecting(visitor)
        .to_string()
        .starts_with("internally tagged enum")
}

fn visit_array<'de, V: Visitor<'de>>(items: Vec<Value>, visitor: V) -> Result<V::Value, Error> {
    let len = items.len();
    let mut seq = Seq(items.into_iter());
    let out = visitor.visit_seq(&mut seq)?;
    if seq.0.len() == 0 {
        Ok(out)
    } else {
        Err(de::Error::invalid_length(len, &"fewer elements in array"))
    }
}

fn visit_object<'de, V: Visitor<'de>>(
    map: Map<String, Value>,
    visitor: V,
) -> Result<V::Value, Error> {
    let len = map.len();
    let mut access = Entries {
        iter: map.into_iter(),
        value: None,
    };
    let out = visitor.visit_map(&mut access)?;
    if access.iter.len() == 0 {
        Ok(out)
    } else {
        Err(de::Error::invalid_length(len, &"fewer elements in map"))
    }
}

macro_rules! number_methods {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            match self.0 {
                Value::Number(n) => de::Deserializer::deserialize_any(n, visitor),
                other => Err(invalid_type(&other, &visitor)),
            }
        }
    )*};
}

impl<'de> de::Deserializer<'de> for Strict {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(b) => visitor.visit_bool(b),
            Value::Number(n) => de::Deserializer::deserialize_any(n, visitor),
            Value::String(s) => visitor.visit_string(s),
            Value::Array(items) => {
                if is_internally_tagged(&visitor) {
                    Err(invalid_type(&Value::Array(items), &visitor))
                } else {
                    visit_array(items, visitor)
                }
            }
            Value::Object(map) => visit_object(map, visitor),
        }
    }

    number_methods! {
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
        deserialize_f32 deserialize_f64
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            other => visitor.visit_some(Self(other)),
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(map) => {
                let mut entries = map.into_iter();
                let (Some((variant, value)), None) = (entries.next(), entries.next()) else {
                    return Err(de::Error::invalid_value(
                        Unexpected::Map,
                        &"map with a single key",
                    ));
                };
                visitor.visit_enum(Variant {
                    name: variant,
                    value: Some(value),
                })
            }
            Value::String(variant) => visitor.visit_enum(Variant {
                name: variant,
                value: None,
            }),
            other => Err(de::Error::invalid_type(
                unexpected(&other),
                &"string or map",
            )),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Bool(b) => visitor.visit_bool(b),
            other => Err(invalid_type(&other, &visitor)),
        }
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_string(visitor)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::String(s) => visitor.visit_string(s),
            other => Err(invalid_type(&other, &visitor)),
        }
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_byte_buf(visitor)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::String(s) => visitor.visit_string(s),
            Value::Array(items) => visit_array(items, visitor),
            other => Err(invalid_type(&other, &visitor)),
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            other => Err(invalid_type(&other, &visitor)),
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Array(items) => visit_array(items, visitor),
            other => Err(invalid_type(&other, &visitor)),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(
        self,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _len: usize,
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Value::Object(map) => visit_object(map, visitor),
            other => Err(invalid_type(&other, &visitor)),
        }
    }

    /// The one difference from `serde_json`: an array is not a struct.
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.deserialize_map(visitor)
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_string(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        drop(self);
        visitor.visit_unit()
    }
}

impl IntoDeserializer<'_, Error> for Strict {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

struct Seq(std::vec::IntoIter<Value>);

impl<'de> SeqAccess<'de> for Seq {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        self.0
            .next()
            .map(|value| seed.deserialize(Strict(value)))
            .transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}

struct Entries {
    iter: serde_json::map::IntoIter,
    value: Option<Value>,
}

impl<'de> MapAccess<'de> for Entries {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        match self.iter.next() {
            Some((key, value)) => {
                self.value = Some(value);
                seed.deserialize(Key(key)).map(Some)
            }
            None => Ok(None),
        }
    }

    fn next_value_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, Error> {
        match self.value.take() {
            Some(value) => seed.deserialize(Strict(value)),
            None => Err(de::Error::custom("value is missing")),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.iter.len())
    }
}

/// An object key: a string, or a number or boolean spelled as one (as `serde_json` reads keys).
struct Key(String);

macro_rules! numeric_key {
    ($($method:ident)*) => {$(
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
            let number: Number = self
                .0
                .parse()
                .map_err(|_| de::Error::invalid_type(Unexpected::Str(&self.0), &visitor))?;
            de::Deserializer::deserialize_any(number, visitor)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for Key {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_string(self.0)
    }

    numeric_key! {
        deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64 deserialize_i128
        deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64 deserialize_u128
        deserialize_f32 deserialize_f64
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.0.as_str() {
            "true" => visitor.visit_bool(true),
            "false" => visitor.visit_bool(false),
            other => Err(de::Error::invalid_type(Unexpected::Str(other), &visitor)),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_enum(Variant {
            name: self.0,
            value: None,
        })
    }

    forward_to_deserialize_any! {
        char str string bytes byte_buf unit unit_struct seq tuple tuple_struct
        map struct identifier ignored_any
    }
}

/// An enum variant: its name and, unless it is a bare string, its content.
struct Variant {
    name: String,
    value: Option<Value>,
}

impl<'de> EnumAccess<'de> for Variant {
    type Error = Error;
    type Variant = Content;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Content), Error> {
        let name: de::value::StringDeserializer<Error> = self.name.into_deserializer();
        seed.deserialize(name).map(|v| (v, Content(self.value)))
    }
}

struct Content(Option<Value>);

impl<'de> VariantAccess<'de> for Content {
    type Error = Error;

    fn unit_variant(self) -> Result<(), Error> {
        match self.0 {
            Some(value) => de::Deserialize::deserialize(Strict(value)),
            None => Ok(()),
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, Error> {
        match self.0 {
            Some(value) => seed.deserialize(Strict(value)),
            None => Err(de::Error::invalid_type(
                Unexpected::UnitVariant,
                &"newtype variant",
            )),
        }
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Error> {
        match self.0 {
            Some(Value::Array(items)) if items.is_empty() => visitor.visit_unit(),
            Some(Value::Array(items)) => visit_array(items, visitor),
            Some(other) => Err(de::Error::invalid_type(
                unexpected(&other),
                &"tuple variant",
            )),
            None => Err(de::Error::invalid_type(
                Unexpected::UnitVariant,
                &"tuple variant",
            )),
        }
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.0 {
            Some(Value::Object(map)) => visit_object(map, visitor),
            Some(other) => Err(de::Error::invalid_type(
                unexpected(&other),
                &"struct variant",
            )),
            None => Err(de::Error::invalid_type(
                Unexpected::UnitVariant,
                &"struct variant",
            )),
        }
    }
}

/// Implements `Serialize` and `Deserialize` for struct types derived with
/// `#[serde(remote = "Self")]`, reading only JSON objects (TS `z.object` refuses every
/// non-object): for the struct types serde reaches through buffered content, which the strict
/// deserializer of [`decode_params`](crate::decode_params) cannot see (a struct inside an
/// untagged enum, a variant of an internally tagged enum). The field paths of structural errors
/// are kept (the object's map access is handed to the derived code).
///
/// ```
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Debug, Clone, Serialize, Deserialize)]
/// #[serde(remote = "Self", rename_all = "camelCase")]
/// pub struct Target {
///     pub repo_id: String,
/// }
/// gitaverse_api::object_only!(Target);
///
/// #[derive(Debug, Deserialize)]
/// #[serde(untagged)]
/// enum Either {
///     Flag(bool),
///     To(Target),
/// }
/// assert!(serde_json::from_str::<Either>(r#"{"repoId":"r"}"#).is_ok());
/// assert!(serde_json::from_str::<Either>(r#"["r"]"#).is_err());
/// ```
#[macro_export]
macro_rules! object_only {
    ($($t:ty),* $(,)?) => {$(
        impl $crate::__serde::Serialize for $t {
            fn serialize<S: $crate::__serde::Serializer>(
                &self,
                s: S,
            ) -> ::core::result::Result<S::Ok, S::Error> {
                <$t>::serialize(self, s)
            }
        }

        impl<'de> $crate::__serde::Deserialize<'de> for $t {
            fn deserialize<D: $crate::__serde::Deserializer<'de>>(
                d: D,
            ) -> ::core::result::Result<Self, D::Error> {
                struct ObjectOnly;

                impl<'de> $crate::__serde::de::Visitor<'de> for ObjectOnly {
                    type Value = $t;

                    fn expecting(
                        &self,
                        f: &mut ::core::fmt::Formatter<'_>,
                    ) -> ::core::fmt::Result {
                        f.write_str("an object")
                    }

                    fn visit_map<A: $crate::__serde::de::MapAccess<'de>>(
                        self,
                        map: A,
                    ) -> ::core::result::Result<$t, A::Error> {
                        <$t>::deserialize($crate::__serde::de::value::MapAccessDeserializer::new(
                            map,
                        ))
                    }
                }

                d.deserialize_map(ObjectOnly)
            }
        }
    )*};
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde_json::json;

    use super::from_value;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Inner {
        repo_id: String,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Outer {
        inner: Inner,
        #[serde(default)]
        list: Vec<Inner>,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(tag = "kind", rename_all = "camelCase")]
    enum Tagged {
        A { x: u32 },
        B,
    }

    #[derive(Debug, Deserialize, PartialEq)]
    struct Empty {}

    #[test]
    fn structs_are_read_from_objects_only() {
        assert!(serde_json::from_value::<Inner>(json!(["r1"])).is_ok());
        let e = from_value::<Inner>(json!(["r1"])).unwrap_err().to_string();
        assert_eq!(e, "invalid type: sequence, expected struct Inner");
        assert!(from_value::<Empty>(json!([])).is_err());
        assert!(from_value::<Outer>(json!({ "inner": ["r1"] })).is_err());
        assert!(
            from_value::<Outer>(json!({ "inner": { "repoId": "r" }, "list": [["r"]] })).is_err()
        );
        assert_eq!(
            from_value::<Outer>(json!({ "inner": { "repoId": "r" }, "list": [{ "repoId": "s" }] }))
                .unwrap(),
            Outer {
                inner: Inner {
                    repo_id: "r".into()
                },
                list: vec![Inner {
                    repo_id: "s".into()
                }],
            }
        );
    }

    #[test]
    fn internally_tagged_enums_are_read_from_objects_only() {
        assert!(serde_json::from_value::<Tagged>(json!(["b"])).is_ok());
        assert!(from_value::<Tagged>(json!(["b"])).is_err());
        assert!(from_value::<Tagged>(json!(["a", 1])).is_err());
        assert_eq!(
            from_value::<Tagged>(json!({ "kind": "a", "x": 1 })).unwrap(),
            Tagged::A { x: 1 }
        );
        assert_eq!(
            from_value::<Tagged>(json!({ "kind": "b" })).unwrap(),
            Tagged::B
        );
    }

    #[test]
    fn everything_else_reads_as_serde_json_does() {
        let v = json!({ "a": [1, -2, 2.5, "s", null, true], "b": { "c": {} } });
        assert_eq!(from_value::<serde_json::Value>(v.clone()).unwrap(), v);
        assert_eq!(from_value::<Vec<u8>>(json!([1, 2])).unwrap(), vec![1, 2]);
        assert_eq!(
            from_value::<(u8, String)>(json!([1, "x"])).unwrap(),
            (1, "x".to_owned())
        );
        assert_eq!(from_value::<Option<u8>>(json!(null)).unwrap(), None);
        assert_eq!(
            from_value::<std::collections::BTreeMap<u32, bool>>(json!({ "7": true })).unwrap(),
            [(7, true)].into_iter().collect()
        );
        // The error texts are serde_json's.
        for value in [json!("x"), json!(-1), json!(1.5), json!([1]), json!({})] {
            assert_eq!(
                from_value::<u32>(value.clone()).unwrap_err().to_string(),
                serde_json::from_value::<u32>(value)
                    .unwrap_err()
                    .to_string(),
            );
        }
        assert!(from_value::<Vec<u8>>(json!([1, 2, 3])).is_ok());
        assert!(from_value::<(u8,)>(json!([1, 2])).is_err());
    }
}
