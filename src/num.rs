//! Ruby-compatible arithmetic: arbitrary-precision integers and decimal (BigDecimal) floats.
use crate::value::{Arena, Str, Value, put};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// Digit cap for arbitrary-precision results; keeps `x | times: x` loops harmless.
const MAX_DIGITS: usize = 10_000;

/// Integer: machine-sized when possible, otherwise sign and decimal digits (most significant first).
#[derive(Clone)]
pub enum Big {
    Small(i128),
    Large(bool, Vec<u8>),
}
use Big::*;

fn trim(mut d: Vec<u8>) -> Vec<u8> {
    let zeros = d.iter().take_while(|c| **c == 0).count();
    d.drain(..zeros);
    d
}
fn cmp_mag(a: &[u8], b: &[u8]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}
/// `a + b`, or `a - b` for `a >= b`, on digit strings.
fn add_mag(a: &[u8], b: &[u8], sub: bool) -> Vec<u8> {
    let n = a.len().max(b.len()) + 1;
    let (mut out, mut carry) = (alloc::vec![0; n], 0i8);
    let digit = |d: &[u8], i: usize| if i < d.len() { d[d.len() - 1 - i] as i8 } else { 0 };
    for i in 0..n {
        let y = digit(b, i);
        let v = digit(a, i) + if sub { -y } else { y } + carry;
        carry = v.div_euclid(10);
        out[n - 1 - i] = v.rem_euclid(10) as u8;
    }
    trim(out)
}

impl Big {
    fn parts(&self) -> (bool, Vec<u8>) {
        match self {
            Large(n, d) => (*n, d.clone()),
            Small(v) => {
                let (mut m, mut d) = (v.unsigned_abs(), Vec::new());
                while m > 0 {
                    d.push((m % 10) as u8);
                    m /= 10;
                }
                d.reverse();
                (*v < 0, d)
            }
        }
    }
    fn from(neg: bool, d: Vec<u8>) -> Big {
        if d.len() > 38 {
            return Large(neg, d);
        }
        let m = d.iter().fold(0i128, |n, d| n * 10 + *d as i128);
        Small(if neg { -m } else { m })
    }
    /// `digits` is ASCII `[-+]?\d+`, already validated.
    fn parse(digits: &str) -> Big {
        let neg = digits.starts_with('-');
        Big::from(neg, trim(digits.bytes().filter(u8::is_ascii_digit).map(|c| c - b'0').collect()))
    }
    fn is_neg(&self) -> bool {
        matches!(self, Small(i128::MIN..0) | Large(true, _))
    }
    fn value_i128(&self) -> i128 {
        match self {
            Small(v) => *v,
            Large(neg, _) => {
                if *neg {
                    i128::MIN
                } else {
                    i128::MAX
                }
            }
        }
    }
    fn is_zero(&self) -> bool {
        matches!(self, Small(0))
    }
    fn neg(self) -> Big {
        match self {
            Small(v) => Small(-v),
            Large(n, d) => Large(!n, d),
        }
    }
    fn add(&self, o: &Big) -> Big {
        if let (Small(a), Small(b)) = (self, o)
            && let Some(v) = a.checked_add(*b)
        {
            return Small(v);
        }
        let ((sa, a), (sb, b)) = (self.parts(), o.parts());
        if sa == sb {
            Big::from(sa, add_mag(&a, &b, false))
        } else if cmp_mag(&a, &b).is_ge() {
            Big::from(sa, add_mag(&a, &b, true))
        } else {
            Big::from(sb, add_mag(&b, &a, true))
        }
    }
    fn mul(&self, o: &Big) -> Big {
        if let (Small(a), Small(b)) = (self, o)
            && let Some(v) = a.checked_mul(*b)
        {
            return Small(v);
        }
        let ((sa, a), (sb, b)) = (self.parts(), o.parts());
        let mut out = alloc::vec![0u32; a.len() + b.len()];
        for (i, x) in a.iter().enumerate() {
            for (j, y) in b.iter().enumerate() {
                out[i + j + 1] += (x * y) as u32;
            }
        }
        for i in (1..out.len()).rev() {
            out[i - 1] += out[i] / 10;
            out[i] %= 10;
        }
        Big::from(sa != sb, trim(out.into_iter().map(|d| d as u8).collect()))
    }
    /// Floored division; `o` is not zero.
    fn div_rem(&self, o: &Big) -> (Big, Big) {
        let (q, r) = if let (Small(a), Small(b)) = (self, o) {
            (Small(a.wrapping_div(*b)), Small(a.wrapping_rem(*b)))
        } else {
            let ((sa, a), (sb, b)) = (self.parts(), o.parts());
            let (mut q, mut r) = (Vec::with_capacity(a.len()), Vec::new());
            for d in a {
                r.push(d);
                r = trim(r);
                let mut n = 0;
                while cmp_mag(&r, &b).is_ge() {
                    r = add_mag(&r, &b, true);
                    n += 1;
                }
                q.push(n);
            }
            (Big::from(sa != sb, trim(q)), Big::from(sa, r))
        };
        if !r.is_zero() && r.is_neg() != o.is_neg() { (q.add(&Small(-1)), r.add(o)) } else { (q, r) }
    }
    fn scale(&self, k: u32) -> Big {
        if let (Small(v), Some(p)) = (self, 10i128.checked_pow(k))
            && let Some(v) = v.checked_mul(p)
        {
            return Small(v);
        }
        let (neg, mut d) = self.parts();
        if !d.is_empty() {
            d.resize(d.len() + k as usize, 0);
        }
        Big::from(neg, d)
    }
    /// `self / 10^k`, rounded down, or half away from zero.
    fn unscale(&self, k: u32, half: bool) -> Big {
        if let (Small(v), Some(p)) = (self, 10i128.checked_pow(k)) {
            let near = (v.unsigned_abs() + p as u128 / 2) / p as u128;
            return Small(if half { near as i128 * v.signum() } else { v.div_euclid(p) });
        }
        // Dividing by a power of ten only drops digits, however many there are.
        let (neg, mut d) = self.parts();
        let n = d.len().saturating_sub(k as usize);
        let rest = &d[n..];
        let away = if half { rest.len() == k as usize && rest[0] >= 5 } else { neg && rest.iter().any(|d| *d > 0) };
        d.truncate(n);
        let q = Big::from(false, d).add(&Small(away as i128));
        if neg { q.neg() } else { q }
    }
    fn write(&self, out: &mut String) {
        let (neg, d) = self.parts();
        if neg {
            out.push('-');
        }
        if d.is_empty() {
            out.push('0');
        }
        out.extend(d.iter().map(|d| (d + b'0') as char));
    }
    fn value<'a>(&self, a: &'a Arena) -> Value<'a> {
        if let Small(v) = self
            && let Ok(v) = i64::try_from(*v)
        {
            return Value::Int(v);
        }
        let mut s = String::new();
        self.write(&mut s);
        Value::big(a.str(&s))
    }
}

/// `Dec(m, e)` is `m * 10^e`. `Inexact` holds infinities, NaN and quotients on their way out.
pub enum Num {
    Int(Big),
    Dec(Big, i32),
    Inexact(f64),
}
use Num::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
}

/// Parses `[-+]?\d+` of any length.
pub fn int_literal<'a>(s: &str, a: &'a Arena) -> Value<'a> {
    match s.parse() {
        Ok(v) => Value::Int(v),
        Err(_) => Big::parse(s).value(a),
    }
}
/// Ruby's `String#to_i`: leading blanks, sign, digits with single underscores; garbage ends it.
pub fn str_to_int(s: &str) -> Big {
    let s = s.trim_start_matches(crate::is_space);
    let (mut out, mut sep) = (String::new(), true);
    for (i, c) in s.bytes().enumerate() {
        match c {
            b'+' | b'-' if i == 0 => out.push(c as char),
            b'0'..=b'9' => {
                out.push(c as char);
                sep = false;
            }
            b'_' if !sep => sep = true,
            _ => break,
        }
    }
    Big::parse(&out)
}
/// `BigDecimal` for `-?\d+\.\d+`, `to_i` for everything else.
fn str_num(s: &str) -> Num {
    let t = s.trim_matches(crate::is_strippable);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    match t.split_once('.') {
        Some((i, f)) if digits(i.strip_prefix('-').unwrap_or(i)) && digits(f) => {
            let mut m = String::from(i);
            m.push_str(f);
            Dec(Big::parse(&m), -(f.len() as i32))
        }
        _ => Int(str_to_int(s)),
    }
}
fn pow2(n: u32) -> Big {
    if n < 127 {
        return Small(1 << n);
    }
    let half = pow2(n / 2);
    half.mul(&half).mul(&Small(1 << (n % 2)))
}
/// Shortest decimal that round-trips, as mantissa and exponent.
fn float_parts(f: f64) -> (i64, i32) {
    let (x, mut p) = (f.abs(), 1.0);
    for e in 0..8 {
        // At most 15 digits: if it round-trips, it is the unique shortest form.
        let m = x * p + 0.5;
        if m >= 1e15 {
            break;
        }
        let m = m as i64;
        if m as f64 / p == x {
            return (if f < 0.0 { -m } else { m }, -e);
        }
        p *= 10.0;
    }
    // Exact arithmetic: x = m * 2^e. Try 15, 16 and 17 digits until the error is within half a ulp.
    let (frac, e) = (x.to_bits() & ((1 << 52) - 1), (x.to_bits() >> 52) as i32);
    let (m, e) = if e == 0 { (frac, -1074) } else { (frac | 1 << 52, e - 1075) };
    let (num, den) = (Small(m as i128).mul(&pow2(e.max(0) as u32)), pow2(-e.min(0) as u32));
    // Digits before the decimal point; at most one too many.
    let point = ((64 - m.leading_zeros() as i32 + e) * 30103).div_euclid(100_000) + 1;
    let mut n = 15;
    loop {
        let k = n - point;
        let (a, b) = (num.scale(k.max(0) as u32), den.scale(-k.min(0) as u32));
        let nearest = match a.add(&a).add(&b).div_rem(&b.add(&b)).0 {
            Small(q) => q as i64,
            Large(..) => 0,
        };
        // Below a power of two the neighbouring float is only half as far away, so there the
        // next decimal up may do when the nearest one does not.
        for mut q in nearest..=nearest + (frac == 0) as i64 {
            let diff = Small(q as i128).mul(&b).add(&a.clone().neg());
            let near = if diff.is_neg() && frac == 0 { 4 } else { 2 };
            let diff = if diff.is_neg() { diff.neg() } else { diff };
            let slack = a.add(&diff.mul(&Small(m as i128 * near)).neg());
            if !slack.is_neg() && (m % 2 == 0 || !slack.is_zero()) || n == 18 {
                let mut e = -k;
                while q % 10 == 0 && q != 0 {
                    q /= 10;
                    e += 1;
                }
                return (if f < 0.0 { -q } else { q }, e);
            }
        }
        n += 1;
    }
}
/// `[-+]?\d+(\.\d*)?([eE][-+]?\d+)?`, already validated.
pub fn parse_float(s: &str) -> f64 {
    let (mut digits, mut e, mut point) = (Vec::new(), 0i32, false);
    let (mut m, mut n) = (0i128, 0);
    let (body, exp) = s.split_once(['e', 'E']).unwrap_or((s, ""));
    for c in body.bytes() {
        match c {
            b'.' => point = true,
            b'0'..=b'9' if n < 30 => {
                m = m * 10 + (c - b'0') as i128;
                n += (m > 0) as u32;
                e -= point as i32;
            }
            // Later digits only matter for breaking ties, and 780 are always enough for that.
            b'0'..=b'9' => {
                if digits.len() < 780 {
                    digits.push(c - b'0');
                } else if c != b'0' {
                    digits[779] = 1;
                }
                e = e.saturating_add(!point as i32);
            }
            _ => {}
        }
    }
    let x = clamp(str_to_int(exp).value_i128(), 1 << 20);
    let v = if digits.is_empty() {
        dec_to_f64(&Small(m), e.saturating_add(x))
    } else {
        let n = digits.len() as i32;
        let m = Small(m).scale(n as u32).add(&Big::from(false, trim(digits)));
        dec_to_f64(&m, e.saturating_add(x).saturating_sub(n))
    };
    if s.starts_with('-') { -v } else { v }
}
fn clamp(v: i128, max: i32) -> i32 {
    v.clamp(-max as i128, max as i128) as i32
}
fn dec_to_f64(m: &Big, e: i32) -> f64 {
    if let Small(v) = m
        && v.unsigned_abs() < 1 << 53
        && e.unsigned_abs() <= 22
    {
        // Both operands are exact, so the single operation rounds correctly.
        let mut p = 1.0;
        for _ in 0..e.abs() {
            p *= 10.0;
        }
        return if e < 0 { *v as f64 / p } else { *v as f64 * p };
    }
    let neg = m.is_neg();
    let sign = if neg { -1.0 } else { 1.0 };
    let digits = match m {
        Small(v) => v.unsigned_abs().checked_ilog10().map_or(0, |n| n as i32 + 1),
        Large(_, d) => d.len() as i32,
    };
    let point = digits.saturating_add(e);
    if digits == 0 || point < -330 {
        return sign * 0.0;
    }
    if point > 310 {
        return sign * f64::INFINITY;
    }
    // |m| * 10^e = q * 2^-s with a q of about 64 bits, then round that to 53 (or fewer) by hand.
    let m = if neg { m.clone().neg() } else { m.clone() };
    let s = 64 - point * 3322 / 1000;
    let num = m.scale(e.max(0) as u32).mul(&pow2(s.max(0) as u32));
    let den = Small(1).scale(-e.min(0) as u32).mul(&pow2(-s.min(0) as u32));
    let (q, r) = num.div_rem(&den);
    let q = q.value_i128() as u128;
    let drop = (128 - q.leading_zeros() as i32 - 53).max(s - 1074);
    let (mut hi, low, half) = (q >> drop, q & ((1 << drop) - 1), 1 << (drop - 1));
    if low > half || low == half && (!r.is_zero() || hi % 2 == 1) {
        hi += 1;
    }
    let k = drop - s;
    let unit = if k < -1022 { 1 << (k + 1074) } else { ((k + 1023) as u64) << 52 };
    sign * hi as f64 * f64::from_bits(unit)
}

/// Liquid's `to_number`: anything that is not numeric or a string counts as 0.
pub fn to_num(v: Value) -> Num {
    match v {
        Value::Int(i) => Int(Small(i as i128)),
        Value::Float(f) if f.is_finite() => {
            let (m, e) = float_parts(f);
            Dec(Small(m as i128), e)
        }
        Value::Float(f) => Inexact(f),
        Value::Big(s) => Int(Big::parse(&s)),
        Value::Str(s) => str_num(&s),
        _ => Int(Small(0)),
    }
}
impl Num {
    fn split(self) -> Result<(Big, i32), f64> {
        match self {
            Int(m) => Ok((m, 0)),
            Dec(m, e) => Ok((m, e)),
            Inexact(f) => Err(f),
        }
    }
    fn f64(&self) -> f64 {
        match self {
            Int(m) => dec_to_f64(m, 0),
            Dec(m, e) => dec_to_f64(m, *e),
            Inexact(f) => *f,
        }
    }
    pub fn value(self, a: &Arena) -> Value<'_> {
        match self {
            Int(m) => m.value(a),
            n => Value::Float(n.f64() + 0.0),
        }
    }
    pub fn abs(self) -> Num {
        match self {
            Int(m) if m.is_neg() => Int(m.neg()),
            Dec(m, e) if m.is_neg() => Dec(m.neg(), e),
            Inexact(f) => Inexact(f.abs()),
            n => n,
        }
    }
    pub fn cmp(&self, o: &Num) -> Option<Ordering> {
        let (a, b) = match (self, o) {
            (Inexact(_), _) | (_, Inexact(_)) => {
                // Finite operands only need the right sign against an infinity.
                let f = |n: &Num| if let Inexact(f) = n { *f } else { 0.0 };
                return f(self).partial_cmp(&f(o));
            }
            (Int(a) | Dec(a, _), Int(b) | Dec(b, _)) => (a, b),
        };
        let e = |n: &Num| if let Dec(_, e) = n { *e } else { 0 };
        let (ea, eb) = (e(self), e(o));
        let low = ea.min(eb);
        let d = a.scale((ea - low) as u32).add(&b.scale((eb - low) as u32).neg());
        Some(if d.is_zero() {
            Ordering::Equal
        } else if d.is_neg() {
            Ordering::Less
        } else {
            Ordering::Greater
        })
    }
    /// Rounds to `places` decimals, half away from zero. `None` for infinities and NaN.
    pub fn round(self, places: i32) -> Result<Num, f64> {
        let int = matches!(self, Int(_));
        let (m, e) = self.split()?;
        let cut = e.saturating_add(places).saturating_neg();
        let wrap = |m, e| if int { Int(m) } else { Dec(m, e) };
        if cut <= 0 {
            return Ok(wrap(m, e));
        }
        let q = m.unscale(cut as u32, true);
        Ok(if int { Int(q.scale(cut as u32)) } else { Dec(q, -places) })
    }
    /// Integer part towards negative (`up == false`) or positive infinity.
    pub fn floor(self, up: bool) -> Result<Num, f64> {
        let (m, e) = self.split()?;
        if e >= 0 {
            return Ok(Int(m.scale(e as u32)));
        }
        let m = if up { m.neg() } else { m };
        let q = m.unscale(e.unsigned_abs(), false);
        Ok(Int(if up { q.neg() } else { q }))
    }
    pub fn to_i32(&self) -> i32 {
        self.f64() as i32
    }
}

/// `None` means division by zero.
pub fn apply(op: Op, x: Num, y: Num) -> Option<Num> {
    let int = matches!((&x, &y), (Int(_), Int(_)));
    let (fx, fy) = if int { (0.0, 0.0) } else { (x.f64(), y.f64()) };
    let ((a, ea), (b, eb)) = match (x.split(), y.split()) {
        (Ok(a), Ok(b)) => (a, b),
        _ => {
            return Some(Inexact(match op {
                Op::Add => fx + fy,
                Op::Sub => fx - fy,
                Op::Mul => fx * fy,
                Op::Div => fx / fy,
                Op::Mod if fy == 0.0 => return None,
                // BigDecimal: an infinite divisor leaves the dividend, or itself if signs differ.
                Op::Mod if fx.is_finite() && fy.is_infinite() => {
                    let v = if fx == 0.0 || (fx < 0.0) == (fy < 0.0) { fx } else { fy };
                    return Some(if v.is_finite() { to_num(Value::Float(v)) } else { Inexact(v) });
                }
                Op::Mod => f64::NAN,
            }));
        }
    };
    let digits = |m: &Big, e: i32| if let Large(_, d) = m { d.len() } else { 0 } + e.unsigned_abs() as usize;
    if digits(&a, ea) + digits(&b, eb) > MAX_DIGITS {
        return Some(Inexact(if op == Op::Mod { f64::NAN } else { f64::INFINITY }));
    }
    let wrap = |m, e| Some(if int { Int(m) } else { Dec(m, e) });
    if op == Op::Mul {
        return wrap(a.mul(&b), ea + eb);
    }
    if b.is_zero() && matches!(op, Op::Div | Op::Mod) {
        return if int || op == Op::Mod { None } else { Some(Inexact(fx / 0.0)) };
    }
    if op == Op::Div && !int {
        let e = ea.min(eb);
        if let (Small(x), Small(y)) = (a.scale((ea - e) as u32), b.scale((eb - e) as u32))
            && x.unsigned_abs().max(y.unsigned_abs()) < 1 << 53
        {
            // The same quotient of two exact integers, rounded once by the hardware.
            return Some(Inexact(x as f64 / y as f64));
        }
        // 40 extra digits: far beyond f64, so the final conversion rounds correctly.
        let neg = a.is_neg() != b.is_neg();
        let abs = |m: Big| if m.is_neg() { m.neg() } else { m };
        let (a, b) = (abs(a), abs(b));
        let extra = 40 + if let Large(_, d) = &b { d.len() as u32 } else { 0 };
        let q = a.scale(extra).div_rem(&b).0;
        return Some(Dec(if neg { q.neg() } else { q }, ea - eb - extra as i32));
    }
    let e = ea.min(eb);
    let (a, b) = (a.scale((ea - e) as u32), b.scale((eb - e) as u32));
    match op {
        Op::Add => wrap(a.add(&b), e),
        Op::Sub => wrap(a.add(&b.neg()), e),
        Op::Div => wrap(a.div_rem(&b).0, 0),
        _ => wrap(a.div_rem(&b).1, e),
    }
}

/// Numeric comparison without precision loss; `None` if either side is not a number (or is NaN).
pub fn compare(a: Value, b: Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Int(a), Value::Int(b)) => Some(a.cmp(&b)),
        (Value::Float(a), Value::Float(b)) => a.partial_cmp(&b),
        (Value::Int(_) | Value::Float(_) | Value::Big(_), Value::Int(_) | Value::Float(_) | Value::Big(_)) => {
            exact(a).cmp(&exact(b))
        }
        _ => None,
    }
}
/// The float that an integer is equal to, if there is one.
pub fn as_float(v: Value) -> Option<f64> {
    let f = match v {
        Value::Int(i) => i as f64,
        // No float has more digits.
        Value::Big(s) if s.len() < 311 => to_num(v).f64(),
        _ => return None,
    };
    (compare(v, Value::Float(f)) == Some(Ordering::Equal)).then_some(f)
}
/// Like `to_num`, but keeps integral floats exact instead of using their shortest decimal.
fn exact(v: Value) -> Num {
    match v {
        Value::Float(f) if f.abs() < 1e38 && (f as i128) as f64 == f => Int(Small(f as i128)),
        v => to_num(v),
    }
}

const PAIRS: [u8; 200] = {
    let (mut t, mut i) = ([0; 200], 0);
    while i < 100 {
        t[i * 2] = b'0' + (i / 10) as u8;
        t[i * 2 + 1] = b'0' + (i % 10) as u8;
        i += 1;
    }
    t
};
/// Decimal digits of `v`, written to the end of `buf`.
#[inline]
pub fn int_text(v: i64, buf: &mut [u8; 20]) -> &str {
    let (mut i, mut n) = (20, v.unsigned_abs());
    while n >= 100 {
        let d = (n % 100) as usize * 2;
        n /= 100;
        i -= 2;
        buf[i..i + 2].copy_from_slice(&PAIRS[d..d + 2]);
    }
    if n >= 10 {
        i -= 2;
        buf[i..i + 2].copy_from_slice(&PAIRS[n as usize * 2..n as usize * 2 + 2]);
    } else {
        i -= 1;
        buf[i] = b'0' + n as u8;
    }
    if v < 0 {
        i -= 1;
        buf[i] = b'-';
    }
    // SAFETY: ASCII digits and a sign.
    unsafe { core::str::from_utf8_unchecked(&buf[i..]) }
}
pub fn write_int(v: i64, out: &mut Vec<u8>) {
    put(out, int_text(v, &mut [0; 20]).as_bytes());
}
/// Ruby's `Float#to_s`.
pub fn write_float(f: f64, out: &mut Vec<u8>) {
    if !f.is_finite() {
        let s: &[u8] = if f.is_nan() {
            b"NaN"
        } else if f > 0.0 {
            b"Infinity"
        } else {
            b"-Infinity"
        };
        return out.extend_from_slice(s);
    }
    if f.is_sign_negative() {
        out.push(b'-');
    }
    let (m, mut e) = float_parts(f.abs());
    let at = out.len();
    write_int(m, out);
    while out.len() - at > 1 && out.last() == Some(&b'0') {
        out.pop();
        e += 1;
    }
    let n = (out.len() - at) as i32;
    // Position of the decimal point relative to the first digit.
    let point = n + e;
    if m == 0 {
        out.extend_from_slice(b".0");
    } else if !(-3..=15).contains(&point) && point >= n || point < -3 {
        out.insert(at + 1, b'.');
        if n == 1 {
            out.push(b'0');
        }
        let x = point - 1;
        out.extend_from_slice(if x < 0 { b"e-" } else { b"e+" });
        if x.abs() < 10 {
            out.push(b'0');
        }
        write_int(x.abs() as i64, out);
    } else if point <= 0 {
        let zeros = core::iter::repeat_n(b'0', -point as usize);
        out.splice(at..at, b"0.".iter().copied().chain(zeros));
    } else if point >= n {
        out.extend(core::iter::repeat_n(b'0', (point - n) as usize));
        out.extend_from_slice(b".0");
    } else {
        out.insert(at + point as usize, b'.');
    }
}
/// Ruby's `Integer#size`: bytes in the machine representation.
pub fn int_size(v: Str) -> i64 {
    // log2(10) / 8 bytes per digit, rounded up to whole words.
    let bytes = v.trim_start_matches('-').len() as i64 * 3322 / 8000 + 1;
    (bytes + 7) / 8 * 8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(f: f64) {
        let std = std::format!("{f:e}");
        assert_eq!(parse_float(&std).to_bits(), f.to_bits(), "parse {std}");
        let (m, e) = float_parts(f);
        assert_eq!(parse_float(&std::format!("{m}e{e}")).to_bits(), f.to_bits(), "round trip {std}");
        let digits = |s: &str| s.bytes().filter(u8::is_ascii_digit).collect::<Vec<_>>();
        let mine = std::format!("{}", m.abs());
        assert_eq!(digits(mine.trim_end_matches('0')), digits(std.split('e').next().unwrap()), "shortest {std}");
    }

    /// Dropping digits against real division, on both sides of the `i128` limit.
    #[test]
    fn unscale() {
        let show = |b: Big| {
            let mut s = String::new();
            b.write(&mut s);
            s
        };
        for digits in ["0", "4", "5", "15", "25", "149", "150", "99999", "50000"] {
            for zeros in [0, 3, 36, 45] {
                for sign in ["", "-"] {
                    let m = Big::parse(&(String::from(sign) + digits + &"0".repeat(zeros) + "1"));
                    for k in [1, 2, 5, 37, 38, 39, 40, 48, 60] {
                        let one = Small(1).scale(k);
                        assert_eq!(show(m.unscale(k, false)), show(m.div_rem(&one).0));
                        let abs = if m.is_neg() { m.clone().neg() } else { m.clone() };
                        let q = abs.add(&abs).add(&one).div_rem(&one.add(&one)).0;
                        assert_eq!(show(m.unscale(k, true)), show(if m.is_neg() { q.neg() } else { q }));
                    }
                }
            }
        }
    }

    /// Our float conversions against the standard library's, over random bit patterns.
    #[test]
    fn floats() {
        let mut x = 0x2545_f491_4f6c_dd1du64;
        for i in 0..60_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let f = match i % 5 {
                0 => f64::from_bits(x),
                1 => (x % 1_000_000_007) as f64 / 1e4,
                2 => (x % 1000) as f64 / 7.0,
                3 => f64::from_bits((x % 2046 + 1) << 52), // powers of two
                _ => (x >> 11) as f64 / (1u64 << 53) as f64,
            };
            // Extreme exponents are slow without optimisations; sample them.
            if f.is_finite() && f != 0.0 && (i % 50 == 0 || (1e-15..1e30).contains(&f.abs())) {
                check(f);
            }
        }
        for s in [
            "5e-324",
            "2.2250738585072014e-308",
            "1.7976931348623157e308",
            "2.2250738585072011e-308",
            "1e23",
            "9007199254740993",
            "9007199254740993.00000000000000000000000000000000000000001",
            "0.1",
            "1e400",
            "1e-400",
            "123456789012345678901234567890e-20",
        ] {
            assert_eq!(parse_float(s).to_bits(), s.parse::<f64>().unwrap().to_bits(), "{s}");
        }
    }
}
