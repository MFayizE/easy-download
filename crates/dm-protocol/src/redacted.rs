use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Constant placeholder emitted whenever a redacted value is formatted or
/// serialized via default `Serialize`.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// Wrapper type that makes accidental leakage of credentials, tokens, cookies,
/// or proxy passwords unrepresentable in `Debug`, `Display`, error chains, and
/// default `Serialize` outputs.
///
/// Inner values can only be accessed through the explicitly audited
/// [`Redacted::expose_secret`] or [`Redacted::into_inner`] accessors, or via
/// field-level `#[serde(with = "crate::redacted::wire_secret*")]` annotations on
/// outbound authenticated IPC request payloads.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Redacted<T>(T);

impl<T> Redacted<T> {
    /// Wraps a sensitive value.
    pub const fn new(secret: T) -> Self {
        Self(secret)
    }

    /// Explicitly exposes a shared reference to the inner secret.
    ///
    /// Call sites MUST avoid logging, persisting to SQLite, or embedding the
    /// returned value in user-facing error messages.
    pub const fn expose_secret(&self) -> &T {
        &self.0
    }

    /// Consumes the wrapper and returns the inner secret.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Redacted<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED_PLACEHOLDER)
    }
}

impl<T> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED_PLACEHOLDER)
    }
}

/// Safe-by-default `Serialize`: emits `"[REDACTED]"` so accidental JSON
/// serialization of any struct containing `Redacted<T>` never leaks secrets.
impl<T> Serialize for Redacted<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(REDACTED_PLACEHOLDER)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Redacted<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        T::deserialize(deserializer).map(Self)
    }
}

/// Explicit opt-in serde helpers for authenticated IPC request payloads that
/// intentionally transmit a required secret from a trusted local client to `downdeck-daemon`.
pub mod wire_secret {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Redacted;

    pub fn serialize<S, T>(value: &Redacted<T>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
    {
        value.expose_secret().serialize(serializer)
    }

    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Redacted<T>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        T::deserialize(deserializer).map(Redacted::new)
    }
}

/// Explicit opt-in serde helpers for authenticated IPC request payloads that
/// intentionally transmit secrets from a trusted local client to `downdeck-daemon`.
pub mod wire_secret_opt {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Redacted;

    pub fn serialize<S, T>(value: &Option<Redacted<T>>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        T: Serialize,
    {
        match value {
            Some(secret) => serializer.serialize_some(secret.expose_secret()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D, T>(deserializer: D) -> Result<Option<Redacted<T>>, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de>,
    {
        Option::<T>::deserialize(deserializer).map(|opt| opt.map(Redacted::new))
    }
}

/// Explicit opt-in serde helpers for `BTreeMap<String, Redacted<String>>`
/// header maps on authenticated IPC request payloads.
pub mod wire_secret_map {
    use std::collections::BTreeMap;

    use serde::ser::SerializeMap;
    use serde::{Deserialize, Deserializer, Serializer};

    use super::Redacted;

    pub fn serialize<S>(
        map: &BTreeMap<String, Redacted<String>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut ser_map = serializer.serialize_map(Some(map.len()))?;
        for (k, v) in map {
            ser_map.serialize_entry(k, v.expose_secret())?;
        }
        ser_map.end()
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<BTreeMap<String, Redacted<String>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = BTreeMap::<String, String>::deserialize(deserializer)?;
        Ok(raw
            .into_iter()
            .map(|(k, v)| (k, Redacted::new(v)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::{REDACTED_PLACEHOLDER, Redacted};

    #[test]
    fn debug_display_and_default_serialize_redact_inner_secret() {
        let secret = Redacted::new("super-secret-bearer-token-123".to_owned());

        assert_eq!(format!("{secret:?}"), REDACTED_PLACEHOLDER);
        assert_eq!(format!("{secret}"), REDACTED_PLACEHOLDER);
        assert!(!format!("{secret:?}").contains("super-secret"));

        let json = serde_json::to_string(&secret).expect("serialize redacted");
        assert_eq!(json, "\"[REDACTED]\"");
        assert!(!json.contains("super-secret"));

        assert_eq!(secret.expose_secret(), "super-secret-bearer-token-123");
    }

    #[test]
    fn deserialize_captures_secret_into_redacted_wrapper() {
        let parsed: Redacted<String> =
            serde_json::from_str("\"cookie-session-xyz\"").expect("deserialize redacted");
        assert_eq!(format!("{parsed}"), REDACTED_PLACEHOLDER);
        assert_eq!(parsed.expose_secret(), "cookie-session-xyz");
    }
}
