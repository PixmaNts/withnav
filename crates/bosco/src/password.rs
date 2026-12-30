//! The owner's password: its limits, and the Argon2id hash that is all that is kept of it.

use anyhow::anyhow;
use argon2::password_hash::{Error, PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};

/// Characters, not bytes. There is no rule on which ones.
pub(crate) const MIN_CHARS: usize = 12;
pub(crate) const MAX_BYTES: usize = 1024;

/// OWASP's minimum for Argon2id: 19 MiB, two passes, one lane. A hash carries the figures it was
/// made with, so raising these leaves the stored one valid until the password is next changed.
const MEMORY_KIB: u32 = 19 * 1024;
const PASSES: u32 = 2;
const LANES: u32 = 1;

/// `password` hashed with a new salt, as a PHC string (`$argon2id$v=19$m=…,t=…,p=…$salt$hash`).
pub(crate) fn hash(password: &str) -> anyhow::Result<String> {
    let mut salt = [0; 16];
    getrandom::getrandom(&mut salt)
        .map_err(|error| anyhow!("credential randomness unavailable: {error}"))?;
    let params = Params::new(MEMORY_KIB, PASSES, LANES, None)
        .map_err(|error| anyhow!("Argon2 parameters refused: {error}"))?;
    let hashed = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_with_salt(password.as_bytes(), &salt)
        .map_err(|error| anyhow!("password not hashed: {error}"))?;
    Ok(hashed.to_string())
}

/// Whether `password` is the one behind `hash`, with the figures `hash` carries; an error when
/// `hash` is not one of ours.
pub(crate) fn verify(password: &str, hash: &str) -> anyhow::Result<bool> {
    match Argon2::default().verify_password(password.as_bytes(), hash) {
        Ok(()) => Ok(true),
        Err(Error::PasswordInvalid) => Ok(false),
        // Without the error's detail, which could quote the stored hash.
        Err(_) => Err(anyhow!("the stored password hash cannot be read")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given one password hashed twice
    // When the two hashes are read
    // Then both carry the figures they were made with and their own salt, and accept only it
    #[test]
    fn a_hash_carries_its_figures_and_its_own_salt() {
        let (first, second) = (
            hash("four words in here").unwrap(),
            hash("four words in here").unwrap(),
        );
        assert!(
            first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{first}"
        );
        assert_ne!(first, second);
        assert!(verify("four words in here", &first).unwrap());
        assert!(!verify("four words in there", &first).unwrap());
        assert!(!verify("", &first).unwrap());
    }

    // Given a hash made with other figures than today's
    // When a password is checked against it
    // Then the stored figures are used
    #[test]
    fn a_hash_made_with_other_figures_still_opens() {
        let other = Argon2::new(
            Algorithm::Argon2id,
            Version::V0x13,
            Params::new(64, 3, 1, None).unwrap(),
        )
        .hash_password_with_salt(b"an older password", b"0123456789abcdef")
        .unwrap()
        .to_string();
        assert!(other.contains("m=64,t=3,p=1"));
        assert!(verify("an older password", &other).unwrap());
        assert!(!verify("another password", &other).unwrap());
    }

    #[test]
    fn a_damaged_hash_is_an_error_that_does_not_quote_it() {
        for damaged in ["", "marker", "$argon2id$v=19$m=19456,t=2,p=1$marker"] {
            let error = verify("a password", damaged).unwrap_err().to_string();
            assert!(!error.contains("marker"), "{error}");
        }
    }
}
