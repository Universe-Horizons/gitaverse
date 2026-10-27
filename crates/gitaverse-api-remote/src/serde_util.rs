//! serde helpers for the zod shapes serde does not express by itself (rust-coding-standards.md
//! §13.5, §14.4): `.optional()` that refuses `null`, `.nullable()` that requires its key, and
//! `.nullable().optional()` that keeps absent and `null` apart.

use serde::{Deserialize, Deserializer};

/// `.optional()` (not nullable): a missing key is `None`, `null` is refused (zod rejects it).
/// Use with `#[serde(default, deserialize_with = "crate::serde_util::present")]`.
pub(crate) fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// `.nullable()` (required key): `null` is `None`, a missing key is refused. Use with
/// `#[serde(deserialize_with = "crate::serde_util::required")]` (without `default`, so serde does
/// not treat the `Option` field as optional).
pub(crate) fn required<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

/// `.nullable().optional()`: absent is `None`, `null` is `Some(None)`. Use with
/// `#[serde(default, deserialize_with = "crate::serde_util::nullable", skip_serializing_if =
/// "Option::is_none")]`.
#[expect(
    clippy::option_option,
    reason = "absent, null and a value are three wire states (zod `.nullable().optional()`)"
)]
pub(crate) fn nullable<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// An optional `f64` written as JS writes numbers ([`gitaverse_api::wire::num`]); pair it with
/// `#[serde(default, skip_serializing_if = "Option::is_none")]`.
pub(crate) mod opt_num {
    use serde::{Deserialize, Deserializer, Serializer};

    #[derive(Deserialize)]
    struct Wrapped(#[serde(with = "gitaverse_api::wire::num")] f64);

    #[expect(clippy::ref_option, reason = "the signature serde's `with` requires")]
    pub(crate) fn serialize<S: Serializer>(n: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
        match n {
            Some(n) => gitaverse_api::wire::num::serialize(n, s),
            None => s.serialize_none(),
        }
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
        Wrapped::deserialize(d).map(|w| Some(w.0))
    }
}
