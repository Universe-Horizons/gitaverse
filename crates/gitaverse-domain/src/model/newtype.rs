//! Boilerplate shared by the string newtypes (the TS branded strings).

/// Implements the common surface of a validated string newtype `$name(String)` whose inherent
/// `parse(&str) -> Result<Self>` is the only way to build it from outside the crate:
/// `as_str`, `into_string`, `Display`, `AsRef<str>`, `Borrow<str>`, comparisons with `str`,
/// `FromStr`, `TryFrom<&str>`, `TryFrom<String>`, `From<$name> for String`, and serde as a plain
/// string (deserialising validates through `parse`).
macro_rules! string_newtype {
    ($name:ident) => {
        impl $name {
            /// The validated text.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            /// Consumes the value, returning the validated text.
            pub fn into_string(self) -> String {
                self.0
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl ::std::convert::AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl ::std::borrow::Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl ::std::cmp::PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.0 == other
            }
        }

        impl ::std::cmp::PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.0 == *other
            }
        }

        impl ::std::cmp::PartialEq<$name> for &str {
            fn eq(&self, other: &$name) -> bool {
                *self == other.0
            }
        }

        impl ::std::str::FromStr for $name {
            type Err = ::gitaverse_kernel::AppError;

            fn from_str(s: &str) -> ::gitaverse_kernel::Result<Self> {
                Self::parse(s)
            }
        }

        impl ::std::convert::TryFrom<&str> for $name {
            type Error = ::gitaverse_kernel::AppError;

            fn try_from(s: &str) -> ::gitaverse_kernel::Result<Self> {
                Self::parse(s)
            }
        }

        impl ::std::convert::TryFrom<String> for $name {
            type Error = ::gitaverse_kernel::AppError;

            fn try_from(s: String) -> ::gitaverse_kernel::Result<Self> {
                Self::parse(&s)
            }
        }

        impl ::std::convert::From<$name> for String {
            fn from(value: $name) -> String {
                value.0
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(
                &self,
                serializer: S,
            ) -> ::std::result::Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(
                deserializer: D,
            ) -> ::std::result::Result<Self, D::Error> {
                let text = <String as ::serde::Deserialize>::deserialize(deserializer)?;
                Self::parse(&text).map_err(::serde::de::Error::custom)
            }
        }
    };
}

pub(crate) use string_newtype;
