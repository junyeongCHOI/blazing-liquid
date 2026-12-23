//! JSON text -> `Value`, borrowing every unescaped string from the input.
use crate::value::{Arena, Value};
use alloc::string::String;
use alloc::vec::Vec;

const MAX_DEPTH: u32 = 256;

struct Parser<'a, 'b> {
    s: &'a [u8],
    i: usize,
    a: &'a Arena,
    stack: &'b mut Vec<Value<'a>>,
}

impl Arena {
    /// Parses JSON. Strings without escapes point into `text`; nothing is copied for them.
    pub fn json<'a>(&'a self, text: &'a str) -> Option<Value<'a>> {
        let mut stack = Vec::new();
        let mut p = Parser { s: text.as_bytes(), i: 0, a: self, stack: &mut stack };
        let v = p.value(0)?;
        (p.peek() == 0 && p.i >= p.s.len()).then_some(v)
    }
}

/// Index of the first `"`, `\` or end of input at or after `i`, eight bytes at a time.
#[inline(always)]
fn string_end(s: &[u8], mut i: usize) -> usize {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    let zero = |x: u64| x.wrapping_sub(LO) & !x & HI;
    while let Some(w) = s.get(i..i + 8) {
        let w = u64::from_le_bytes(w.try_into().unwrap());
        let hit = zero(w ^ (LO * b'"' as u64)) | zero(w ^ (LO * b'\\' as u64));
        if hit != 0 {
            return i + (hit.trailing_zeros() / 8) as usize;
        }
        i += 8;
    }
    while i < s.len() && s[i] != b'"' && s[i] != b'\\' {
        i += 1;
    }
    i
}

impl<'a> Parser<'a, '_> {
    /// Next non-blank byte, or 0 at the end.
    #[inline(always)]
    fn peek(&mut self) -> u8 {
        while let Some(&c) = self.s.get(self.i) {
            if c > b' ' {
                return c;
            }
            self.i += 1;
        }
        0
    }
    fn word(&mut self, w: &str, v: Value<'a>) -> Option<Value<'a>> {
        self.s[self.i..].starts_with(w.as_bytes()).then(|| {
            self.i += w.len();
            v
        })
    }
    fn value(&mut self, depth: u32) -> Option<Value<'a>> {
        match self.peek() {
            b'"' => self.string().map(Value::str),
            open @ (b'{' | b'[') => {
                if depth > MAX_DEPTH {
                    return None;
                }
                let (object, base) = (open == b'{', self.stack.len());
                let close = open + 2;
                self.i += 1;
                if self.peek() == close {
                    self.i += 1;
                } else {
                    loop {
                        if object {
                            if self.peek() != b'"' {
                                return None;
                            }
                            let k = self.string()?;
                            self.stack.push(Value::str(k));
                            if self.peek() != b':' {
                                return None;
                            }
                            self.i += 1;
                        }
                        let v = self.value(depth + 1)?;
                        self.stack.push(v);
                        let c = self.peek();
                        self.i += 1;
                        if c == close {
                            break;
                        }
                        if c != b',' {
                            return None;
                        }
                    }
                }
                let items: &'a [Value<'a>] = self.a.slice(&self.stack[base..]);
                self.stack.truncate(base);
                Some(if object { Value::object(items.as_chunks::<2>().0) } else { Value::array(items) })
            }
            b't' => self.word("true", Value::Bool(true)),
            b'f' => self.word("false", Value::Bool(false)),
            b'n' => self.word("null", Value::Nil),
            b'-' | b'0'..=b'9' => self.number(),
            _ => None,
        }
    }
    fn number(&mut self) -> Option<Value<'a>> {
        let start = self.i;
        let neg = self.s[start] == b'-';
        self.i += neg as usize;
        let (first, mut n) = (self.i, 0i64);
        while let Some(d) = self.s.get(self.i).map(|c| c.wrapping_sub(b'0')).filter(|d| *d < 10) {
            n = n.wrapping_mul(10).wrapping_add(d as i64);
            self.i += 1;
        }
        let digits = self.i - first;
        let int = !matches!(self.s.get(self.i), Some(b'.' | b'e' | b'E'));
        while let Some(b'.' | b'e' | b'E' | b'+' | b'-' | b'0'..=b'9') = self.s.get(self.i) {
            self.i += 1;
        }
        // SAFETY: only ASCII bytes were consumed.
        let text = unsafe { core::str::from_utf8_unchecked(&self.s[start..self.i]) };
        if digits == 0 {
            None
        } else if !int {
            Some(Value::Float(crate::num::parse_float(text)))
        } else if digits <= 18 {
            Some(Value::Int(if neg { -n } else { n }))
        } else {
            Some(crate::num::int_literal(text, self.a))
        }
    }
    #[inline(always)]
    fn string(&mut self) -> Option<&'a str> {
        let start = self.i + 1;
        let end = string_end(self.s, start);
        if self.s.get(end) != Some(&b'"') {
            return self.escaped(start);
        }
        self.i = end + 1;
        // SAFETY: the input is `&str` and both ends sit next to an ASCII quote.
        Some(unsafe { core::str::from_utf8_unchecked(&self.s[start..end]) })
    }
    #[cold]
    #[inline(never)]
    fn escaped(&mut self, start: usize) -> Option<&'a str> {
        let (mut out, mut i) = (String::new(), start);
        loop {
            let end = string_end(self.s, i);
            // SAFETY: cut at ASCII bytes of a valid `&str`.
            out.push_str(unsafe { core::str::from_utf8_unchecked(&self.s[i..end]) });
            i = end + 2;
            if *self.s.get(end)? == b'"' {
                self.i = end + 1;
                return Some(self.a.str(&out));
            }
            out.push(match *self.s.get(end + 1)? {
                b'n' => '\n',
                b't' => '\t',
                b'r' => '\r',
                b'b' => '\x08',
                b'f' => '\x0c',
                c @ (b'"' | b'\\' | b'/') => c as char,
                b'u' => {
                    let mut c = self.hex(i)?;
                    i += 4;
                    if (0xD800..0xDC00).contains(&c) && self.s.get(i..i + 2) == Some(b"\\u") {
                        let low = self.hex(i + 2)?;
                        if (0xDC00..0xE000).contains(&low) {
                            c = 0x10000 + ((c - 0xD800) << 10) + (low - 0xDC00);
                            i += 6;
                        }
                    }
                    char::from_u32(c).unwrap_or('\u{FFFD}')
                }
                _ => return None,
            });
        }
    }
    fn hex(&self, i: usize) -> Option<u32> {
        self.s.get(i..i + 4)?.iter().try_fold(0, |n, c| Some(n * 16 + (*c as char).to_digit(16)?))
    }
}
