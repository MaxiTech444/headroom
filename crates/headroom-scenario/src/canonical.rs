//! Canonical JSON and SHA-256 helpers shared by snapshots and certificates.
//!
//! The canonical form is compact JSON with object keys in sorted order.
//! `serde_json::Value` keeps objects in a `BTreeMap` (the `preserve_order`
//! feature is not enabled), so serializing a `Value` is already sorted.

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Hex-encoded SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Canonical JSON text of any serializable value.
pub fn canonical_json<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    let value = serde_json::to_value(value)?;
    serde_json::to_string(&value)
}

/// SHA-256 of the canonical JSON of `value` with the top-level `field` removed.
///
/// Used for self-hashing documents whose hash is stored inside them.
pub fn hash_without_field<T: Serialize>(
    value: &T,
    field: &str,
) -> Result<String, serde_json::Error> {
    let mut value = serde_json::to_value(value)?;
    if let Value::Object(map) = &mut value {
        map.remove(field);
    }
    Ok(sha256_hex(serde_json::to_string(&value)?.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_json_sorts_keys_at_every_level() {
        let value = json!({"b": 1, "a": {"z": true, "m": [3, {"y": 1, "x": 2}]}});
        assert_eq!(
            canonical_json(&value).unwrap(),
            r#"{"a":{"m":[3,{"x":2,"y":1}],"z":true},"b":1}"#
        );
    }

    #[test]
    fn hash_ignores_only_the_named_field() {
        let a = json!({"v": 1, "hash": "x"});
        let b = json!({"v": 1, "hash": "different"});
        let c = json!({"v": 2, "hash": "x"});
        assert_eq!(
            hash_without_field(&a, "hash").unwrap(),
            hash_without_field(&b, "hash").unwrap()
        );
        assert_ne!(
            hash_without_field(&a, "hash").unwrap(),
            hash_without_field(&c, "hash").unwrap()
        );
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
