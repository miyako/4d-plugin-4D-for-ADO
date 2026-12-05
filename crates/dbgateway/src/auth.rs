//! Token authentication. Tokens are stored only as SHA-256 hashes.

use sha2::{Digest, Sha256};

pub fn hash_token(token: &str) -> String {
    let d = Sha256::digest(token.as_bytes());
    d.iter().map(|b| format!("{:02x}", b)).collect()
}

/// Constant-time comparison of equal-length byte strings.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut d = 0u8;
    for (x, y) in a.iter().zip(b) {
        d |= x ^ y;
    }
    d == 0
}

pub fn verify(token: &str, accepted_hashes: &[String]) -> bool {
    let h = hash_token(token);
    let mut ok = false;
    // Check every entry so that timing does not reveal which one matched.
    for a in accepted_hashes {
        ok |= ct_eq(h.as_bytes(), a.to_ascii_lowercase().as_bytes());
    }
    ok
}

/// 128-bit random identifier in hex.
pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    getrandom::getrandom(&mut b).expect("system random number generator unavailable");
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashing_and_verify() {
        let h = hash_token("abc");
        assert_eq!(h, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(verify("abc", &[h.to_uppercase()]));
        assert!(!verify("abd", &[h]));
        assert!(!verify("abc", &[]));
    }

    #[test]
    fn random_is_random() {
        assert_ne!(random_hex(16), random_hex(16));
        assert_eq!(random_hex(16).len(), 32);
    }
}
