//! Settings validation and precise price values. Store integration is separate.

use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidPrice,
    EmptyKey,
    UnsupportedKey,
}

/// How long the detail of a finished run is kept, and whether it is erased after that.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Retention {
    pub enabled: bool,
    pub days: u64,
}

impl Retention {
    /// The durations the owner may choose, in days: one day to ten years.
    pub const DAYS: std::ops::RangeInclusive<u64> = 1..=3650;

    pub fn is_valid(self) -> bool {
        Self::DAYS.contains(&self.days)
    }
}

/// On at 30 days unless the owner chose otherwise (owner's decision of 2026-12-21), so a home
/// upgraded from a version without the purge follows it too.
impl Default for Retention {
    fn default() -> Self {
        Self {
            enabled: true,
            days: 30,
        }
    }
}

/// Typed initial settings. Provider credentials are references, never secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seed {
    pub workers: u64,
    pub per_persona_sessions: u64,
    pub total_sessions: u64,
    pub run_allowance_seconds: u64,
    pub timezone: String,
    pub quiet_start: String,
    pub quiet_end: String,
    pub retention_days: u64,
    pub backup_nights: u64,
    pub listen_address: String,
    pub port: u16,
    pub provider_vault_refs: BTreeMap<String, String>,
}

/// Validate vault-reference syntax without accepting credential material.
/// Pilot default, reversible: references are opaque `vault:` identifiers.
pub fn valid_vault_reference(reference: &str) -> bool {
    reference.strip_prefix("vault:").is_some_and(|id| {
        !id.is_empty()
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    })
}

impl Default for Seed {
    fn default() -> Self {
        Self {
            workers: 4,
            per_persona_sessions: 2,
            total_sessions: 4,
            run_allowance_seconds: 180,
            timezone: "Europe/Paris".into(),
            quiet_start: "22:00".into(),
            quiet_end: "08:00".into(),
            retention_days: Retention::default().days,
            backup_nights: 7,
            listen_address: "127.0.0.1".into(),
            port: 8711,
            provider_vault_refs: BTreeMap::new(),
        }
    }
}

/// Parse a nonnegative decimal amount into integer micro-units without floats.
pub fn price_micro_units(value: &str) -> Result<u64, Error> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || fraction.len() > 6
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || (value.contains('.') && fraction.is_empty())
    {
        return Err(Error::InvalidPrice);
    }
    let whole: u64 = whole.parse().map_err(|_| Error::InvalidPrice)?;
    let fraction: u64 = if fraction.is_empty() {
        0
    } else {
        fraction.parse().map_err(|_| Error::InvalidPrice)?
    };
    whole
        .checked_mul(1_000_000)
        .and_then(|n| {
            n.checked_add(
                fraction * 10_u64.pow(6 - value.split_once('.').map_or(0, |(_, v)| v.len()) as u32),
            )
        })
        .ok_or(Error::InvalidPrice)
}

/// Validate key/value candidates without mutating the active settings.
/// The key catalogue is incomplete; integration must add schema-specific checks.
pub fn validate(changes: &BTreeMap<String, Value>) -> Result<(), Error> {
    for (key, value) in changes {
        if key.is_empty() {
            return Err(Error::EmptyKey);
        }
        if !key.starts_with("prices.") {
            return Err(Error::UnsupportedKey);
        }
        price_micro_units(value.as_str().ok_or(Error::InvalidPrice)?)?;
    }
    Ok(())
}

/// Immutable snapshot; reading it cannot write settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub revision: u64,
    pub values: BTreeMap<String, Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prices_are_exact_and_bounded() {
        assert_eq!(price_micro_units("0.075"), Ok(75_000));
        assert_eq!(price_micro_units("1.000001"), Ok(1_000_001));
        for value in ["", "-1", "1.0000001", "1.", "NaN", "18446744073709551615"] {
            assert_eq!(price_micro_units(value), Err(Error::InvalidPrice));
        }
    }

    #[test]
    fn default_seed_has_specified_limits_and_vault_only_references() {
        let seed = Seed::default();
        assert_eq!(
            (
                seed.workers,
                seed.per_persona_sessions,
                seed.total_sessions,
                seed.run_allowance_seconds
            ),
            (4, 2, 4, 180)
        );
        assert_eq!(
            (
                seed.timezone.as_str(),
                seed.quiet_start.as_str(),
                seed.quiet_end.as_str()
            ),
            ("Europe/Paris", "22:00", "08:00")
        );
        assert!(valid_vault_reference("vault:provider_1"));
        assert!(!valid_vault_reference("password:plaintext"));
        assert!(!valid_vault_reference("vault:bad secret"));
    }
}
