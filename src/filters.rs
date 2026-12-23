//! The standard filters.
use crate::num::{self, Num, Op, to_num};
use crate::render::{
    Render, at, equal, exhausted, find, find_any, identical_in, range_len, size, text, to_integer, write_text,
};
use crate::value::{List, Object, Value, put, same};
use crate::{Error, Res, cat, date::Time, fail, is_space, is_strippable};
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::sync::atomic::AtomicU32;

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Id {
    Abs,
    Append,
    AtLeast,
    AtMost,
    Base64Decode,
    Base64Encode,
    Base64UrlDecode,
    Base64UrlEncode,
    Capitalize,
    Ceil,
    Compact,
    Concat,
    Date,
    Default,
    DividedBy,
    Downcase,
    Escape,
    EscapeOnce,
    Find,
    FindIndex,
    First,
    Floor,
    Has,
    Join,
    Last,
    Lstrip,
    Map,
    Minus,
    Modulo,
    NewlineToBr,
    Plus,
    Prepend,
    Reject,
    Remove,
    RemoveFirst,
    RemoveLast,
    Replace,
    ReplaceFirst,
    ReplaceLast,
    Reverse,
    Round,
    Rstrip,
    Size,
    Slice,
    Sort,
    SortNatural,
    Split,
    Squish,
    Strip,
    StripHtml,
    StripNewlines,
    Sum,
    Times,
    Truncate,
    TruncateWords,
    Uniq,
    Upcase,
    UrlDecode,
    UrlEncode,
    Where,
}
use Id::*;

/// A filter and how many arguments it takes, its input included.
pub(crate) struct Filter {
    name: &'static str,
    pub id: Id,
    min: u8,
    max: u8,
}
const fn f(name: &'static str, id: Id, min: u8, max: u8) -> Filter {
    Filter { name, id, min, max }
}
static FILTERS: [Filter; 61] = [
    f("abs", Abs, 1, 1),
    f("append", Append, 2, 2),
    f("at_least", AtLeast, 2, 2),
    f("at_most", AtMost, 2, 2),
    f("base64_decode", Base64Decode, 1, 1),
    f("base64_encode", Base64Encode, 1, 1),
    f("base64_url_safe_decode", Base64UrlDecode, 1, 1),
    f("base64_url_safe_encode", Base64UrlEncode, 1, 1),
    f("capitalize", Capitalize, 1, 1),
    f("ceil", Ceil, 1, 1),
    f("compact", Compact, 1, 2),
    f("concat", Concat, 2, 2),
    f("date", Date, 2, 2),
    f("default", Default, 1, 3),
    f("divided_by", DividedBy, 2, 2),
    f("downcase", Downcase, 1, 1),
    f("escape", Escape, 1, 1),
    f("escape_once", EscapeOnce, 1, 1),
    f("find", Find, 2, 3),
    f("find_index", FindIndex, 2, 3),
    f("first", First, 1, 1),
    f("floor", Floor, 1, 1),
    f("h", Escape, 1, 1),
    f("has", Has, 2, 3),
    f("join", Join, 1, 2),
    f("last", Last, 1, 1),
    f("lstrip", Lstrip, 1, 1),
    f("map", Map, 2, 2),
    f("minus", Minus, 2, 2),
    f("modulo", Modulo, 2, 2),
    f("newline_to_br", NewlineToBr, 1, 1),
    f("plus", Plus, 2, 2),
    f("prepend", Prepend, 2, 2),
    f("reject", Reject, 2, 3),
    f("remove", Remove, 2, 2),
    f("remove_first", RemoveFirst, 2, 2),
    f("remove_last", RemoveLast, 2, 2),
    f("replace", Replace, 2, 3),
    f("replace_first", ReplaceFirst, 2, 3),
    f("replace_last", ReplaceLast, 3, 3),
    f("reverse", Reverse, 1, 1),
    f("round", Round, 1, 2),
    f("rstrip", Rstrip, 1, 1),
    f("size", Size, 1, 1),
    f("slice", Slice, 2, 3),
    f("sort", Sort, 1, 2),
    f("sort_natural", SortNatural, 1, 2),
    f("split", Split, 2, 2),
    f("squish", Squish, 1, 1),
    f("strip", Strip, 1, 1),
    f("strip_html", StripHtml, 1, 1),
    f("strip_newlines", StripNewlines, 1, 1),
    f("sum", Sum, 1, 2),
    f("times", Times, 2, 2),
    f("truncate", Truncate, 1, 3),
    f("truncatewords", TruncateWords, 1, 3),
    f("uniq", Uniq, 1, 2),
    f("upcase", Upcase, 1, 1),
    f("url_decode", UrlDecode, 1, 1),
    f("url_encode", UrlEncode, 1, 1),
    f("where", Where, 2, 3),
];

impl Filter {
    pub fn find(name: &str) -> Option<&'static Filter> {
        FILTERS.iter().find(|f| same(f.name, name))
    }
    /// `args` excludes the filter's input.
    #[inline(always)]
    pub fn check(&self, args: usize) -> Res<()> {
        let given = args + 1;
        if given < self.min as usize || given > self.max as usize { self.arity(given) } else { Ok(()) }
    }
    #[cold]
    fn arity(&self, given: usize) -> Res<()> {
        let mut m = Vec::from(&b"wrong number of arguments (given "[..]);
        num::write_int(given as i64, &mut m);
        m.extend_from_slice(b", expected ");
        num::write_int(self.min as i64, &mut m);
        if self.max > self.min {
            m.extend_from_slice(b"..");
            num::write_int(self.max as i64, &mut m);
        }
        m.push(b')');
        fail(core::str::from_utf8(&m).unwrap_or(""))
    }
}

pub(crate) fn first(v: Value) -> Value {
    match v.plain() {
        Value::Str(s) => Value::str(s.get().chars().next().map_or("", |c| &s.get()[..c.len_utf8()])),
        Value::Array(s) => at(s.get(), 0),
        Value::Object(s) => s.get().first().map_or(Value::Nil, |p| Value::array(p)),
        Value::Range(r) => Value::Int(r[0]),
        _ => Value::Nil,
    }
}
pub(crate) fn last(v: Value) -> Value {
    match v.plain() {
        Value::Str(s) => Value::str(s.get().chars().next_back().map_or("", |c| &s.get()[s.len() - c.len_utf8()..])),
        Value::Array(s) => at(s.get(), -1),
        Value::Range(r) => Value::Int(r[1]),
        _ => Value::Nil,
    }
}

/// How much a filter has to read of a value. Containers that are still with the host count once, until
/// `items` loads them.
fn weight(v: Value) -> u64 {
    match v {
        Value::Str(s) | Value::Big(s) => 1 + s.len() as u64,
        Value::Array(s) => s.iter().fold(1, |n, v| n + weight(*v)),
        Value::Object(s) => s.iter().flatten().fold(1, |n, v| n + weight(*v)),
        _ => 1,
    }
}

/// The elements array filters work on: arrays are flattened, scalars wrapped.
fn items<'a>(v: Value<'a>, r: &mut Render<'a>) -> Res<&'a [Value<'a>]> {
    let a = r.arena;
    let v = if let Some(s) = v.elements() {
        r.spend(s.len() as u64)?;
        Value::array(s)
    } else {
        v
    };
    Ok(match v {
        Value::Nil | Value::Undefined => &[],
        Value::Array(s) if !s.iter().any(|v| matches!(v, Value::Array(_) | Value::Host(true, ..))) => s.get(),
        Value::Array(s) => {
            fn flatten<'a>(s: &[Value<'a>], out: &mut List<Value<'a>>, r: &mut Render<'a>) -> Res<()> {
                for v in s {
                    if let Some(s) = v.elements() {
                        r.spend(s.len() as u64)?;
                        flatten(s, out, r)?;
                    } else {
                        out.push(*v);
                    }
                }
                Ok(())
            }
            let mut out = List::new(a, 0);
            flatten(&s, &mut out, r)?;
            out.done()
        }
        Value::Range(ends) => {
            let n = range_len(ends);
            if n > 1 << 24 {
                return fail("range is too large");
            }
            if n as usize > r.room {
                return exhausted();
            }
            r.spend(n as u64)?;
            let out = a.fill(n as usize, Value::Nil);
            out.iter_mut().zip(ends[0]..).for_each(|(o, i)| *o = Value::Int(i));
            out
        }
        Value::Drop(d) if let Some(s) = d.items(a) => s,
        v => a.slice(&[v]),
    })
}

/// Ruby's `item[key]`; `None` if the item has no such method.
fn prop<'a>(item: Value<'a>, key: Value<'a>, hint: Option<&AtomicU32>, r: &Render<'a>) -> Res<Option<Value<'a>>> {
    let a = r.arena;
    Ok(Some(match (item, key) {
        (Value::Object(o), Value::Str(k)) => {
            find(o.get(), k.get(), hint.unwrap_or(&AtomicU32::new(0))).unwrap_or(Value::Nil)
        }
        (Value::Host(false, id, host), key) => host.get(id, key, hint),
        (Value::Scope(level), key) => r.named(level as usize, key),
        (Value::Object(o), key) => find_any(&o, key).unwrap_or(Value::Nil),
        (Value::Drop(d), key) => d.get(key, a)?,
        (Value::Str(s), Value::Str(k)) => {
            if s.contains(k.get()) {
                key
            } else {
                Value::Nil
            }
        }
        (Value::Str(s), Value::Int(i)) => substr(s.get(), i, 1).map_or(Value::Nil, Value::str),
        (Value::Int(n), Value::Int(i)) => Value::Int(if i < 0 { 0 } else { n >> i.min(63) & 1 }),
        (Value::Str(_) | Value::Int(_) | Value::Big(_) | Value::Array(_), key) => {
            return fail(&cat(&["cannot select the property '", text(key, a), "'"]));
        }
        _ => return Ok(None),
    }))
}

/// Ruby's `[offset, len]`, as a range of positions.
fn span(size: i64, offset: i64, len: i64) -> Option<(usize, usize)> {
    let from = if offset < 0 { offset.checked_add(size)? } else { offset };
    (from >= 0 && from <= size && len >= 0).then(|| (from as usize, from.saturating_add(len).min(size) as usize))
}
fn substr(s: &str, offset: i64, len: i64) -> Option<&str> {
    if s.is_ascii() {
        return span(s.len() as i64, offset, len).filter(|r| r.0 < s.len()).map(|r| &s[r.0..r.1]);
    }
    let (from, to) = span(s.chars().count() as i64, offset, len)?;
    let byte = |n: usize| s.char_indices().nth(n).map_or(s.len(), |c| c.0);
    (from < to).then(|| &s[byte(from)..byte(to)])
}

/// Stable merge sort that stops at the first error.
fn sort<T: Copy>(v: &mut [T], buf: &mut [T], cmp: &impl Fn(&T, &T) -> Res<Ordering>) -> Res<()> {
    if v.len() <= 8 {
        for i in 1..v.len() {
            let (x, mut j) = (v[i], i);
            while j > 0 && cmp(&x, &v[j - 1])?.is_lt() {
                v[j] = v[j - 1];
                j -= 1;
            }
            v[j] = x;
        }
        return Ok(());
    }
    let mid = v.len() / 2;
    sort(&mut v[..mid], buf, cmp)?;
    sort(&mut v[mid..], buf, cmp)?;
    if cmp(&v[mid], &v[mid - 1])?.is_ge() {
        return Ok(());
    }
    buf[..mid].copy_from_slice(&v[..mid]);
    let (mut i, mut j, mut k) = (0, mid, 0);
    while i < mid {
        if j < v.len() && cmp(&v[j], &buf[i])?.is_lt() {
            v[k] = v[j];
            j += 1;
        } else {
            v[k] = buf[i];
            i += 1;
        }
        k += 1;
    }
    Ok(())
}
/// Ruby's `<=>`.
fn order(a: Value, b: Value) -> Option<Ordering> {
    match (a.plain(), b.plain()) {
        (Value::Str(a), Value::Str(b)) => Some(a.get().cmp(b.get())),
        (Value::Array(a), Value::Array(b)) => {
            let diff = a.iter().zip(b.iter()).map(|(a, b)| order(*a, *b)).find(|o| *o != Some(Ordering::Equal));
            diff.unwrap_or(Some(a.len().cmp(&b.len())))
        }
        _ => num::compare(a, b).or_else(|| equal(a, b).then_some(Ordering::Equal)),
    }
}

/// Whatever is `identical` has the same hash. Looks at containers down to `depth` levels, and adds
/// to `work` how much that was.
fn hash(v: Value, seed: u64, depth: u32, inner: bool, work: &mut u64) -> u64 {
    let text = |s: &str| s.bytes().fold(seed, |h, c| (h ^ c as u64).wrapping_mul(0x100_0000_01b3));
    let float = |f: f64| (f + 0.0).to_bits();
    let mix = |n: u64| {
        let n = (n ^ seed ^ n >> 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let n = (n ^ n >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        n ^ n >> 32
    };
    let v = if depth > 0 { v.plain() } else { v };
    *work += if let Value::Str(s) | Value::Big(s) = v { 1 + (s.len() >> 3) as u64 } else { 1 };
    let mut of = |v: Value| hash(v, seed, depth - 1, true, work);
    let n = match v {
        Value::Bool(b) => b as u64,
        // Members compare by value, 1 like 1.0.
        Value::Int(i) => num::as_float(v).map_or(i as u64, float),
        Value::Big(s) if !inner => text(&s),
        Value::Big(s) => num::as_float(v).map_or_else(|| text(&s), float),
        Value::Float(f) => float(f),
        Value::Str(s) => text(&s),
        Value::Array(s) if depth > 0 => s.iter().fold(1, |h, v| (h ^ of(*v)).wrapping_mul(0x100_0000_01b3)),
        // In any order. Each pair is mixed before it is added, or else the sum would be the same
        // when values change places.
        Value::Object(s) if depth > 0 => s.iter().fold(2, |h: u64, p| h.wrapping_add(mix(of(p[0]) << 32 | of(p[1])))),
        Value::Range(r) => mix(r[0] as u64) ^ r[1] as u64,
        Value::Drop(d) => (*d as *const dyn Object).addr() as u64,
        _ => 3,
    };
    mix(n) & 0xffff_ffff
}
/// Keeps the first of each group of equal keys.
fn uniq<'a>(pairs: &mut [(Value<'a>, Value<'a>)], out: &mut List<Value<'a>>, r: &mut Render<'a>) -> Res<()> {
    // Different each time, so that nobody can prepare keys with equal hashes.
    let seed = (pairs.as_ptr() as u64 ^ r.opts.now as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mask = (pairs.len() * 2).next_power_of_two() - 1;
    let table = r.arena.fill(mask + 1, (0, u32::MAX));
    // What goes beyond one look at small keys counts for the limits.
    let mut work = 0;
    let mut charge = |more: u64| {
        r.spend(more)?;
        work += more;
        let score = work / 16;
        work %= 16;
        if r.limited && score > 0 { r.score(0, score) } else { Ok(()) }
    };
    // Reading nested containers from the host takes time, so that has to wait until it is needed.
    'depth: for depth in 1..=3 {
        table.fill((0, u32::MAX));
        while out.pop().is_some() {}
        let mut same = 0;
        'next: for n in 0..pairs.len() {
            // Loads each key only when the ones before it have been charged.
            let (key, v) = (pairs[n].0.plain(), pairs[n].1);
            pairs[n].0 = key;
            let mut looked = 0;
            let h = hash(key, seed, depth, false, &mut looked) as u32;
            charge(if depth > 1 { looked } else { looked.saturating_sub(64) })?;
            let mut i = h as usize & mask;
            while table[i].1 != u32::MAX {
                if table[i].0 == h {
                    let mut looked = 0;
                    let found = identical_in(pairs[table[i].1 as usize].0, key, &mut looked);
                    charge(if found { looked.saturating_sub(64) } else { looked })?;
                    if found {
                        continue 'next;
                    }
                    same += 1;
                    if depth < 3 && same > pairs.len() {
                        continue 'depth;
                    }
                }
                i = (i + 1) & mask;
            }
            table[i] = (h, n as u32);
            out.push(v);
        }
        break;
    }
    Ok(())
}

/// Copies `s`, substituting the bytes for which `sub` returns a replacement.
#[inline(always)]
fn rewrite(s: &str, out: &mut Vec<u8>, sub: impl Fn(usize, u8) -> Option<&'static str>) {
    let (b, mut from) = (s.as_bytes(), 0);
    for (i, &c) in b.iter().enumerate() {
        if let Some(r) = sub(i, c) {
            out.extend_from_slice(&b[from..i]);
            put(out, r.as_bytes());
            from = i + 1;
        }
    }
    out.extend_from_slice(&b[from..]);
}
#[inline(always)]
fn entity(c: u8) -> Option<&'static str> {
    // All five are below 64, so one shift tests them together.
    const SET: u64 = 1 << b'&' | 1 << b'<' | 1 << b'>' | 1 << b'"' | 1 << b'\'';
    if c >= 64 || SET >> c & 1 == 0 {
        return None;
    }
    Some(match c {
        b'&' => "&amp;",
        b'<' => "&lt;",
        b'>' => "&gt;",
        b'"' => "&quot;",
        _ => "&#39;",
    })
}
/// Whether `s` starts with `name;` or `#123;`.
fn is_entity(s: &[u8]) -> bool {
    let (s, ok): (_, fn(&u8) -> bool) =
        if let [b'#', s @ ..] = s { (s, u8::is_ascii_digit) } else { (s, u8::is_ascii_alphabetic) };
    let n = s.iter().take_while(|c| ok(c)).count();
    n > 0 && s.get(n) == Some(&b';')
}
fn case(s: &str, up: bool, out: &mut Vec<u8>) {
    let from = out.len();
    if s.is_ascii() {
        put(out, s.as_bytes());
        return if up { out[from..].make_ascii_uppercase() } else { out[from..].make_ascii_lowercase() };
    }
    let mut push = |c: char| out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    for c in s.chars() {
        if up { c.to_uppercase().for_each(&mut push) } else { c.to_lowercase().for_each(&mut push) }
    }
}
/// Unicode titlecase, where it differs from upper case: digraphs, ligatures, iota subscripts and
/// Georgian.
fn title(c: char, out: &mut Vec<u8>) {
    let mut push = |c: char| out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
    let n = c as u32;
    let single = match n {
        0x1c4..=0x1cc => 0x1c5 + (n - 0x1c4) / 3 * 3,
        0x1f1..=0x1f3 => 0x1f2,
        0x10d0..=0x10ff => n,
        0x1c90..=0x1cbf => n - 0x1c90 + 0x10d0,
        0x1f80..=0x1faf => n | 8,
        0x1fb3 | 0x1fc3 | 0x1ff3 => n + 9,
        _ => 0,
    };
    if let Some(c) = char::from_u32(single).filter(|_| single > 0) {
        return push(c);
    }
    for (i, c) in c.to_uppercase().enumerate() {
        match c {
            c if i == 0 => push(c),
            '\u{399}' => push('\u{345}'),
            c => c.to_lowercase().for_each(&mut push),
        }
    }
}
/// Replaces line breaks; a lone `\r` is not one.
fn breaks(s: &str, with: &str, out: &mut Vec<u8>) {
    let mut lines = s.split('\n').peekable();
    while let Some(l) = lines.next() {
        let more = lines.peek().is_some();
        out.extend_from_slice(if more { l.strip_suffix('\r').unwrap_or(l) } else { l }.as_bytes());
        if more {
            out.extend_from_slice(with.as_bytes());
        }
    }
}
/// Removes everything between the given delimiters.
fn cut(s: &str, pairs: &[(&str, &str)], out: &mut Vec<u8>) {
    let (mut from, mut i, mut dead) = (0, 0, 0u8);
    'scan: while let Some(n) = s[i..].find('<') {
        i += n;
        for (k, (open, close)) in pairs.iter().enumerate() {
            if dead >> k & 1 == 0 && s[i..].starts_with(open) {
                if let Some(end) = s[i + open.len()..].find(close) {
                    out.extend_from_slice(&s.as_bytes()[from..i]);
                    i += open.len() + end + close.len();
                    from = i;
                    continue 'scan;
                }
                // Not closed here, so not closed further on either.
                dead |= 1 << k;
            }
        }
        i += 1;
    }
    out.extend_from_slice(&s.as_bytes()[from..]);
}
/// Ruby's `gsub`/`sub` with a string pattern, including `\0`-style references. Stops when `out`
/// has more than `max` bytes.
fn replace(s: &str, pat: &str, with: &str, count: usize, max: usize, out: &mut Vec<u8>) -> Res<()> {
    let (b, w, mut from) = (s.as_bytes(), with.as_bytes(), 0);
    let plain = !with.contains('\\');
    for (i, _) in s.match_indices(pat).take(count) {
        out.extend_from_slice(&b[from..i]);
        from = i + pat.len();
        if out.len() > max {
            return exhausted();
        }
        if plain {
            out.extend_from_slice(w);
            continue;
        }
        let mut k = 0;
        while k < w.len() && out.len() <= max {
            let next = if w[k] == b'\\' { w.get(k + 1) } else { None };
            k += 2;
            match next {
                Some(b'0' | b'&') => out.extend_from_slice(pat.as_bytes()),
                Some(b'1'..=b'9' | b'+') => {}
                // Ruby raises on named groups, which a plain string never has.
                Some(b'k') if w.get(k) == Some(&b'<') && w[k..].contains(&b'>') => return fail("internal"),
                Some(b'`') => out.extend_from_slice(&b[..i]),
                Some(b'\'') => out.extend_from_slice(&b[from..]),
                Some(b'\\') => out.push(b'\\'),
                _ => {
                    out.push(w[k - 2]);
                    k -= 1;
                }
            }
        }
    }
    out.extend_from_slice(&b[from..]);
    Ok(())
}
fn encode64(s: &[u8], url: bool, out: &mut Vec<u8>) {
    let digit = |n: u32| match n & 63 {
        n @ 0..26 => b'A' + n as u8,
        n @ 26..52 => b'a' + n as u8 - 26,
        n @ 52..62 => b'0' + n as u8 - 52,
        62 => {
            if url {
                b'-'
            } else {
                b'+'
            }
        }
        _ => {
            if url {
                b'_'
            } else {
                b'/'
            }
        }
    };
    out.reserve(s.len().div_ceil(3) * 4);
    for c in s.chunks(3) {
        let n = c.iter().fold(0, |n, b| n << 8 | *b as u32) << (8 * (3 - c.len()));
        for i in 0..4 {
            out.push(if i <= c.len() { digit(n >> (18 - 6 * i)) } else { b'=' });
        }
    }
}
fn decode64(s: &[u8], url: bool) -> Option<Vec<u8>> {
    let body = match s {
        [b @ .., b'=', b'='] | [b @ .., b'='] => b,
        b => b,
    };
    if !s.len().is_multiple_of(4) && !(url && body.len() == s.len()) || body.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(body.len() / 4 * 3 + 2);
    for c in body.chunks(4) {
        let mut n = 0u32;
        for b in c {
            n = n << 6
                | match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    b'-' if url => 62,
                    b'_' if url => 63,
                    _ => return None,
                } as u32;
        }
        n <<= 6 * (4 - c.len());
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        // Unused trailing bits must be zero.
        if bytes[c.len() - 1..].iter().any(|b| *b != 0) && c.len() < 4 {
            return None;
        }
        out.extend_from_slice(&bytes[..c.len() - 1]);
    }
    Some(out)
}

fn to_date(v: Value, now: i64, offset: i64) -> Option<Time> {
    let Value::Str(s) = v else {
        return if let Value::Int(i) = v { Some(Time::at(i, offset)) } else { None };
    };
    let s = s.to_ascii_lowercase();
    match &*s {
        "" => None,
        "now" | "today" => Some(Time::at(now, offset)),
        d if d.bytes().all(|c| c.is_ascii_digit()) => Some(Time::at(d.parse().ok()?, offset)),
        d => Time::parse(d, now, offset),
    }
}
fn domain<T>(f: f64) -> Res<T> {
    let mut m = Vec::new();
    num::write_float(f, &mut m);
    let name = core::str::from_utf8(&m).unwrap_or("");
    fail(&cat(&["Computation results in '", name, if f.is_nan() { "' (Not a Number)" } else { "'" }]))
}

impl<'a> Render<'a> {
    /// Counts `n` towards `Limits::filter_score`.
    fn spend(&mut self, n: u64) -> Res<()> {
        if self.filter_score == u64::MAX {
            return Ok(());
        }
        // Once exceeded, nothing is left: a partial's error ends only that partial.
        let left = self.filter_score.checked_sub(n);
        self.filter_score = left.unwrap_or(0);
        if left.is_some() { Ok(()) } else { exhausted() }
    }

    /// Applies one filter within the limits; see `apply`.
    pub fn filter(
        &mut self,
        id: Id,
        v: Value<'a>,
        args: &[Value<'a>],
        hint: Option<&AtomicU32>,
        last: bool,
        out: &mut Vec<u8>,
    ) -> Res<Value<'a>> {
        if self.filter_score == u64::MAX {
            return self.apply(id, v, args, hint, last, out);
        }
        self.spend(args.iter().fold(weight(v), |n, v| n + weight(*v)))?;
        let from = out.len();
        let r = self.apply(id, v, args, hint, last, out)?;
        self.spend(if let Value::Undefined = r { (out.len() - from) as u64 } else { weight(r) })?;
        Ok(r)
    }

    /// Applies one filter. Text results are appended to `out` and signalled by `Undefined`; any
    /// other result is returned with `out` untouched. `last` means `out` is the final output.
    fn apply(
        &mut self,
        id: Id,
        v: Value<'a>,
        args: &[Value<'a>],
        hint: Option<&AtomicU32>,
        last: bool,
        out: &mut Vec<u8>,
    ) -> Res<Value<'a>> {
        let a = self.arena;
        let arg = |i: usize| args.get(i).copied().unwrap_or(Value::Nil);
        let (x, y) = (arg(0), arg(1));
        let max = out.len().saturating_add(self.room.min(usize::try_from(self.filter_score).unwrap_or(usize::MAX)));
        let input = || text(v, a);
        match id {
            // ---- numbers ----
            Plus | Minus | Times | DividedBy | Modulo => {
                let op = match id {
                    Plus => Op::Add,
                    Minus => Op::Sub,
                    Times => Op::Mul,
                    DividedBy => Op::Div,
                    _ => Op::Mod,
                };
                if let (Value::Int(x), Value::Int(y)) = (v, x) {
                    let fast = match op {
                        Op::Add => x.checked_add(y),
                        Op::Sub => x.checked_sub(y),
                        Op::Mul => x.checked_mul(y),
                        Op::Div if y > 0 => Some(x.div_euclid(y)),
                        Op::Mod if y > 0 => Some(x.rem_euclid(y)),
                        _ => None,
                    };
                    if let Some(n) = fast {
                        return Ok(Value::Int(n));
                    }
                }
                let n = num::apply(op, to_num(v.prim(a)), to_num(x.prim(a)));
                return n.map_or_else(|| fail("divided by 0"), |n| Ok(n.value(a)));
            }
            Abs => return Ok(to_num(v.prim(a)).abs().value(a)),
            AtLeast | AtMost => {
                let (v, x) = (to_num(v.prim(a)), to_num(x.prim(a)));
                let other = if id == AtLeast { Ordering::Greater } else { Ordering::Less };
                return Ok(if x.cmp(&v) == Some(other) { x } else { v }.value(a));
            }
            Ceil | Floor => return to_num(v.prim(a)).floor(id == Ceil).map_or_else(domain, |n| Ok(n.value(a))),
            Round => {
                let (n, places) = (to_num(v.prim(a)), to_num(x.prim(a)).to_i32());
                if places > 0 {
                    return Ok(n.round(places).unwrap_or_else(Num::Inexact).value(a));
                }
                return n.round(places).and_then(|n| n.floor(false)).map_or_else(domain, |n| Ok(n.value(a)));
            }
            Sum => {
                let mut s = items(v, self)?;
                if !x.is_nil() {
                    let mut out = List::new(a, s.len());
                    for v in s {
                        out.push(prop(*v, x, hint, self)?.unwrap_or(Value::Int(0)));
                    }
                    s = items(Value::array(out.done()), self)?;
                }
                let (mut n, mut total) = (0i64, None);
                for v in s {
                    match (v, &total) {
                        (Value::Int(i), None) if let Some(sum) = n.checked_add(*i) => n = sum,
                        _ => {
                            let sum = total.take().unwrap_or_else(|| to_num(Value::Int(n)));
                            total = num::apply(Op::Add, sum, to_num(v.prim(a)));
                        }
                    }
                }
                return Ok(total.map_or(Value::Int(n), |t| t.value(a)));
            }

            // ---- any value ----
            Size => return Ok(Value::Int(size(v).unwrap_or(0))),
            First => return Ok(self::first(v)),
            Last => return Ok(self::last(v)),
            Default => {
                let mut x = if args.is_empty() { Value::str("") } else { x };
                let allow =
                    matches!(y, Value::Object(o) if find_any(&o, Value::str("allow_false")).is_some_and(Value::truthy));
                let p = v.prim(a);
                if !(p.is_nil() || !p.truthy() && !allow || v.is_empty()) {
                    x = v;
                }
                return Ok(x);
            }
            Date => {
                let format = text(x, a);
                return Ok(match to_date(v, self.opts.now, self.opts.utc_offset.clamp(-86_399, 86_399)) {
                    Some(t) if !format.is_empty() => {
                        t.format(format, out);
                        Value::Undefined
                    }
                    _ => v,
                });
            }

            // ---- arrays ----
            Join => {
                let glue = if args.is_empty() { " " } else { text(x, a) };
                for (i, v) in items(v, self)?.iter().enumerate() {
                    if i > 0 {
                        put(out, glue.as_bytes());
                    }
                    write_text(*v, a, out);
                    if out.len() > max {
                        return exhausted();
                    }
                }
            }
            Concat => {
                let Some(x) = x.elements() else { return fail("concat filter requires an array argument") };
                return Ok(Value::array(a.concat(items(v, self)?, x)));
            }
            Reverse => {
                let s = a.slice(items(v, self)?);
                s.reverse();
                return Ok(Value::array(s));
            }
            Map => {
                let s = items(v, self)?;
                if matches!(x, Value::Str(s) if s.get() == "to_liquid") {
                    return Ok(Value::array(s));
                }
                let mapped = a.fill(s.len(), Value::Nil);
                for (o, v) in mapped.iter_mut().zip(s) {
                    *o = prop(*v, x, hint, self)?.unwrap_or(Value::Nil);
                }
                return Ok(Value::array(mapped));
            }
            Sort | SortNatural => {
                let s = items(v, self)?;
                let out = a.slice(s);
                let mark = a.mark();
                let mut pairs = List::new(a, s.len());
                pairs.extend(s.iter().map(|v| (*v, *v)));
                if !x.is_nil() {
                    let plain =
                        |v: &Value| matches!(v, Value::Nil | Value::Bool(_) | Value::Float(_) | Value::Range(_));
                    if s.iter().any(plain) {
                        return Ok(Value::Nil);
                    }
                    if s.len() > 1 {
                        for p in pairs.iter_mut() {
                            p.0 = prop(p.1, x, hint, self)?.unwrap_or(Value::Nil);
                        }
                    }
                }
                for p in pairs.iter_mut() {
                    p.0 = p.0.prim(a);
                    if id == SortNatural && !p.0.is_nil() {
                        p.0 = Value::str(text(p.0, a));
                    }
                }
                let buf = a.slice(&pairs);
                sort(&mut pairs, buf, &|(x, _), (y, _)| {
                    Ok(match (x, y) {
                        (Value::Str(x), Value::Str(y)) if id == SortNatural => {
                            let lower = |s: &'a str| s.bytes().map(|c| c.to_ascii_lowercase());
                            lower(x.get()).cmp(lower(y.get()))
                        }
                        _ => match order(*x, *y) {
                            Some(o) => o,
                            None if x.is_nil() => Ordering::Greater,
                            None if y.is_nil() => Ordering::Less,
                            None => return fail("cannot sort values of incompatible types"),
                        },
                    })
                })?;
                out.iter_mut().zip(&*pairs).for_each(|(o, p)| *o = p.1);
                // SAFETY: only `out`, which is older, is still needed.
                unsafe { a.rewind(mark) };
                return Ok(Value::array(out));
            }
            Uniq => {
                let s = items(v, self)?;
                let mut out = List::new(a, s.len());
                let mark = a.mark();
                let mut pairs = List::new(a, s.len());
                for v in s {
                    let key = if x.is_nil() { Some(*v) } else { prop(*v, x, hint, self)? };
                    let Some(key) = key else { return Ok(Value::Nil) };
                    pairs.push((key.prim(a), *v));
                }
                uniq(&mut pairs, &mut out, self)?;
                // SAFETY: only `out`, which is older and large enough, is still needed.
                unsafe { a.rewind(mark) };
                return Ok(Value::array(out.done()));
            }
            Where | Reject | Has | Find | FindIndex | Compact => {
                let s = items(v, self)?;
                let mut kept = List::new(a, if matches!(id, Where | Reject | Compact) { s.len() } else { 0 });
                for (i, v) in s.iter().enumerate() {
                    let key = if id == Compact && x.is_nil() { Some(*v) } else { prop(*v, x, hint, self)? };
                    let Some(key) = key else { return Ok(Value::Nil) };
                    let hit = match id {
                        Compact => !key.is_nil(),
                        _ if y.is_nil() => key.truthy(),
                        _ => equal(key, y),
                    };
                    match id {
                        Has if hit => return Ok(Value::Bool(true)),
                        Find if hit => return Ok(*v),
                        FindIndex if hit => return Ok(Value::Int(i as i64)),
                        Where | Compact if hit => kept.push(*v),
                        Reject if !hit => kept.push(*v),
                        _ => {}
                    }
                }
                return match id {
                    Has => Ok(Value::Bool(false)),
                    Find | FindIndex => Ok(Value::Nil),
                    _ => Ok(Value::array(kept.done())),
                };
            }
            Slice => {
                let (offset, len) = (to_integer(x)?, if y.truthy() { to_integer(y)? } else { 1 });
                return Ok(match v.plain() {
                    Value::Array(s) => {
                        Value::array(span(s.len() as i64, offset, len).map_or(&[], |r| &s.get()[r.0..r.1]))
                    }
                    _ => Value::str(substr(input(), offset, len).unwrap_or("")),
                });
            }

            // ---- text ----
            Append => {
                if !last {
                    let joined = a.concat(input().as_bytes(), text(x, a).as_bytes());
                    // SAFETY: two valid UTF-8 strings joined.
                    return Ok(Value::str(unsafe { core::str::from_utf8_unchecked(joined) }));
                }
                write_text(v, a, out);
                write_text(x, a, out);
            }
            Prepend => {
                write_text(x, a, out);
                write_text(v, a, out);
            }
            Upcase | Downcase => case(input(), id == Upcase, out),
            Capitalize => {
                let mut chars = input().chars();
                if let Some(c) = chars.next() {
                    title(c, out);
                    case(chars.as_str(), false, out);
                }
            }
            Strip => return Ok(Value::str(input().trim_matches(is_strippable))),
            Lstrip => return Ok(Value::str(input().trim_start_matches(is_strippable))),
            Rstrip => return Ok(Value::str(input().trim_end_matches(is_strippable))),
            // These keep nil as it is instead of turning it into an empty string.
            Escape | UrlEncode | UrlDecode | Truncate | TruncateWords | Squish if v.is_nil() => return Ok(Value::Nil),
            Squish => {
                for (i, w) in input().trim_matches(is_strippable).split(is_space).filter(|w| !w.is_empty()).enumerate()
                {
                    if i > 0 {
                        out.push(b' ');
                    }
                    put(out, w.as_bytes());
                }
            }
            Escape => rewrite(input(), out, |_, c| entity(c)),
            EscapeOnce => {
                let s = input();
                rewrite(s, out, |i, c| if c == b'&' && is_entity(&s.as_bytes()[i + 1..]) { None } else { entity(c) });
            }
            StripHtml => {
                let mut kept = Vec::new();
                cut(input(), &[("<script", "</script>"), ("<!--", "-->"), ("<style", "</style>")], &mut kept);
                // SAFETY: whole ASCII-delimited parts were removed from a valid string.
                cut(unsafe { core::str::from_utf8_unchecked(&kept) }, &[("<", ">")], out);
            }
            StripNewlines => breaks(input(), "", out),
            NewlineToBr => breaks(input(), "<br />\n", out),
            Replace | Remove => replace(input(), text(x, a), text(y, a), usize::MAX, max, out)?,
            ReplaceFirst | RemoveFirst => replace(input(), text(x, a), text(y, a), 1, max, out)?,
            ReplaceLast | RemoveLast => {
                let (s, pat) = (input(), text(x, a));
                let Some(i) = s.rfind(pat) else { return Ok(Value::str(s)) };
                for part in [&s[..i], text(y, a), &s[i + pat.len()..]] {
                    put(out, part.as_bytes());
                }
            }
            Truncate => {
                let (s, len) = (input(), if args.is_empty() { 50 } else { to_integer(x)? });
                let tail = if args.len() < 2 { "..." } else { text(y, a) };
                if s.len() as i64 <= len || s.chars().count() as i64 <= len {
                    return Ok(Value::str(s));
                }
                let keep = len.saturating_sub(tail.chars().count() as i64).max(0);
                out.extend_from_slice(substr(s, 0, keep).unwrap_or("").as_bytes());
                put(out, tail.as_bytes());
            }
            TruncateWords => {
                let (s, max) = (input(), if args.is_empty() { 15 } else { to_integer(x)?.max(1) });
                let (mut rest, from) = (s.trim_start_matches(is_space), out.len());
                for i in 0..max {
                    let Some(end) = rest.find(is_space) else {
                        out.truncate(from);
                        return Ok(Value::str(s));
                    };
                    if i > 0 {
                        out.push(b' ');
                    }
                    out.extend_from_slice(&rest.as_bytes()[..end]);
                    rest = rest[end..].trim_start_matches(is_space);
                }
                out.extend_from_slice(if args.len() < 2 { "..." } else { text(y, a) }.as_bytes());
            }
            Split => {
                let (s, pat) = (input(), text(x, a));
                let mut parts = List::new(a, 0);
                match pat {
                    " " => parts.extend(s.split(is_space).filter(|p| !p.is_empty()).map(Value::str)),
                    "" => parts.extend(s.char_indices().map(|(i, c)| Value::str(&s[i..i + c.len_utf8()]))),
                    // One byte: a scan beats setting up a substring search.
                    _ if pat.len() == 1 => {
                        let mut from = 0;
                        for (i, c) in s.bytes().enumerate() {
                            if c == pat.as_bytes()[0] {
                                parts.push(Value::str(&s[from..i]));
                                from = i + 1;
                            }
                        }
                        parts.push(Value::str(&s[from..]));
                    }
                    _ => parts.extend(s.split(pat).map(Value::str)),
                }
                while parts.last().is_some_and(|p| p.is_empty()) {
                    parts.pop();
                }
                return Ok(Value::array(parts.done()));
            }
            UrlEncode => {
                for &c in input().as_bytes() {
                    let hex = b"0123456789ABCDEF";
                    match c {
                        b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'-' | b'.' | b'_' | b'~' => out.push(c),
                        b' ' => out.push(b'+'),
                        _ => out.extend_from_slice(&[b'%', hex[c as usize >> 4], hex[c as usize & 15]]),
                    }
                }
            }
            UrlDecode => {
                let (s, mut i, from) = (input().as_bytes(), 0, out.len());
                let hex = |i: usize| s.get(i).and_then(|c| (*c as char).to_digit(16));
                while i < s.len() {
                    match (s[i], hex(i + 1), hex(i + 2)) {
                        (b'%', Some(h), Some(l)) => {
                            out.push((h * 16 + l) as u8);
                            i += 2;
                        }
                        (b'+', ..) => out.push(b' '),
                        (c, ..) => out.push(c),
                    }
                    i += 1;
                }
                if core::str::from_utf8(&out[from..]).is_err() {
                    return fail("invalid byte sequence in UTF-8");
                }
            }
            Base64Encode | Base64UrlEncode => encode64(input().as_bytes(), id == Base64UrlEncode, out),
            Base64Decode | Base64UrlDecode => {
                let Some(s) = decode64(input().as_bytes(), id == Base64UrlDecode) else {
                    let name = if id == Base64Decode { "base64_decode" } else { "base64_url_safe_decode" };
                    return Err(Error::new(&cat(&["invalid base64 provided to ", name])).into());
                };
                // Output is always UTF-8, so binary data cannot pass through unchanged.
                out.extend_from_slice(alloc::string::String::from_utf8_lossy(&s).as_bytes());
            }
        }
        Ok(Value::Undefined)
    }
}
