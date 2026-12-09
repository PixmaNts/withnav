//! Settings validation and precise price values. Store integration is separate.

use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidPrice,
    EmptyKey,
    UnsupportedKey,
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
}
