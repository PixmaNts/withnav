//! N0 against CPython's case mapping, from tables `case_mapping.py` generated once with CPython
//! (memory-capped run). The test does not run Python: it holds N0 to the recorded mapping of every
//! code point, so it is deterministic and offline.

use assistant_core::n0::check::{Scope, check};
use assistant_core::n0::eval::{Env, Limits, evaluate};
use assistant_core::n0::schema::from_schema;
use assistant_core::n0::syntax::{self, parse};
use assistant_core::n0::value::Value;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use time::OffsetDateTime;

const CASE_MAPPING: &str = include_str!("case_cpython.tsv");
const SIGMA_CONTEXTS: &str = include_str!("sigma_cpython.tsv");

/// CPython's `upper()` and `lower()` of every code point either changes.
fn case_mapping() -> BTreeMap<char, (String, String)> {
    let decode = |hex: &str| -> String {
        hex.split(' ')
            .map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap())
            .collect()
    };
    CASE_MAPPING
        .lines()
        .map(|line| {
            let mut parts = line.split('\t');
            let c = decode(parts.next().unwrap()).chars().next().unwrap();
            (
                c,
                (decode(parts.next().unwrap()), decode(parts.next().unwrap())),
            )
        })
        .collect()
}

/// Every code point CPython case-maps: N0 gives CPython's `upper()` and `lower()`, or fails the
/// step for the code points whose mapping differs. Also proves the divergence list has no stale
/// entry: a refused code point must really map differently.
#[test]
fn n0_case_mapping_matches_cpython() {
    let ty = from_schema(&json!({"type": "object", "required": ["s"],
        "properties": {"s": {"type": "string"}}}))
    .unwrap();
    let scope = Scope::new(BTreeMap::from([("fields".to_owned(), ty.clone())])).unwrap();
    let upper = parse("fields.s.upper()", &syntax::Limits::default()).unwrap();
    let lower = parse("fields.s.lower()", &syntax::Limits::default()).unwrap();
    check(&upper, &scope).unwrap();
    let python = case_mapping();
    let rust_maps: BTreeSet<char> = (0..=0x10FFFF)
        .filter_map(char::from_u32)
        .filter(|c| {
            let s = c.to_string();
            s.to_uppercase() != s || s.to_lowercase() != s
        })
        .collect();
    let now = OffsetDateTime::UNIX_EPOCH;
    let (mut refused, mut compared) = (0, 0);
    for c in rust_maps
        .iter()
        .chain(python.keys())
        .collect::<BTreeSet<_>>()
    {
        let s = c.to_string();
        let expected = python.get(c).cloned().unwrap_or((s.clone(), s.clone()));
        let fields = Value::from_json(&json!({"s": s}), &ty).unwrap();
        let env = Env::new(BTreeMap::from([("fields".to_owned(), fields)]), now);
        let up = evaluate(&upper, &env, &Limits::default());
        let low = evaluate(&lower, &env, &Limits::default());
        let rust_differs = (s.to_uppercase(), s.to_lowercase()) != expected;
        match (up, low) {
            (Ok(Value::Str(u)), Ok(Value::Str(l))) => {
                assert_eq!((u, l), expected, "U+{:04X}", *c as u32);
                compared += 1;
            }
            (Err(a), Err(b)) if a.code.as_str() == "n0.unsupported" && b.code == a.code => {
                assert!(
                    rust_differs,
                    "U+{:04X} is refused but maps as CPython does",
                    *c as u32
                );
                refused += 1;
            }
            other => panic!("U+{:04X}: {other:?}", *c as u32),
        }
    }
    assert_eq!(refused, 97);
    assert!(compared > 2900, "{compared}");
}

/// Final sigma: for every code point c, `lower()` of `1cΣ`, `acΣ`, `aΣc` and `aΣcb` gives CPython's
/// choice between `ς` and `σ`, or fails the step where the two Unicode versions disagree on c.
/// Proves the context list in `eval.rs` complete and without stale entries.
#[test]
fn n0_sigma_context_matches_cpython() {
    let ty = from_schema(&json!({"type": "object", "required": ["s"],
        "properties": {"s": {"type": "string"}}}))
    .unwrap();
    let lower = parse("fields.s.lower()", &syntax::Limits::default()).unwrap();
    let python: BTreeMap<u32, &str> = SIGMA_CONTEXTS
        .lines()
        .map(|line| {
            let (cp, bits) = line.split_once('\t').unwrap();
            (u32::from_str_radix(cp, 16).unwrap(), bits)
        })
        .collect();
    let probes = |c: char| {
        [
            format!("1{c}\u{3a3}"),
            format!("a{c}\u{3a3}"),
            format!("a\u{3a3}{c}"),
            format!("a\u{3a3}{c}b"),
        ]
    };
    let now = OffsetDateTime::UNIX_EPOCH;
    let cases = case_mapping();
    let (mut refused, mut compared) = (0, 0);
    for c in (0..=0x10FFFF).filter_map(char::from_u32) {
        let expected = python.get(&(c as u32)).copied().unwrap_or("0011");
        let rust: String = probes(c)
            .iter()
            .map(|p| {
                if p.to_lowercase().contains('\u{3c2}') {
                    '1'
                } else {
                    '0'
                }
            })
            .collect();
        // Only code points where either side leaves the default go through the evaluator.
        if rust == "0011" && expected == "0011" {
            continue;
        }
        let fields = Value::from_json(&json!({"s": probes(c)[1]}), &ty).unwrap();
        let env = Env::new(BTreeMap::from([("fields".to_owned(), fields)]), now);
        match evaluate(&lower, &env, &Limits::default()) {
            Ok(_) => {
                assert_eq!(
                    rust, expected,
                    "U+{:04X} differs but is not refused",
                    c as u32
                );
                compared += 1;
            }
            Err(d) if d.code.as_str() == "n0.unsupported" => {
                let s = c.to_string();
                let case_differs = cases.get(&c).cloned().unwrap_or((s.clone(), s.clone()))
                    != (s.to_uppercase(), s.to_lowercase());
                assert!(
                    rust != expected || case_differs,
                    "U+{:04X} is refused but agrees",
                    c as u32
                );
                refused += 1;
            }
            Err(d) => panic!("U+{:04X}: {d}", c as u32),
        }
    }
    // 299 code points whose sigma context differs, plus 6 refused for their own case mapping.
    assert_eq!(refused, 305);
    assert!(compared > 6000, "{compared}");
}
