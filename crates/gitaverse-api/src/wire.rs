//! The JSON codec of the wire: what a frame looks like when it crosses a text boundary (the
//! channel transport, `--json` output, a future stdio JSON-RPC bridge). Port of
//! `packages/api/src/wire-json.ts`.
//!
//! JSON cannot hold everything a payload holds, so the TS codec writes markers, and this module
//! writes the same ones:
//!
//! - binary data (TS typed arrays: graph columns, blob bytes) is
//!   `{"$bin": "<TypedArrayName>", "b64": "..."}`, little-endian, RFC 4648 base64 with padding;
//! - numbers JSON cannot hold (`NaN`, `Infinity`, `-Infinity`, `-0`) are
//!   `{"$num": "NaN" | "Infinity" | "-Infinity" | "-0"}`, bigints `{"$big": "<digits>"}`;
//! - object keys of free-form data that start with `$` are escaped by doubling the `$`
//!   (`$x` <-> `$$x`), so user data can never be mistaken for a marker; an unknown marker is
//!   refused.
//!
//! In Rust the markers are produced and read by serde helpers on the fields that need them
//! (rust-coding-standards.md §14.3): [`bin`] on binary columns, [`num`] on floating-point
//! fields, [`JsonValue`] for free-form data (TS `z.unknown()`, `jsonValueSchema`) and
//! [`json_object`] for free-form objects held as `serde_json` maps (error details). DTO field
//! names never start with `$`, so the serde form of every wire type *is* its wire form, and the
//! JSON text of an envelope is the TS codec's text. [`envelope_to_json`] and
//! [`envelope_from_json`] are the codec (TS `wireJson`).

use std::collections::BTreeMap;
use std::fmt;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use serde::de::{self, DeserializeOwned, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::envelope::Envelope;

// --- base64 -----------------------------------------------------------------------------------

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn sextet(c: u8) -> Option<u32> {
    match c {
        b'A'..=b'Z' => Some(u32::from(c - b'A')),
        b'a'..=b'z' => Some(u32::from(c - b'a') + 26),
        b'0'..=b'9' => Some(u32::from(c - b'0') + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn alphabet(index: u32) -> char {
    ALPHABET
        .get(usize::try_from(index & 63).unwrap_or(0))
        .map_or('A', |&b| char::from(b))
}

/// RFC 4648 base64 (with padding) of `bytes` (TS `toBase64`).
pub fn to_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for c in chunks {
        let v = (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        out.push(alphabet(v >> 18));
        out.push(alphabet(v >> 12));
        out.push(alphabet(v >> 6));
        out.push(alphabet(v));
    }
    match *remainder {
        [b0] => {
            let v = u32::from(b0) << 16;
            out.push(alphabet(v >> 18));
            out.push(alphabet(v >> 12));
            out.push_str("==");
        }
        [b0, b1] => {
            let v = (u32::from(b0) << 16) | (u32::from(b1) << 8);
            out.push(alphabet(v >> 18));
            out.push(alphabet(v >> 12));
            out.push(alphabet(v >> 6));
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Decodes RFC 4648 base64; `None` for malformed input (TS `fromBase64`: the length is a
/// multiple of 4 and `=` appears only as the final one or two characters).
pub fn from_base64(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let pad = if text.ends_with("==") {
        2
    } else {
        usize::from(text.ends_with('='))
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for (q, quad) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let mut v: u32 = 0;
        for (k, &c) in quad.iter().enumerate() {
            let at = q * 4 + k;
            let d = if c == b'=' && at >= bytes.len() - pad {
                0
            } else {
                sextet(c)?
            };
            v = (v << 6) | d;
        }
        let [_, b0, b1, b2] = v.to_be_bytes();
        out.extend_from_slice(&[b0, b1, b2]);
    }
    out.truncate(out.len() - pad);
    Some(out)
}

// --- typed arrays -----------------------------------------------------------------------------

/// The element types of the TS typed arrays, as stored in a `$bin` marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypedArrayKind {
    /// `Int8Array`.
    Int8,
    /// `Uint8Array`.
    Uint8,
    /// `Uint8ClampedArray`.
    Uint8Clamped,
    /// `Int16Array`.
    Int16,
    /// `Uint16Array`.
    Uint16,
    /// `Int32Array`.
    Int32,
    /// `Uint32Array`.
    Uint32,
    /// `Float32Array`.
    Float32,
    /// `Float64Array`.
    Float64,
    /// `BigInt64Array`.
    BigInt64,
    /// `BigUint64Array`.
    BigUint64,
}

const TYPED_ARRAY_KINDS: [TypedArrayKind; 11] = [
    TypedArrayKind::Int8,
    TypedArrayKind::Uint8,
    TypedArrayKind::Uint8Clamped,
    TypedArrayKind::Int16,
    TypedArrayKind::Uint16,
    TypedArrayKind::Int32,
    TypedArrayKind::Uint32,
    TypedArrayKind::Float32,
    TypedArrayKind::Float64,
    TypedArrayKind::BigInt64,
    TypedArrayKind::BigUint64,
];

impl TypedArrayKind {
    /// The TS class name written in the marker (`Uint32Array`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Int8 => "Int8Array",
            Self::Uint8 => "Uint8Array",
            Self::Uint8Clamped => "Uint8ClampedArray",
            Self::Int16 => "Int16Array",
            Self::Uint16 => "Uint16Array",
            Self::Int32 => "Int32Array",
            Self::Uint32 => "Uint32Array",
            Self::Float32 => "Float32Array",
            Self::Float64 => "Float64Array",
            Self::BigInt64 => "BigInt64Array",
            Self::BigUint64 => "BigUint64Array",
        }
    }

    /// The kind named `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        TYPED_ARRAY_KINDS.into_iter().find(|k| k.name() == name)
    }

    /// Bytes per element.
    pub const fn width(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }
}

/// An element type of a binary column ([`bin`]): its TS typed array and little-endian bytes.
pub trait BinElement: Copy + Sized {
    /// The TS typed array of a `Vec<Self>`.
    const KIND: TypedArrayKind;
    /// Appends the little-endian bytes of `self`.
    fn put(self, out: &mut Vec<u8>);
    /// Reads one element from exactly `Self::KIND.width()` bytes.
    fn take(bytes: &[u8]) -> Self;
}

macro_rules! bin_element {
    ($($t:ty => $kind:ident),+ $(,)?) => {
        $(
            impl BinElement for $t {
                const KIND: TypedArrayKind = TypedArrayKind::$kind;
                fn put(self, out: &mut Vec<u8>) {
                    out.extend_from_slice(&self.to_le_bytes());
                }
                fn take(bytes: &[u8]) -> Self {
                    let mut buf = [0u8; std::mem::size_of::<$t>()];
                    let width = buf.len();
                    if let Some(src) = bytes.get(..width) {
                        buf.copy_from_slice(src);
                    }
                    <$t>::from_le_bytes(buf)
                }
            }
        )+
    };
}

bin_element! {
    i8 => Int8,
    u8 => Uint8,
    i16 => Int16,
    u16 => Uint16,
    i32 => Int32,
    u32 => Uint32,
    f32 => Float32,
    f64 => Float64,
    i64 => BigInt64,
    u64 => BigUint64,
}

fn encode_elements<T: BinElement>(items: &[T]) -> Vec<u8> {
    let mut out = Vec::with_capacity(items.len() * T::KIND.width());
    for &item in items {
        item.put(&mut out);
    }
    out
}

fn decode_elements<T: BinElement>(bytes: &[u8]) -> Vec<T> {
    bytes.chunks_exact(T::KIND.width()).map(T::take).collect()
}

/// A TS typed array inside free-form data ([`JsonValue::Binary`]).
#[derive(Debug, Clone)]
pub enum TypedArray {
    /// `Int8Array`.
    Int8(Vec<i8>),
    /// `Uint8Array` (also what a TS `DataView` or `ArrayBuffer` became).
    Uint8(Vec<u8>),
    /// `Uint8ClampedArray`.
    Uint8Clamped(Vec<u8>),
    /// `Int16Array`.
    Int16(Vec<i16>),
    /// `Uint16Array`.
    Uint16(Vec<u16>),
    /// `Int32Array`.
    Int32(Vec<i32>),
    /// `Uint32Array`.
    Uint32(Vec<u32>),
    /// `Float32Array`.
    Float32(Vec<f32>),
    /// `Float64Array`.
    Float64(Vec<f64>),
    /// `BigInt64Array`.
    BigInt64(Vec<i64>),
    /// `BigUint64Array`.
    BigUint64(Vec<u64>),
}

impl TypedArray {
    /// The kind of array.
    pub fn kind(&self) -> TypedArrayKind {
        match self {
            Self::Int8(_) => TypedArrayKind::Int8,
            Self::Uint8(_) => TypedArrayKind::Uint8,
            Self::Uint8Clamped(_) => TypedArrayKind::Uint8Clamped,
            Self::Int16(_) => TypedArrayKind::Int16,
            Self::Uint16(_) => TypedArrayKind::Uint16,
            Self::Int32(_) => TypedArrayKind::Int32,
            Self::Uint32(_) => TypedArrayKind::Uint32,
            Self::Float32(_) => TypedArrayKind::Float32,
            Self::Float64(_) => TypedArrayKind::Float64,
            Self::BigInt64(_) => TypedArrayKind::BigInt64,
            Self::BigUint64(_) => TypedArrayKind::BigUint64,
        }
    }

    /// The little-endian bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Self::Int8(v) => encode_elements(v),
            Self::Uint8(v) | Self::Uint8Clamped(v) => v.clone(),
            Self::Int16(v) => encode_elements(v),
            Self::Uint16(v) => encode_elements(v),
            Self::Int32(v) => encode_elements(v),
            Self::Uint32(v) => encode_elements(v),
            Self::Float32(v) => encode_elements(v),
            Self::Float64(v) => encode_elements(v),
            Self::BigInt64(v) => encode_elements(v),
            Self::BigUint64(v) => encode_elements(v),
        }
    }

    /// The array of `kind` stored in `bytes`; `None` when the length is not a multiple of the
    /// element width.
    pub fn from_bytes(kind: TypedArrayKind, bytes: &[u8]) -> Option<Self> {
        if !bytes.len().is_multiple_of(kind.width()) {
            return None;
        }
        Some(match kind {
            TypedArrayKind::Int8 => Self::Int8(decode_elements(bytes)),
            TypedArrayKind::Uint8 => Self::Uint8(bytes.to_vec()),
            TypedArrayKind::Uint8Clamped => Self::Uint8Clamped(bytes.to_vec()),
            TypedArrayKind::Int16 => Self::Int16(decode_elements(bytes)),
            TypedArrayKind::Uint16 => Self::Uint16(decode_elements(bytes)),
            TypedArrayKind::Int32 => Self::Int32(decode_elements(bytes)),
            TypedArrayKind::Uint32 => Self::Uint32(decode_elements(bytes)),
            TypedArrayKind::Float32 => Self::Float32(decode_elements(bytes)),
            TypedArrayKind::Float64 => Self::Float64(decode_elements(bytes)),
            TypedArrayKind::BigInt64 => Self::BigInt64(decode_elements(bytes)),
            TypedArrayKind::BigUint64 => Self::BigUint64(decode_elements(bytes)),
        })
    }
}

impl PartialEq for TypedArray {
    /// Element-wise, floats by bit pattern (as TS `toEqual` compares with `Object.is`).
    fn eq(&self, other: &Self) -> bool {
        self.kind() == other.kind() && self.to_bytes() == other.to_bytes()
    }
}

// --- markers ----------------------------------------------------------------------------------

/// What a JSON object of the wire is: a marker, or data whose keys must be unescaped.
enum Marked<'a> {
    Binary(TypedArray),
    BigInt(&'a str),
    Number(f64),
    Data,
}

fn is_bigint_digits(digits: &str) -> bool {
    let body = digits.strip_prefix('-').unwrap_or(digits);
    !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit())
}

fn special_number(name: &str) -> Option<f64> {
    match name {
        "NaN" => Some(f64::NAN),
        "Infinity" => Some(f64::INFINITY),
        "-Infinity" => Some(f64::NEG_INFINITY),
        "-0" => Some(-0.0),
        _ => None,
    }
}

/// Classifies an object of the wire by its keys and the string values of its marker keys
/// (TS `decodeValue`): the errors are the TS `SyntaxError` texts.
fn classify<'a>(
    keys: &[&'a str],
    string_of: impl Fn(&str) -> Option<&'a str>,
) -> std::result::Result<Marked<'a>, String> {
    let has = |k: &str| keys.contains(&k);
    if keys.len() == 2 && has("$bin") && has("b64") {
        let kind = string_of("$bin").and_then(TypedArrayKind::from_name);
        let b64 = string_of("b64");
        let (Some(kind), Some(b64)) = (kind, b64) else {
            return Err("malformed binary value".to_owned());
        };
        return from_base64(b64)
            .and_then(|bytes| TypedArray::from_bytes(kind, &bytes))
            .map(Marked::Binary)
            .ok_or_else(|| "malformed base64".to_owned());
    }
    if keys.len() == 1 && has("$big") {
        return match string_of("$big") {
            Some(d) if is_bigint_digits(d) => Ok(Marked::BigInt(d)),
            _ => Err("malformed bigint".to_owned()),
        };
    }
    if keys.len() == 1 && has("$num") {
        return string_of("$num")
            .and_then(special_number)
            .map(Marked::Number)
            .ok_or_else(|| "malformed number".to_owned());
    }
    if let Some(k) = keys
        .iter()
        .find(|k| k.starts_with('$') && !k.starts_with("$$"))
    {
        return Err(format!("unknown marker {k}"));
    }
    Ok(Marked::Data)
}

fn escape_key(key: &str) -> String {
    if key.starts_with('$') {
        format!("${key}")
    } else {
        key.to_owned()
    }
}

fn unescape_key(key: &str) -> String {
    key.strip_prefix('$')
        .filter(|rest| rest.starts_with('$'))
        .unwrap_or(key)
        .to_owned()
}

fn object_keys(map: &serde_json::Map<String, Value>) -> Vec<&str> {
    map.keys().map(String::as_str).collect()
}

fn string_in<'a>(map: &'a serde_json::Map<String, Value>) -> impl Fn(&str) -> Option<&'a str> {
    move |k| map.get(k).and_then(Value::as_str)
}

/// Checks every marker of a wire value (TS `decodeValue` without building the value): the error
/// is the TS text (`malformed binary value`, `malformed base64`, `malformed bigint`,
/// `malformed number`, `unknown marker $x`).
///
/// # Errors
///
/// The first malformed marker.
pub fn check_markers(value: &Value) -> std::result::Result<(), String> {
    match value {
        Value::Array(items) => items.iter().try_for_each(check_markers),
        Value::Object(map) => match classify(&object_keys(map), string_in(map))? {
            Marked::Data => map.values().try_for_each(check_markers),
            _ => Ok(()),
        },
        _ => Ok(()),
    }
}

/// `value` with every object key that starts with `$` escaped (`$x` -> `$$x`), recursively: the
/// wire form of plain JSON data.
pub fn escape_keys(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(escape_keys).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (escape_key(&k), escape_keys(v)))
                .collect(),
        ),
        other => other,
    }
}

/// Serialises plain JSON data in its wire form without copying it: every object key that starts
/// with `$` is escaped, recursively (what [`escape_keys`] returns).
struct Escaped<'a>(&'a Value);

impl Serialize for Escaped<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self.0 {
            Value::Array(items) => {
                let mut seq = serializer.serialize_seq(Some(items.len()))?;
                for item in items {
                    seq.serialize_element(&Escaped(item))?;
                }
                seq.end()
            }
            Value::Object(map) => {
                let mut out = serializer.serialize_map(Some(map.len()))?;
                for (k, v) in map {
                    out.serialize_entry(&escape_key(k), &Escaped(v))?;
                }
                out.end()
            }
            other => other.serialize(serializer),
        }
    }
}

/// The plain JSON data of a wire value: keys unescaped (`$$x` -> `$x`), recursively.
///
/// # Errors
///
/// A marker (binary data, special numbers and bigints are not plain JSON) or an unknown marker.
pub fn unescape_keys(value: Value) -> std::result::Result<Value, String> {
    match value {
        Value::Array(items) => items
            .into_iter()
            .map(unescape_keys)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(Value::Array),
        Value::Object(map) => {
            match classify(&object_keys(&map), string_in(&map))? {
                Marked::Data => {}
                _ => return Err("a marker is not plain JSON".to_owned()),
            }
            map.into_iter()
                .map(|(k, v)| unescape_keys(v).map(|v| (unescape_key(&k), v)))
                .collect::<std::result::Result<serde_json::Map<_, _>, _>>()
                .map(Value::Object)
        }
        other => Ok(other),
    }
}

// --- JsonValue --------------------------------------------------------------------------------

/// Free-form data on the wire (TS `z.unknown()`, `jsonValueSchema`, `z.record` keyed by data):
/// a JSON value that may also hold what the TS codec can carry (binary data, special numbers,
/// bigints).
///
/// Its serde form is the wire form: keys starting with `$` are escaped, binary data and odd
/// numbers are markers, and deserialising refuses unknown or malformed markers. Object keys are
/// kept sorted (the TS codec keeps insertion order; `serde_json` has no ordered map here).
/// Numbers are `f64` as in TS: integral values are written without a fraction (`1`, not `1.0`).
#[derive(Debug, Clone, Default)]
pub enum JsonValue {
    /// `null` (TS `undefined` inside arrays becomes `null`, as in `JSON.stringify`).
    #[default]
    Null,
    /// A boolean.
    Bool(bool),
    /// A number, including `NaN`, the infinities and `-0`.
    Number(f64),
    /// A TS bigint, as its decimal digits (optionally negative).
    BigInt(String),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<JsonValue>),
    /// An object (keys unescaped).
    Object(BTreeMap<String, JsonValue>),
    /// A TS typed array.
    Binary(TypedArray),
}

impl PartialEq for JsonValue {
    /// Structural equality with numbers compared by `Object.is` (TS `toEqual`): `NaN` equals
    /// `NaN`, `-0` does not equal `0`.
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Null, Self::Null) => true,
            (Self::Bool(a), Self::Bool(b)) => a == b,
            (Self::Number(a), Self::Number(b)) => {
                (a.is_nan() && b.is_nan()) || a.to_bits() == b.to_bits()
            }
            (Self::BigInt(a), Self::BigInt(b)) | (Self::String(a), Self::String(b)) => a == b,
            (Self::Array(a), Self::Array(b)) => a == b,
            (Self::Object(a), Self::Object(b)) => a == b,
            (Self::Binary(a), Self::Binary(b)) => a == b,
            _ => false,
        }
    }
}

impl JsonValue {
    /// An object from `(key, value)` pairs.
    pub fn object<K: Into<String>>(entries: impl IntoIterator<Item = (K, Self)>) -> Self {
        Self::Object(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    /// The value as plain `serde_json` (unescaped keys): special numbers become `null` (as
    /// `JSON.stringify` writes them), bigints their digits as a string and binary data an array
    /// of its element values.
    pub fn to_serde(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(*b),
            Self::Number(n) => number_value(*n).unwrap_or(Value::Null),
            Self::BigInt(d) | Self::String(d) => Value::String(d.clone()),
            Self::Array(items) => Value::Array(items.iter().map(Self::to_serde).collect()),
            Self::Object(map) => {
                Value::Object(map.iter().map(|(k, v)| (k.clone(), v.to_serde())).collect())
            }
            Self::Binary(array) => binary_as_numbers(array),
        }
    }

    /// The member `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(map) => map.get(key),
            _ => None,
        }
    }

    /// The string, if this is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// The number, if this is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }
}

fn binary_as_numbers(array: &TypedArray) -> Value {
    fn nums<T: Copy + Into<f64>>(v: &[T]) -> Value {
        Value::Array(
            v.iter()
                .map(|&x| number_value(x.into()).unwrap_or(Value::Null))
                .collect(),
        )
    }
    match array {
        TypedArray::Int8(v) => nums(v),
        TypedArray::Uint8(v) | TypedArray::Uint8Clamped(v) => nums(v),
        TypedArray::Int16(v) => nums(v),
        TypedArray::Uint16(v) => nums(v),
        TypedArray::Int32(v) => nums(v),
        TypedArray::Uint32(v) => nums(v),
        TypedArray::Float32(v) => nums(v),
        TypedArray::Float64(v) => nums(v),
        TypedArray::BigInt64(v) => Value::Array(v.iter().map(|x| Value::from(*x)).collect()),
        TypedArray::BigUint64(v) => Value::Array(v.iter().map(|x| Value::from(*x)).collect()),
    }
}

/// The largest integer a JS number holds exactly (`Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// `n` as a JSON number written as JS writes it (integral values without a fraction); `None` for
/// the values JSON cannot hold (`NaN`, the infinities, `-0`).
#[expect(
    clippy::cast_possible_truncation,
    reason = "guarded: an integral value within the safe-integer range converts exactly"
)]
fn number_value(n: f64) -> Option<Value> {
    if !n.is_finite() || (n == 0.0 && n.is_sign_negative()) {
        return None;
    }
    if n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER {
        return Some(Value::from(n as i64));
    }
    serde_json::Number::from_f64(n).map(Value::Number)
}

fn special_name(n: f64) -> &'static str {
    if n.is_nan() {
        "NaN"
    } else if n == f64::INFINITY {
        "Infinity"
    } else if n == f64::NEG_INFINITY {
        "-Infinity"
    } else {
        "-0"
    }
}

fn serialize_number<S: Serializer>(n: f64, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    if let Some(v) = number_value(n) {
        return v.serialize(serializer);
    }
    let mut map = serializer.serialize_map(Some(1))?;
    map.serialize_entry("$num", special_name(n))?;
    map.end()
}

fn serialize_binary<S: Serializer>(
    kind: TypedArrayKind,
    bytes: &[u8],
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    let mut map = serializer.serialize_map(Some(2))?;
    map.serialize_entry("$bin", kind.name())?;
    map.serialize_entry("b64", &to_base64(bytes))?;
    map.end()
}

impl Serialize for JsonValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(b) => serializer.serialize_bool(*b),
            Self::Number(n) => serialize_number(*n, serializer),
            Self::BigInt(digits) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("$big", digits)?;
                map.end()
            }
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
                    map.serialize_entry(&escape_key(k), v)?;
                }
                map.end()
            }
            Self::Binary(array) => serialize_binary(array.kind(), &array.to_bytes(), serializer),
        }
    }
}

struct JsonValueVisitor;

impl<'de> Visitor<'de> for JsonValueVisitor {
    type Value = JsonValue;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::Null)
    }

    fn visit_none<E: de::Error>(self) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> std::result::Result<JsonValue, D::Error> {
        JsonValue::deserialize(d)
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::Bool(v))
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "JSON numbers are JS numbers (f64) on the wire"
    )]
    fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::Number(v as f64))
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "JSON numbers are JS numbers (f64) on the wire"
    )]
    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::Number(v as f64))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::Number(v))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::String(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<JsonValue, E> {
        Ok(JsonValue::String(v))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<JsonValue, A::Error> {
        let mut items = Vec::with_capacity(seq.size_hint().unwrap_or(0).min(4096));
        while let Some(item) = seq.next_element::<JsonValue>()? {
            items.push(item);
        }
        Ok(JsonValue::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<JsonValue, A::Error> {
        let mut entries: Vec<(String, JsonValue)> = Vec::new();
        while let Some((k, v)) = map.next_entry::<String, JsonValue>()? {
            entries.push((k, v));
        }
        let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
        let string_of = |key: &str| {
            entries
                .iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, v)| v.as_str())
        };
        match classify(&keys, string_of).map_err(de::Error::custom)? {
            Marked::Binary(array) => Ok(JsonValue::Binary(array)),
            Marked::BigInt(digits) => Ok(JsonValue::BigInt(digits.to_owned())),
            Marked::Number(n) => Ok(JsonValue::Number(n)),
            Marked::Data => Ok(JsonValue::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (unescape_key(&k), v))
                    .collect(),
            )),
        }
    }
}

impl<'de> Deserialize<'de> for JsonValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_any(JsonValueVisitor)
    }
}

impl From<Value> for JsonValue {
    /// Plain `serde_json` data (unescaped keys).
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(b),
            Value::Number(n) => Self::Number(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => Self::String(s),
            Value::Array(items) => Self::Array(items.into_iter().map(Self::from).collect()),
            Value::Object(map) => {
                Self::Object(map.into_iter().map(|(k, v)| (k, v.into())).collect())
            }
        }
    }
}

impl From<&str> for JsonValue {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<String> for JsonValue {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<f64> for JsonValue {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<i64> for JsonValue {
    #[expect(
        clippy::cast_precision_loss,
        reason = "JSON numbers are JS numbers (f64) on the wire"
    )]
    fn from(value: i64) -> Self {
        Self::Number(value as f64)
    }
}

impl From<bool> for JsonValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<TypedArray> for JsonValue {
    fn from(value: TypedArray) -> Self {
        Self::Binary(value)
    }
}

// --- serde helpers for typed fields -----------------------------------------------------------

/// Serde helper for a binary column (TS typed array) held as a `Vec` of a [`BinElement`]:
/// `#[serde(with = "gitaverse_api::wire::bin")]`. Written as
/// `{"$bin": "Uint32Array", "b64": "..."}`; reading accepts only that marker with the field's
/// own array type (TS `z.instanceof(Uint32Array)`).
pub mod bin {
    use super::{BinElement, decode_elements, encode_elements, from_base64, serialize_binary};
    use serde::de::{self, MapAccess, Visitor};
    use serde::{Deserializer, Serializer};
    use std::fmt;
    use std::marker::PhantomData;

    /// Writes the marker.
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<T: BinElement, S: Serializer>(
        items: &[T],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serialize_binary(T::KIND, &encode_elements(items), serializer)
    }

    struct BinVisitor<T>(PhantomData<T>);

    impl<'de, T: BinElement> Visitor<'de> for BinVisitor<T> {
        type Value = Vec<T>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "a {} binary marker", T::KIND.name())
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Vec<T>, A::Error> {
            let mut name: Option<String> = None;
            let mut b64: Option<String> = None;
            while let Some(key) = map.next_key::<String>()? {
                match key.as_str() {
                    "$bin" if name.is_none() => name = Some(map.next_value()?),
                    "b64" if b64.is_none() => b64 = Some(map.next_value()?),
                    other => {
                        return Err(de::Error::custom(format!(
                            "unexpected key {other} in a binary value"
                        )));
                    }
                }
            }
            let (Some(name), Some(b64)) = (name, b64) else {
                return Err(de::Error::custom("malformed binary value"));
            };
            if name != T::KIND.name() {
                return Err(de::Error::custom(format!(
                    "expected {}, got {name}",
                    T::KIND.name()
                )));
            }
            let bytes = from_base64(&b64).ok_or_else(|| de::Error::custom("malformed base64"))?;
            if bytes.len() % T::KIND.width() != 0 {
                return Err(de::Error::custom("malformed base64"));
            }
            Ok(decode_elements(&bytes))
        }
    }

    /// Reads the marker.
    ///
    /// # Errors
    ///
    /// Anything but a well-formed marker of the field's array type.
    pub fn deserialize<'de, T: BinElement, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<T>, D::Error> {
        deserializer.deserialize_map(BinVisitor(PhantomData))
    }
}

/// Serde helper for an `f64` field: integral values are written as JS writes them (`1`, not
/// `1.0`) and `NaN`, the infinities and `-0` as `$num` markers;
/// `#[serde(with = "gitaverse_api::wire::num")]`.
pub mod num {
    use super::{JsonValue, serialize_number};
    use serde::{Deserialize, Deserializer, Serializer, de};

    /// Writes the number.
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<S: Serializer>(n: &f64, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_number(*n, serializer)
    }

    /// Reads a number or a `$num` marker.
    ///
    /// # Errors
    ///
    /// Anything else.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
        match JsonValue::deserialize(deserializer)? {
            JsonValue::Number(n) => Ok(n),
            _ => Err(de::Error::custom("expected a number")),
        }
    }
}

/// Serde helper for a free-form JSON object held as a `serde_json` map (error details):
/// keys starting with `$` are escaped when written and unescaped when read, and markers are
/// refused (the data is plain JSON); `#[serde(with = "gitaverse_api::wire::json_object")]`.
pub mod json_object {
    use super::{Escaped, escape_key, unescape_keys};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serializer, de};
    use serde_json::{Map, Value};

    /// Writes the object with escaped keys.
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<S: Serializer>(
        map: &Map<String, Value>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_map(Some(map.len()))?;
        for (k, v) in map {
            out.serialize_entry(&escape_key(k), &Escaped(v))?;
        }
        out.end()
    }

    /// Reads an object and unescapes its keys.
    ///
    /// # Errors
    ///
    /// Not an object, or a marker inside.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Map<String, Value>, D::Error> {
        match Map::<String, Value>::deserialize(deserializer) {
            Ok(map) => match unescape_keys(Value::Object(map)).map_err(de::Error::custom)? {
                Value::Object(map) => Ok(map),
                _ => Err(de::Error::custom("expected an object")),
            },
            Err(e) => Err(e),
        }
    }
}

/// Serde helper for an optional free-form JSON object ([`json_object`] inside an `Option`);
/// pair it with `#[serde(default, skip_serializing_if = "Option::is_none")]`.
pub mod opt_json_object {
    use serde::{Deserialize, Deserializer, Serializer};
    use serde_json::{Map, Value};

    #[derive(serde::Deserialize)]
    struct Wrapped(#[serde(with = "super::json_object")] Map<String, Value>);

    /// Writes the object (or `null`).
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<S: Serializer>(
        map: &Option<Map<String, Value>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match map {
            Some(map) => super::json_object::serialize(map, serializer),
            None => serializer.serialize_none(),
        }
    }

    /// Reads an optional object.
    ///
    /// # Errors
    ///
    /// Not an object, or a marker inside.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Map<String, Value>>, D::Error> {
        Option::<Wrapped>::deserialize(deserializer).map(|w| w.map(|w| w.0))
    }
}

/// Serde helper for a free-form JSON object held as a `BTreeMap<String, serde_json::Value>`
/// (message parameters, warning details): [`json_object`] for a `BTreeMap`. Keys starting with
/// `$` are escaped at every depth when written and unescaped when read, and markers are
/// refused (the data is plain JSON); `#[serde(with = "gitaverse_api::wire::json_map")]`.
pub mod json_map {
    use std::collections::BTreeMap;

    use serde::{Deserializer, Serializer};
    use serde_json::{Map, Value};

    /// Writes the object with escaped keys.
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<S: Serializer>(
        map: &BTreeMap<String, Value>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut out = serializer.serialize_map(Some(map.len()))?;
        for (k, v) in map {
            out.serialize_entry(&super::escape_key(k), &super::Escaped(v))?;
        }
        out.end()
    }

    /// Reads an object and unescapes its keys.
    ///
    /// # Errors
    ///
    /// Not an object, or a marker inside.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, Value>, D::Error> {
        let map: Map<String, Value> = super::json_object::deserialize(deserializer)?;
        Ok(map.into_iter().collect())
    }
}

/// Serde helper for an optional free-form JSON object held as a `BTreeMap` ([`json_map`]
/// inside an `Option`); pair it with `#[serde(default, skip_serializing_if =
/// "Option::is_none")]`.
pub mod opt_json_map {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serializer};
    use serde_json::Value;

    #[derive(Deserialize)]
    struct Wrapped(#[serde(with = "super::json_map")] BTreeMap<String, Value>);

    /// Writes the object (or `null`).
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<S: Serializer>(
        map: &Option<BTreeMap<String, Value>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match map {
            Some(map) => super::json_map::serialize(map, serializer),
            None => serializer.serialize_none(),
        }
    }

    /// Reads an optional object.
    ///
    /// # Errors
    ///
    /// Not an object, or a marker inside.
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<BTreeMap<String, Value>>, D::Error> {
        Option::<Wrapped>::deserialize(deserializer).map(|w| w.map(|w| w.0))
    }
}

/// Serde helper for a map keyed by data (TS `z.record(...)`) held as a `BTreeMap<String, V>`:
/// keys starting with `$` are escaped when written and unescaped when read, and a key that is
/// an unknown marker is refused; `#[serde(with = "gitaverse_api::wire::keyed")]`.
pub mod keyed {
    use std::collections::BTreeMap;
    use std::fmt;
    use std::marker::PhantomData;

    use serde::de::{self, MapAccess, Visitor};
    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::{escape_key, unescape_key};

    /// Writes the map with escaped keys.
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<V: Serialize, S: Serializer>(
        map: &BTreeMap<String, V>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_map(Some(map.len()))?;
        for (k, v) in map {
            out.serialize_entry(&escape_key(k), v)?;
        }
        out.end()
    }

    struct KeyedVisitor<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for KeyedVisitor<V> {
        type Value = BTreeMap<String, V>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                if key.starts_with('$') && !key.starts_with("$$") {
                    return Err(de::Error::custom(format!("unknown marker {key}")));
                }
                let value = map.next_value::<V>()?;
                out.insert(unescape_key(&key), value);
            }
            Ok(out)
        }
    }

    /// Reads the map and unescapes its keys.
    ///
    /// # Errors
    ///
    /// Not an object, an unknown marker key, or a value of the wrong type.
    pub fn deserialize<'de, V: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, V>, D::Error> {
        deserializer.deserialize_map(KeyedVisitor(PhantomData))
    }
}

/// Serde helper for an optional map keyed by data ([`keyed`] inside an `Option`); pair it with
/// `#[serde(default, skip_serializing_if = "Option::is_none")]`.
pub mod opt_keyed {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Deserialize)]
    #[serde(bound(deserialize = "V: Deserialize<'de>"))]
    struct Wrapped<V>(#[serde(with = "super::keyed")] BTreeMap<String, V>);

    /// Writes the map (or `null`).
    ///
    /// # Errors
    ///
    /// The serializer's errors.
    pub fn serialize<V: Serialize, S: Serializer>(
        map: &Option<BTreeMap<String, V>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match map {
            Some(map) => super::keyed::serialize(map, serializer),
            None => serializer.serialize_none(),
        }
    }

    /// Reads an optional map.
    ///
    /// # Errors
    ///
    /// See [`keyed`](super::keyed).
    pub fn deserialize<'de, V: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<BTreeMap<String, V>>, D::Error> {
        Option::<Wrapped<V>>::deserialize(deserializer).map(|w| w.map(|w| w.0))
    }
}

/// Serde helper for a zod `.optional()` member that is not `.nullable()`: an absent key is
/// `None`, `null` is refused as zod refuses it (serde alone reads `null` as `None`). Use with
/// `#[serde(default, skip_serializing_if = "Option::is_none", deserialize_with =
/// "gitaverse_api::wire::present")]`; `default` keeps the key optional.
///
/// # Errors
///
/// `null`, or what `T` refuses.
pub fn present<'de, D, T>(deserializer: D) -> std::result::Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// [`present`] for a map keyed by data ([`keyed`]): `null` is refused. Pair it with
/// `serialize_with = "gitaverse_api::wire::opt_keyed::serialize"`, `default` and
/// `skip_serializing_if = "Option::is_none"`.
///
/// # Errors
///
/// `null`, or see [`keyed`].
pub fn present_keyed<'de, D, V>(
    deserializer: D,
) -> std::result::Result<Option<BTreeMap<String, V>>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    keyed::deserialize(deserializer).map(Some)
}

// --- JavaScript number text -------------------------------------------------------------------

/// The text JavaScript writes for the finite number `n` (ECMAScript `Number::toString(10)`, what
/// `JSON.stringify` writes): the shortest digits that read back as `n`, in decimal notation from
/// `0.000001` up to (excluding) `1e21` and in exponent notation (`1e+21`, `1.5e-7`) outside it. `-0`
/// is `0`; `NaN` and the infinities are their JS names (JSON cannot hold them: the codec writes
/// `$num` markers instead).
pub fn js_number_text(n: f64) -> String {
    if n.is_nan() {
        return "NaN".to_owned();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if n == 0.0 {
        return "0".to_owned();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    // Rust writes the shortest round-trip digits too: `d[.ddd]e<exp>`.
    let exponential = format!("{:e}", n.abs());
    let (mantissa, exp) = exponential.split_once('e').unwrap_or((&exponential, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    // The decimal point sits after `point` digits (ECMAScript's `n`).
    let point = exp.parse::<i64>().unwrap_or(0) + 1;
    let zeros = |count: i64| "0".repeat(usize::try_from(count).unwrap_or(0));
    let body = if k <= point && point <= 21 {
        format!("{digits}{}", zeros(point - k))
    } else if 0 < point && point <= 21 {
        let (int, frac) = digits.split_at(usize::try_from(point).unwrap_or(0));
        format!("{int}.{frac}")
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", zeros(-point))
    } else {
        let e = point - 1;
        let e_sign = if e < 0 { '-' } else { '+' };
        let (first, rest) = digits.split_at(1);
        if rest.is_empty() {
            format!("{first}e{e_sign}{}", e.abs())
        } else {
            format!("{first}.{rest}e{e_sign}{}", e.abs())
        }
    };
    format!("{sign}{body}")
}

/// A `serde_json` formatter that writes floating-point numbers as JavaScript does
/// ([`js_number_text`]); integers are written exactly, as before.
#[derive(Debug, Clone, Copy, Default)]
struct JsFormatter;

impl serde_json::ser::Formatter for JsFormatter {
    fn write_f64<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: f64,
    ) -> std::io::Result<()> {
        if value.is_finite() {
            writer.write_all(js_number_text(value).as_bytes())
        } else {
            // Not JSON (serde_json writes `null` for these); the wire helpers never produce them.
            writer.write_all(b"null")
        }
    }

    fn write_f32<W: ?Sized + std::io::Write>(
        &mut self,
        writer: &mut W,
        value: f32,
    ) -> std::io::Result<()> {
        self.write_f64(writer, f64::from(value))
    }
}

/// The JSON text of `value` with numbers written as `JSON.stringify` writes them
/// ([`js_number_text`]): `9007199254740992`, `100000000000000000000`, `0.000001` and `1e+21`
/// where `serde_json` writes `9007199254740992.0`, `1e20`, `1e-6` and `1e21`. The text of an
/// envelope ([`envelope_to_json`]) is written this way.
///
/// # Errors
///
/// The serde error of `value`.
pub fn to_js_json<T: Serialize + ?Sized>(
    value: &T,
) -> std::result::Result<String, serde_json::Error> {
    let mut out = Vec::with_capacity(128);
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, JsFormatter);
    value.serialize(&mut serializer)?;
    // The formatter writes only UTF-8 (serde_json's strings and ASCII numbers).
    String::from_utf8(out).map_err(|e| serde::ser::Error::custom(e.to_string()))
}

// --- the envelope codec -----------------------------------------------------------------------

fn parse_error(reason: impl Into<String>) -> AppError {
    let reason = reason.into();
    AppError::new(
        ErrorCode::ParseError,
        Message::new("error.api.json", "Malformed API frame: {reason}.")
            .with_param("reason", reason),
    )
}

/// The JSON text of `envelope` (TS `envelopeToJson`): typed payloads are serialised with their
/// wire helpers, JSON payloads written as they are, numbers as `JSON.stringify` writes them
/// ([`to_js_json`]).
///
/// # Errors
///
/// `InvalidArgument` (`error.api.sendFailed`) when a payload cannot be serialised (a map with
/// non-string keys, a failing `Serialize`): the frame cannot cross a text boundary.
pub fn envelope_to_json(envelope: &Envelope) -> Result<String> {
    to_js_json(envelope).map_err(|e| {
        AppError::new(
            ErrorCode::InvalidArgument,
            Message::new("error.api.sendFailed", "The request could not be sent."),
        )
        .with_cause_message(e.to_string())
    })
}

/// Parses JSON text produced by [`envelope_to_json`] (TS `envelopeFromJson`). Payloads stay in
/// their wire form ([`Payload::Json`](crate::Payload::Json)); the receiver decodes them into
/// their types.
///
/// # Errors
///
/// `ParseError` (`error.api.json`, with the reason) for text that is not JSON, contains a
/// malformed or unknown marker, or is not an envelope.
pub fn envelope_from_json(text: &str) -> Result<Envelope> {
    let value: Value = serde_json::from_str(text).map_err(|e| parse_error(e.to_string()))?;
    check_markers(&value).map_err(parse_error)?;
    if !crate::envelope::is_envelope(&value) {
        return Err(parse_error("not an envelope"));
    }
    serde_json::from_value(value).map_err(|_| parse_error("not an envelope"))
}

/// The JSON codec (TS `wireJson`): [`envelope_to_json`] and [`envelope_from_json`].
#[derive(Debug, Clone, Copy, Default)]
pub struct WireJson;

impl WireJson {
    /// [`envelope_to_json`].
    ///
    /// # Errors
    ///
    /// See [`envelope_to_json`].
    pub fn encode(self, envelope: &Envelope) -> Result<String> {
        envelope_to_json(envelope)
    }

    /// [`envelope_from_json`].
    ///
    /// # Errors
    ///
    /// See [`envelope_from_json`].
    pub fn decode(self, text: &str) -> Result<Envelope> {
        envelope_from_json(text)
    }
}

/// Decodes a wire-form JSON value into `T` (the receiver's side of a text boundary). As in zod,
/// a struct or a tagged union is read from a JSON object only, never from an array of
/// positional fields.
///
/// # Errors
///
/// The serde error.
pub fn from_wire<T: DeserializeOwned>(value: Value) -> std::result::Result<T, serde_json::Error> {
    crate::strict::from_value(value)
}

/// The wire-form JSON value of `value`.
///
/// # Errors
///
/// The serde error.
pub fn to_wire<T: Serialize + ?Sized>(value: &T) -> std::result::Result<Value, serde_json::Error> {
    serde_json::to_value(value)
}
