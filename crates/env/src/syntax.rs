// SPDX-License-Identifier: AGPL-3.0-only

use anyhow::{Result, anyhow, ensure};
use std::{collections::BTreeMap, ops::Range};

pub(super) struct Entry {
    pub value: String,
    pub span: Range<usize>,
}

pub(super) fn valid_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    bytes
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic())
        && bytes.all(key_byte)
}

fn key_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

fn blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn line_end(b: u8) -> bool {
    matches!(b, b'\n' | b'\r')
}

fn skip(bytes: &[u8], at: &mut usize, predicate: impl Fn(u8) -> bool) {
    while bytes.get(*at).copied().is_some_and(&predicate) {
        *at += 1;
    }
}

pub(super) fn parse(text: &str) -> Result<BTreeMap<&str, Entry>> {
    ensure!(!text.contains('\0'), "environment file contains a NUL byte");
    let bytes = text.as_bytes();
    let mut at = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut entries = BTreeMap::new();
    while at < bytes.len() {
        skip(bytes, &mut at, |b| blank(b) || line_end(b));
        if at == bytes.len() {
            break;
        }
        if bytes[at] == b'#' {
            skip(bytes, &mut at, |b| !line_end(b));
            continue;
        }
        let assignment = at;
        let bad = || {
            let line = bytes[..assignment].iter().filter(|b| **b == b'\n').count() + 1;
            anyhow!("invalid environment assignment on line {line}")
        };
        if bytes[at..].starts_with(b"export") && bytes.get(at + 6).copied().is_some_and(blank) {
            let mut next = at + 6;
            skip(bytes, &mut next, blank);
            if bytes.get(next) != Some(&b'=') {
                at = next;
            }
        }
        let key_start = at;
        skip(bytes, &mut at, key_byte);
        let key = &text[key_start..at];
        if !valid_key(key) {
            return Err(bad());
        }
        skip(bytes, &mut at, blank);
        if bytes.get(at) != Some(&b'=') {
            return Err(bad());
        }
        at += 1;
        let after_equals = at;
        skip(bytes, &mut at, blank);
        let start = at;
        let (value, span) = match bytes.get(at).copied() {
            None | Some(b'#' | b'\n' | b'\r') => (Vec::new(), after_equals..after_equals),
            Some(quote @ (b'\'' | b'"')) => {
                at += 1;
                let mut value = Vec::new();
                loop {
                    match bytes.get(at).copied().ok_or_else(bad)? {
                        b if b == quote => {
                            at += 1;
                            break;
                        }
                        b'\\' if quote == b'"' => {
                            at += 1;
                            let escaped = bytes.get(at).copied().ok_or_else(bad)?;
                            match escaped {
                                b'n' => value.push(b'\n'),
                                b'r' => value.push(b'\r'),
                                b't' => value.push(b'\t'),
                                b'"' | b'\\' | b'$' => value.push(escaped),
                                _ => value.extend([b'\\', escaped]),
                            }
                            at += 1;
                        }
                        b => {
                            value.push(b);
                            at += 1;
                        }
                    }
                }
                (value, start..at)
            }
            Some(_) => {
                let mut value = Vec::new();
                let mut last = (at, 0);
                let mut previous_blank = false;
                while let Some(b) = bytes.get(at).copied() {
                    if line_end(b) || (b == b'#' && previous_blank) {
                        break;
                    }
                    let escaped = bytes
                        .get(at + 1)
                        .copied()
                        .filter(|b| blank(*b) || matches!(b, b'#' | b'\\' | b'$'));
                    if let Some(escaped) = escaped.filter(|_| b == b'\\') {
                        value.push(escaped);
                        at += 2;
                        last = (at, value.len());
                        previous_blank = false;
                    } else {
                        value.push(b);
                        at += 1;
                        previous_blank = blank(b);
                        if !previous_blank {
                            last = (at, value.len());
                        }
                    }
                }
                value.truncate(last.1);
                (value, start..last.0)
            }
        };
        skip(bytes, &mut at, blank);
        match bytes.get(at).copied() {
            Some(b'#') => skip(bytes, &mut at, |b| !line_end(b)),
            None | Some(b'\n' | b'\r') => (),
            Some(_) => return Err(bad()),
        }
        let value = String::from_utf8(value).map_err(|_| bad())?;
        entries.insert(key, Entry { value, span });
    }
    Ok(entries)
}

pub(super) fn quote(value: &str) -> String {
    let mut quoted = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            _ => quoted.push(ch),
        }
    }
    quoted.push('"');
    quoted
}
