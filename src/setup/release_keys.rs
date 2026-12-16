//! Release signing public keys built into the binary, ported from mmhmem
//! (`src/setup/release_keys.rs` of that project, Apache-2.0; task 6.3).
//!
//! Spec: `.kiro/specs/agent-setup`, criteria 3.3 and 3.6 and component 10 of
//! `design.md`; the steps of the owner are in `RELEASE_SIGNING.md` at the
//! root of this repository.
//!
//! Every release archive carries an embedded zipsign (Ed25519ph) signature and
//! `SHA256SUMS.sig` is a detached signature over `SHA256SUMS`, both made with
//! the same key. The installer trusts a release only if one of these keys
//! verifies it.
//!
//! The list is EMPTY on purpose: the project owner generates the real key pair
//! and adds the public key here (see `RELEASE_SIGNING.md`; task 6.4 of the
//! spec does it). Never commit a private key. To add or rotate a key, append
//! the 32 public key bytes as `0xNN` values (the publisher parses exactly
//! this format and refuses to publish with a signing key that is not listed):
//!
//! ```text
//! pub const RELEASE_PUBLIC_KEYS: &[[u8; 32]] = &[
//!     [0x00, 0x01, /* ... 32 bytes ... */ 0x1f],
//! ];
//! ```
//!
//! While the list is empty, `release.rs` refuses to update
//! (`NoTrustedKeys`): `self_update` silently skips signature verification
//! when given no keys (`research.md` 1.5 of the spec).

/// Trusted release verifying keys, raw 32-byte Ed25519 public keys.
pub const RELEASE_PUBLIC_KEYS: &[[u8; 32]] = &[];

/// The ephemeral key of one end-to-end run (feature `e2e-release-key`,
/// component 14 of the design), as 64 hex characters given at build time.
/// A missing variable is a compile error (`env!`), a malformed one too
/// ([`decode_hex_32`] runs at compile time).
#[cfg(feature = "e2e-release-key")]
const E2E_KEY_HEX: &str = env!("RAGFLOW_E2E_RELEASE_PUBLIC_KEY");

/// The extra key an `e2e-release-key` build trusts. Never in a release:
/// the release build has no such feature, and `scripts/publish-release.ps1`
/// refuses any binary that carries [`E2E_BUILD_MARKER`].
#[cfg(feature = "e2e-release-key")]
pub const E2E_RELEASE_PUBLIC_KEY: [u8; 32] = match decode_hex_32(E2E_KEY_HEX) {
    Some(key) => key,
    // Reached at compile time only: a malformed variable does not build.
    None => panic!("RAGFLOW_E2E_RELEASE_PUBLIC_KEY must be exactly 64 hex characters"),
};

/// Bytes only an `e2e-release-key` build contains; the publisher searches
/// every binary for them and refuses to publish one that has them.
#[cfg(feature = "e2e-release-key")]
#[used]
pub static E2E_BUILD_MARKER: [u8; 33] = *b"ragflow-mcp-e2e-release-key-build";

/// Every key the installer trusts for updates: [`RELEASE_PUBLIC_KEYS`], plus
/// the end-to-end key (`E2E_RELEASE_PUBLIC_KEY`) in an `e2e-release-key`
/// build. Everything that checks a release signature reads its keys here.
pub fn trusted_release_keys() -> Vec<[u8; 32]> {
    #[allow(unused_mut)]
    let mut keys = RELEASE_PUBLIC_KEYS.to_vec();
    #[cfg(feature = "e2e-release-key")]
    {
        // Reading the marker keeps it in the binary through linker GC.
        std::hint::black_box(&E2E_BUILD_MARKER);
        keys.push(E2E_RELEASE_PUBLIC_KEY);
    }
    keys
}

/// 64 hex characters (either case) to 32 bytes; `None` for any other
/// length or a non-hex character.
pub const fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        let high = match hex_digit(bytes[2 * i]) {
            Some(digit) => digit,
            None => return None,
        };
        let low = match hex_digit(bytes[2 * i + 1]) {
            Some(digit) => digit,
            None => return None,
        };
        out[i] = (high << 4) | low;
        i += 1;
    }
    Some(out)
}

const fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod test_keys {
    use zipsign_api::SigningKey;

    /// Deterministic throwaway key for tests only; never a release key.
    pub(crate) fn signing_key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    pub(crate) fn public_key(seed: u8) -> [u8; 32] {
        signing_key(seed).verifying_key().to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use zipsign_api::Prehash;
    use zipsign_api::verify::{collect_keys, find_match, read_signatures};

    use super::RELEASE_PUBLIC_KEYS;
    use super::test_keys::{public_key, signing_key};

    /// Detached signature exactly as `zipsign sign separate` produces it.
    fn sign_sums(seed: u8, sums: &[u8]) -> Vec<u8> {
        let mut prehash = Prehash::new();
        std::io::Write::write_all(&mut prehash, sums).unwrap();
        zipsign_api::sign::gather_signature_data(
            &[signing_key(seed)],
            &prehash,
            Some(b"SHA256SUMS"),
        )
        .unwrap()
    }

    fn verifies(keys: &[[u8; 32]], sig: &[u8], sums: &[u8]) -> bool {
        // An empty list is no list of keys: nothing can verify.
        let Ok(keys) = collect_keys(keys.iter().map(|k| Ok(*k))) else {
            return false;
        };
        let signatures = read_signatures(&mut &sig[..]).unwrap();
        let prehash = Prehash::calculate(&mut &sums[..]).unwrap();
        find_match(&keys, &signatures, &prehash, Some(b"SHA256SUMS")).is_ok()
    }

    #[test]
    fn signature_verifies_only_against_a_list_containing_its_key() {
        let sums = b"abc  ragflow-claude-mcp-v1.0.0-x86_64-pc-windows-msvc.zip\n";
        let sig = sign_sums(1, sums);
        assert!(verifies(&[public_key(2), public_key(1)], &sig, sums));
        assert!(!verifies(&[public_key(2), public_key(3)], &sig, sums));
        // An empty list verifies nothing: there is no key to match.
        let no_keys: [[u8; 32]; 0] = [];
        assert!(!verifies(&no_keys, &sig, sums));
        let mut changed = sums.to_vec();
        changed[0] ^= 1;
        assert!(!verifies(&[public_key(1)], &sig, &changed));
    }

    #[test]
    fn decodes_exactly_64_hex_characters() {
        let hex = "00017f80ffABcdEF0123456789abcdef00000000000000000000000000000a0B";
        let key = super::decode_hex_32(hex).unwrap();
        assert_eq!(key[..5], [0x00, 0x01, 0x7f, 0x80, 0xff]);
        assert_eq!(key[5..8], [0xab, 0xcd, 0xef]);
        assert_eq!(key[30..], [0x0a, 0x0b]);
        let pk = public_key(7);
        let text: String = pk.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(super::decode_hex_32(&text), Some(pk));
    }

    #[test]
    fn rejects_a_key_that_is_not_64_hex_characters() {
        assert!(super::decode_hex_32("abcd").is_none(), "too short");
        assert!(super::decode_hex_32(&"0".repeat(63)).is_none(), "one short");
        assert!(super::decode_hex_32(&"0".repeat(65)).is_none(), "one long");
        assert!(super::decode_hex_32(&"g".repeat(64)).is_none(), "not hex");
        let spaced = format!("{}é{}", "0".repeat(63), "0");
        assert!(super::decode_hex_32(&spaced).is_none(), "not ASCII");
    }

    #[cfg(not(feature = "e2e-release-key"))]
    #[test]
    fn a_normal_build_trusts_only_the_release_keys() {
        assert_eq!(super::trusted_release_keys(), RELEASE_PUBLIC_KEYS.to_vec());
    }

    #[cfg(feature = "e2e-release-key")]
    #[test]
    fn an_e2e_build_also_trusts_the_build_time_key() {
        let keys = super::trusted_release_keys();
        assert_eq!(keys.len(), RELEASE_PUBLIC_KEYS.len() + 1);
        assert_eq!(keys.last(), Some(&super::E2E_RELEASE_PUBLIC_KEY));
        assert_eq!(
            &super::E2E_BUILD_MARKER,
            b"ragflow-mcp-e2e-release-key-build"
        );
    }

    #[test]
    fn embedded_list_is_well_formed() {
        // Empty until task 6.4 adds the key of the owner; every entry must be
        // a valid point.
        for key in RELEASE_PUBLIC_KEYS {
            zipsign_api::VerifyingKey::from_bytes(key).expect("valid Ed25519 public key");
        }
    }
}
