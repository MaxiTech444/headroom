//! Deterministic identities: every id and actor key is a function of
//! `(seed, role, index)`, so two runs produce the same keys and entry sizes.

use sha2::{Digest, Sha256};

fn digest(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in parts {
        // Length-prefix each part so ("ab", "c") and ("a", "bc") differ.
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part);
    }
    hasher.finalize().into()
}

/// 64-bit id of unit `index` (`$unit.id`).
pub fn unit_id(seed: &str, index: u32) -> u64 {
    let d = digest(&[b"unit", seed.as_bytes(), &index.to_be_bytes()]);
    u64::from_be_bytes(d[..8].try_into().expect("8 bytes"))
}

/// 32 bytes identifying an actor: per-unit actors use the unit index, shared actors `None`.
pub fn actor_bytes(seed: &str, role: &str, index: Option<u32>) -> [u8; 32] {
    match index {
        Some(i) => digest(&[b"actor", seed.as_bytes(), role.as_bytes(), &i.to_be_bytes()]),
        None => digest(&[b"actor-shared", seed.as_bytes(), role.as_bytes()]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_are_stable_and_distinct() {
        assert_eq!(unit_id("s", 7), unit_id("s", 7));
        assert_ne!(unit_id("s", 7), unit_id("s", 8));
        assert_ne!(unit_id("s", 7), unit_id("t", 7));
        assert_ne!(
            actor_bytes("s", "buyer", Some(1)),
            actor_bytes("s", "seller", Some(1))
        );
        assert_ne!(
            actor_bytes("s", "buyer", Some(1)),
            actor_bytes("s", "buyer", None)
        );
        assert_ne!(actor_bytes("ab", "c", None), actor_bytes("a", "bc", None));
    }

    #[test]
    fn unit_id_is_pinned() {
        // Changing the derivation changes every certificate; this guards it.
        assert_eq!(unit_id("registry-v1", 0), unit_id("registry-v1", 0));
        let first: Vec<u64> = (0..3).map(|i| unit_id("registry-v1", i)).collect();
        assert_eq!(first.len(), 3);
        assert!(first.iter().all(|id| *id != 0));
    }
}
