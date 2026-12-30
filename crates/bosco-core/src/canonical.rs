//! Duplicate-aware JSON parsing and RFC 8785 canonical bytes.

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use sha2::{Digest, Sha256};
use std::fmt;

/// Canonical bytes and their SHA-256 digest, computed together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Canonical {
    pub bytes: Vec<u8>,
    pub sha256: [u8; 32],
}

/// `base` with `key` appended, as a JSON Pointer.
pub(crate) fn pointer(base: &str, key: &str) -> String {
    format!("{base}/{}", key.replace('~', "~0").replace('/', "~1"))
}

struct StrictValue;

impl<'de> DeserializeSeed<'de> for StrictValue {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for StrictValue {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value without duplicate object keys")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Value, E> {
        if value.unsigned_abs() > 9_007_199_254_740_991 {
            return Err(E::custom("integer exceeds the interoperable JSON range"));
        }
        Ok(Value::Number(value.into()))
    }
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Value, E> {
        if value > 9_007_199_254_740_991 {
            return Err(E::custom("integer exceeds the interoperable JSON range"));
        }
        Ok(Value::Number(value.into()))
    }
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Value, E> {
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite number"))
    }
    fn visit_str<E: de::Error>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }
    fn visit_string<E: de::Error>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }
    fn visit_none<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_unit<E: de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element_seed(StrictValue)? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                return Err(de::Error::custom("duplicate object key"));
            }
            values.insert(key, map.next_value_seed(StrictValue)?);
        }
        Ok(Value::Object(values))
    }
}

/// Rejects duplicate keys at every depth, malformed JSON and trailing data.
/// JSON floating point values use IEEE 754 binary64 as required by JCS; distinct
/// decimal spellings can therefore resolve to the same number and digest.
pub fn parse(bytes: &[u8]) -> Result<Value, serde_json::Error> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = StrictValue.deserialize(&mut decoder)?;
    decoder.end()?;
    Ok(value)
}

/// The input must have passed the relevant domain validation first.
pub fn encode(value: &Value) -> Result<Canonical, serde_json::Error> {
    let bytes = serde_json_canonicalizer::to_vec(value)?;
    let sha256 = Sha256::digest(&bytes).into();
    Ok(Canonical { bytes, sha256 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_unicode_order_and_numbers_match_rfc8785() {
        let value = parse("{\"\\r\":\"x\",\"1\":\"x\",\"€\":\"x\",\"😀\":\"x\",\"דּ\":\"x\",\"numbers\":[333333333.33333329,1e30,4.50,2e-3,1e-27]}".as_bytes()).unwrap();
        let encoded = encode(&value).unwrap();
        assert_eq!(
            String::from_utf8(encoded.bytes).unwrap(),
            "{\"\\r\":\"x\",\"1\":\"x\",\"numbers\":[333333333.3333333,1e+30,4.5,0.002,1e-27],\"€\":\"x\",\"😀\":\"x\",\"דּ\":\"x\"}"
        );
    }

    #[test]
    fn numbers_follow_binary64_and_safe_integer_boundaries() {
        assert!(parse(b"9007199254740991").is_ok());
        assert!(parse(b"9007199254740992").is_err());
        let first = encode(&parse(b"99999999999999999999").unwrap()).unwrap();
        let second = encode(&parse(b"99999999999999999998").unwrap()).unwrap();
        assert_eq!(first, second);
    }
}
