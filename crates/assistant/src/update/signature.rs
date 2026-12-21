//! Minisign signature verification for release archives.
//!
//! A release archive is trusted only when its detached `.minisig` verifies against the owner's
//! public key embedded at build time from `crates/assistant/release.pub`. Both minisign
//! algorithms are accepted: the prehashed `ED` (Ed25519 over the BLAKE2b-512 of the file, the
//! default since minisign 0.8) and the legacy `Ed` (Ed25519 over the file's bytes). The global
//! signature covers the file signature and the trusted comment together, so a release's trusted
//! comment cannot be edited without the private key. Releases carry the trusted comment
//! `version:<version> target:<target> file:<archive name>` (release workflow and
//! `scripts/sign-assistant-release.sh`), so the version and target read from it are signed too.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signature, VerifyingKey};

/// The owner's release public key in minisign format, or the placeholder committed in its place.
const RELEASE_PUBLIC_KEY: &str = include_str!("../../release.pub");

const UNTRUSTED_PREFIX: &str = "untrusted comment:";
const TRUSTED_PREFIX: &str = "trusted comment: ";
const KEY_ALGORITHM: [u8; 2] = *b"Ed";
const PREHASHED_ALGORITHM: [u8; 2] = *b"ED";
const KEY_ID_LEN: usize = 8;
const PUBLIC_KEY_LEN: usize = 2 + KEY_ID_LEN + 32;
const SIGNATURE_LEN: usize = 2 + KEY_ID_LEN + 64;

/// Why a key or a signature was refused. Each refusal names one cause, so the updater can tell
/// the owner whether the release, the download or the configured key is at fault.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SignatureError {
    #[error("no release key configured: updates are disabled")]
    NoReleaseKey,
    #[error("malformed public key: {0}")]
    MalformedKey(&'static str),
    #[error("malformed signature: {0}")]
    MalformedSignature(&'static str),
    #[error("unsupported signature algorithm")]
    UnsupportedAlgorithm,
    #[error("signed by another key")]
    KeyIdMismatch,
    #[error("the file does not match its signature")]
    FileSignatureInvalid,
    #[error("the trusted comment does not match its signature")]
    TrustedCommentInvalid,
}

/// A minisign public key: its key id and the Ed25519 key.
#[derive(Debug, Clone)]
pub struct PublicKey {
    key_id: [u8; KEY_ID_LEN],
    key: VerifyingKey,
}

impl PublicKey {
    /// Parses a minisign public key file: an `untrusted comment:` line, then the base64 of the
    /// algorithm `Ed`, the 8-byte key id and the 32-byte Ed25519 key.
    ///
    /// # Errors
    /// [`SignatureError::NoReleaseKey`] when the file holds only its comment (the committed
    /// placeholder), [`SignatureError::MalformedKey`] for anything else that is not such a key.
    pub fn parse(text: &str) -> Result<Self, SignatureError> {
        let mut lines = text.lines().map(|line| line.trim_end_matches('\r'));
        let comment = lines.next().unwrap_or_default();
        if !comment.starts_with(UNTRUSTED_PREFIX) {
            return Err(SignatureError::MalformedKey("missing untrusted comment"));
        }
        let encoded = match lines.find(|line| !line.trim().is_empty()) {
            Some(line) => line.trim(),
            None => return Err(SignatureError::NoReleaseKey),
        };
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| SignatureError::MalformedKey("invalid base64"))?;
        let bytes: [u8; PUBLIC_KEY_LEN] = bytes
            .try_into()
            .map_err(|_| SignatureError::MalformedKey("wrong length"))?;
        if bytes[..2] != KEY_ALGORITHM {
            return Err(SignatureError::MalformedKey("unsupported algorithm"));
        }
        let mut key_id = [0; KEY_ID_LEN];
        key_id.copy_from_slice(&bytes[2..2 + KEY_ID_LEN]);
        let mut key = [0; 32];
        key.copy_from_slice(&bytes[2 + KEY_ID_LEN..]);
        let key = VerifyingKey::from_bytes(&key)
            .map_err(|_| SignatureError::MalformedKey("invalid Ed25519 key"))?;
        Ok(Self { key_id, key })
    }

    /// Verifies a detached minisign signature of `file` and returns its trusted comment.
    ///
    /// # Errors
    /// One [`SignatureError`] per cause: a malformed signature file, an algorithm other than
    /// `ED` or `Ed`, another key's id, a file that does not match, or a trusted comment that
    /// does not match the global signature.
    pub fn verify(&self, file: &[u8], signature_text: &str) -> Result<String, SignatureError> {
        let mut lines = signature_text
            .lines()
            .map(|line| line.trim_end_matches('\r'));
        let (Some(comment), Some(encoded), Some(trusted), Some(global)) =
            (lines.next(), lines.next(), lines.next(), lines.next())
        else {
            return Err(SignatureError::MalformedSignature("expected four lines"));
        };
        if !comment.starts_with(UNTRUSTED_PREFIX) {
            return Err(SignatureError::MalformedSignature(
                "missing untrusted comment",
            ));
        }
        // minisign writes exactly four lines: anything after them is not part of this signature,
        // and accepting it would let a file carry a second, unverified trusted comment.
        if lines.any(|line| !line.trim().is_empty()) {
            return Err(SignatureError::MalformedSignature(
                "unexpected line after the global signature",
            ));
        }
        let Some(trusted) = trusted.strip_prefix(TRUSTED_PREFIX) else {
            return Err(SignatureError::MalformedSignature(
                "missing trusted comment",
            ));
        };
        let bytes = STANDARD
            .decode(encoded.trim())
            .map_err(|_| SignatureError::MalformedSignature("invalid base64 signature"))?;
        let bytes: [u8; SIGNATURE_LEN] = bytes
            .try_into()
            .map_err(|_| SignatureError::MalformedSignature("wrong signature length"))?;
        let global = STANDARD
            .decode(global.trim())
            .map_err(|_| SignatureError::MalformedSignature("invalid base64 global signature"))?;
        let global = Signature::from_slice(&global)
            .map_err(|_| SignatureError::MalformedSignature("wrong global signature length"))?;

        let algorithm = [bytes[0], bytes[1]];
        if algorithm != PREHASHED_ALGORITHM && algorithm != KEY_ALGORITHM {
            return Err(SignatureError::UnsupportedAlgorithm);
        }
        if bytes[2..2 + KEY_ID_LEN] != self.key_id {
            return Err(SignatureError::KeyIdMismatch);
        }
        let signature_bytes = &bytes[2 + KEY_ID_LEN..];
        let signature = Signature::from_slice(signature_bytes)
            .map_err(|_| SignatureError::MalformedSignature("wrong signature length"))?;
        let verified = if algorithm == PREHASHED_ALGORITHM {
            self.key
                .verify_strict(&Blake2b512::digest(file), &signature)
        } else {
            self.key.verify_strict(file, &signature)
        };
        verified.map_err(|_| SignatureError::FileSignatureInvalid)?;

        let mut signed = Vec::with_capacity(signature_bytes.len() + trusted.len());
        signed.extend_from_slice(signature_bytes);
        signed.extend_from_slice(trusted.as_bytes());
        self.key
            .verify_strict(&signed, &global)
            .map_err(|_| SignatureError::TrustedCommentInvalid)?;
        Ok(trusted.to_owned())
    }
}

/// The owner's release key embedded in this binary.
///
/// # Errors
/// [`SignatureError::NoReleaseKey`] while `release.pub` is still the placeholder: no update can
/// be verified, so none is offered.
pub fn release_key() -> Result<PublicKey, SignatureError> {
    PublicKey::parse(RELEASE_PUBLIC_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const KEY_ID: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
    const ARCHIVE: &[u8] = b"assistant-0.2.0-x86_64-unknown-linux-musl.tar.gz contents";
    const TRUSTED: &str = "timestamp:1766300000\tfile:assistant-0.2.0-x86_64-unknown-linux-musl.tar.gz\tversion:0.2.0";

    fn signing_key() -> SigningKey {
        let mut seed = [0u8; 32];
        getrandom::getrandom(&mut seed).unwrap();
        SigningKey::from_bytes(&seed)
    }

    fn public_key_text(key: &SigningKey, key_id: [u8; 8]) -> String {
        let mut bytes = b"Ed".to_vec();
        bytes.extend_from_slice(&key_id);
        bytes.extend_from_slice(key.verifying_key().as_bytes());
        format!(
            "untrusted comment: minisign public key 0807060504030201\n{}\n",
            STANDARD.encode(bytes)
        )
    }

    fn signature_text(
        key: &SigningKey,
        algorithm: [u8; 2],
        key_id: [u8; 8],
        file: &[u8],
        trusted: &str,
    ) -> String {
        let signature = if algorithm == *b"ED" {
            key.sign(&Blake2b512::digest(file))
        } else {
            key.sign(file)
        };
        let mut bytes = algorithm.to_vec();
        bytes.extend_from_slice(&key_id);
        bytes.extend_from_slice(&signature.to_bytes());
        let mut global = signature.to_bytes().to_vec();
        global.extend_from_slice(trusted.as_bytes());
        format!(
            "untrusted comment: signature from minisign secret key\n{}\ntrusted comment: {}\n{}\n",
            STANDARD.encode(bytes),
            trusted,
            STANDARD.encode(key.sign(&global).to_bytes())
        )
    }

    #[test]
    fn a_prehashed_signature_verifies_and_returns_the_trusted_comment() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        let signature = signature_text(&key, *b"ED", KEY_ID, ARCHIVE, TRUSTED);
        assert_eq!(public.verify(ARCHIVE, &signature), Ok(TRUSTED.to_owned()));
    }

    #[test]
    fn a_legacy_signature_verifies_and_returns_the_trusted_comment() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        let signature = signature_text(&key, *b"Ed", KEY_ID, ARCHIVE, TRUSTED);
        assert_eq!(public.verify(ARCHIVE, &signature), Ok(TRUSTED.to_owned()));
    }

    #[test]
    fn a_tampered_file_is_refused() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        for algorithm in [*b"ED", *b"Ed"] {
            let signature = signature_text(&key, algorithm, KEY_ID, ARCHIVE, TRUSTED);
            let mut tampered = ARCHIVE.to_vec();
            tampered[0] ^= 1;
            assert_eq!(
                public.verify(&tampered, &signature),
                Err(SignatureError::FileSignatureInvalid)
            );
        }
    }

    #[test]
    fn a_tampered_trusted_comment_is_refused() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        let signature = signature_text(&key, *b"ED", KEY_ID, ARCHIVE, TRUSTED)
            .replace("version:0.2.0", "version:9.9.9");
        assert_eq!(
            public.verify(ARCHIVE, &signature),
            Err(SignatureError::TrustedCommentInvalid)
        );
    }

    #[test]
    fn a_signature_from_another_key_id_is_refused() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        let signature = signature_text(&key, *b"ED", [9; 8], ARCHIVE, TRUSTED);
        assert_eq!(
            public.verify(ARCHIVE, &signature),
            Err(SignatureError::KeyIdMismatch)
        );
    }

    #[test]
    fn a_signature_with_another_algorithm_is_refused() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        let signature = signature_text(&key, *b"EX", KEY_ID, ARCHIVE, TRUSTED);
        assert_eq!(
            public.verify(ARCHIVE, &signature),
            Err(SignatureError::UnsupportedAlgorithm)
        );
    }

    #[test]
    fn malformed_base64_is_refused() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        let signature = signature_text(&key, *b"ED", KEY_ID, ARCHIVE, TRUSTED);
        let mut lines: Vec<&str> = signature.lines().collect();
        lines[1] = "not base64!";
        assert_eq!(
            public.verify(ARCHIVE, &lines.join("\n")),
            Err(SignatureError::MalformedSignature(
                "invalid base64 signature"
            ))
        );
        assert_eq!(
            PublicKey::parse("untrusted comment: minisign public key\nnot base64!\n").unwrap_err(),
            SignatureError::MalformedKey("invalid base64")
        );
    }

    #[test]
    fn a_signature_with_an_extra_line_is_refused() {
        let key = signing_key();
        let public = PublicKey::parse(&public_key_text(&key, KEY_ID)).unwrap();
        let signature = signature_text(&key, *b"ED", KEY_ID, ARCHIVE, TRUSTED);
        // Trailing blank lines are still the same file.
        assert!(public.verify(ARCHIVE, &format!("{signature}\n\n")).is_ok());
        assert_eq!(
            public.verify(
                ARCHIVE,
                &format!("{signature}trusted comment: version:9.9.9\n")
            ),
            Err(SignatureError::MalformedSignature(
                "unexpected line after the global signature"
            ))
        );
    }

    #[test]
    fn a_key_with_another_algorithm_is_refused() {
        let key = signing_key();
        let text = public_key_text(&key, KEY_ID);
        let mut bytes = STANDARD.decode(text.lines().nth(1).unwrap()).unwrap();
        bytes[1] = b'X';
        let text = format!("untrusted comment: key\n{}\n", STANDARD.encode(bytes));
        assert_eq!(
            PublicKey::parse(&text).unwrap_err(),
            SignatureError::MalformedKey("unsupported algorithm")
        );
    }

    #[test]
    fn a_key_file_with_only_its_comment_means_no_release_key() {
        assert_eq!(
            PublicKey::parse("untrusted comment: no release key configured\n").unwrap_err(),
            SignatureError::NoReleaseKey
        );
    }

    #[test]
    fn the_embedded_release_key_is_a_key_or_the_placeholder() {
        // The owner replaces the placeholder with the real key; either is valid, a malformed
        // file is not, since it would silently disable every update.
        assert!(matches!(
            release_key(),
            Ok(_) | Err(SignatureError::NoReleaseKey)
        ));
    }
}
