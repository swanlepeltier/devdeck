// SPDX-License-Identifier: AGPL-3.0-only

use std::{collections::BTreeMap, str};

#[derive(Default)]
enum Escape {
    #[default]
    Text,
    Start,
    Intermediate,
    Csi,
    String {
        osc: bool,
        esc: bool,
    },
}

#[derive(Default)]
struct TerminalText {
    state: Escape,
    utf8_tail: Vec<u8>,
}

impl TerminalText {
    fn push(&mut self, input: &[u8], end: bool, out: &mut String) {
        let mut bytes = std::mem::take(&mut self.utf8_tail);
        bytes.extend_from_slice(input);
        let mut rest = bytes.as_slice();
        while !rest.is_empty() {
            match str::from_utf8(rest) {
                Ok(text) => {
                    self.strip(text, out);
                    break;
                }
                Err(err) => {
                    let (valid, invalid) = rest.split_at(err.valid_up_to());
                    self.strip(str::from_utf8(valid).expect("validated UTF-8"), out);
                    match err.error_len() {
                        Some(n) => {
                            self.strip("\u{fffd}", out);
                            rest = &invalid[n..];
                        }
                        None => {
                            if end {
                                self.strip("\u{fffd}", out);
                            } else {
                                self.utf8_tail.extend_from_slice(invalid);
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    fn strip(&mut self, input: &str, out: &mut String) {
        use Escape::*;
        for ch in input.chars() {
            self.state = match self.state {
                String { osc, esc } => match ch {
                    '\u{9c}' | '\x18' | '\x1a' => Text,
                    '\x07' if osc => Text,
                    '\\' if esc => Text,
                    _ => String {
                        osc,
                        esc: ch == '\x1b',
                    },
                },
                _ if ch == '\x1b' => Start,
                _ if matches!(ch, '\x18' | '\x1a') => Text,
                Start => match ch {
                    '[' => Csi,
                    ']' => String {
                        osc: true,
                        esc: false,
                    },
                    'P' | 'X' | '^' | '_' => String {
                        osc: false,
                        esc: false,
                    },
                    '\x20'..='\x2f' => Intermediate,
                    _ => Text,
                },
                Csi if !matches!(ch, '\x40'..='\x7e') => Csi,
                Intermediate if matches!(ch, '\x20'..='\x2f') => Intermediate,
                Csi | Intermediate => Text,
                Text => match ch {
                    '\u{9b}' => Csi,
                    '\u{9d}' => String {
                        osc: true,
                        esc: false,
                    },
                    '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => String {
                        osc: false,
                        esc: false,
                    },
                    '\n' | '\t' => {
                        out.push(ch);
                        Text
                    }
                    ch if !ch.is_control()
                        && !matches!(ch, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
                    {
                        out.push(ch);
                        Text
                    }
                    _ => Text,
                },
            };
        }
    }
}

pub(super) struct Patterns(BTreeMap<u8, Vec<Vec<u8>>>);

impl Patterns {
    pub fn new<'a>(secrets: impl Iterator<Item = &'a String>) -> Self {
        let mut patterns: BTreeMap<u8, Vec<Vec<u8>>> = BTreeMap::new();
        for secret in secrets {
            let mut text = String::new();
            TerminalText::default().strip(secret, &mut text);
            if let Some(&first) = text.as_bytes().first() {
                patterns.entry(first).or_default().push(text.into_bytes());
            }
        }
        for group in patterns.values_mut() {
            group.sort_unstable();
            group.dedup();
        }
        Self(patterns)
    }
}

#[derive(Default)]
pub(super) struct Filter {
    terminal: TerminalText,
    pending: Vec<u8>,
    hidden: usize,
    in_redaction: bool,
}

impl Filter {
    pub fn push(&mut self, patterns: &Patterns, bytes: &[u8], end: bool) -> Vec<u8> {
        let mut text = String::new();
        self.terminal.push(bytes, end, &mut text);
        self.pending.extend_from_slice(text.as_bytes());
        let mut out = Vec::with_capacity(self.pending.len());
        let mut at = 0;
        while let Some(&first) = self.pending.get(at) {
            if let Some(candidates) = patterns.0.get(&first) {
                let remaining = &self.pending[at..];
                let mut incomplete = false;
                for value in candidates {
                    if remaining.starts_with(value) {
                        self.hidden = self.hidden.max(at + value.len());
                    } else if value.starts_with(remaining) {
                        incomplete = true;
                    }
                }
                if incomplete {
                    if !end {
                        break;
                    }
                    self.hidden = self.pending.len();
                }
            }
            // Visit starts inside a match as well. This hides the entire union
            // when secret values overlap, rather than leaking one match's tail.
            if at < self.hidden {
                if !self.in_redaction {
                    out.extend_from_slice(b"[REDACTED]");
                }
                self.in_redaction = true;
            } else {
                out.push(first);
                self.in_redaction = false;
            }
            at += 1;
        }
        self.pending.drain(..at);
        self.hidden = self.hidden.saturating_sub(at);
        out
    }
}
