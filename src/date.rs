//! `Time.parse` heuristics and `strftime`, as Ruby does them.
use crate::num::write_int;
use alloc::vec::Vec;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub struct Time {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    min: i64,
    sec: i64,
    nanos: i64,
    offset: i64,
}

/// Days since 1970-01-01 (proleptic Gregorian). Wraps for absurd years; only `%s` can tell.
fn days(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year.wrapping_sub(1) } else { year };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era.wrapping_mul(146_097).wrapping_add(yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468)
}
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}

/// A scanned number together with its digit count.
type Part = (i64, usize);

struct Scan<'a>(&'a [u8], usize);
impl<'a> Scan<'a> {
    fn peek(&self) -> u8 {
        self.0.get(self.1).copied().unwrap_or(0)
    }
    fn eat(&mut self, set: &[u8]) -> bool {
        let hit = self.1 < self.0.len() && set.contains(&self.peek());
        self.1 += hit as usize;
        hit
    }
    fn blanks(&mut self) {
        while self.eat(b" \t\n\r\x0b\x0c") {}
    }
    fn num(&mut self, max: usize) -> Option<Part> {
        let (start, mut n) = (self.1, 0i64);
        while self.peek().is_ascii_digit() && self.1 - start < max {
            n = n.saturating_mul(10).saturating_add((self.peek() - b'0') as i64);
            self.1 += 1;
        }
        (self.1 > start).then_some((n, self.1 - start))
    }
    fn word(&mut self) -> &'a [u8] {
        let start = self.1;
        while self.peek().is_ascii_alphabetic() {
            self.1 += 1;
        }
        &self.0[start..self.1]
    }
    /// `z`, `utc`, `est`, `+09:00`, `gmt-3`, ... as seconds east of UTC.
    fn zone(&mut self) -> Option<i64> {
        self.blanks();
        let start = self.1;
        let name = self.word();
        let base = match name {
            b"" | b"z" | b"utc" | b"gmt" | b"ut" | b"wet" => 0,
            b"bst" | b"cet" | b"west" => 1,
            b"cest" | b"eet" => 2,
            b"msk" => 3,
            b"ist" => return Some(19_800),
            b"kst" | b"jst" => 9,
            b"edt" => -4,
            b"est" | b"cdt" => -5,
            b"cst" | b"mdt" => -6,
            b"mst" | b"pdt" => -7,
            b"pst" => -8,
            _ => {
                self.1 = start;
                return None;
            }
        };
        let sign = if self.peek() == b'-' { -1 } else { 1 };
        if self.eat(b"+-") {
            let (h, n) = self.num(4)?;
            let secs = if n > 2 {
                h / 100 * 3600 + h % 100 * 60
            } else {
                let m = if self.eat(b":") { self.num(2)?.0 } else { 0 };
                h * 3600 + m * 60
            };
            return Some(sign * secs);
        }
        (!name.is_empty()).then_some(base * 3600)
    }
}

fn month_of(w: &[u8]) -> Option<i64> {
    let m = MONTHS.iter().position(|m| w.len() >= 3 && m.as_bytes()[..3].eq_ignore_ascii_case(&w[..3]))?;
    Some(m as i64 + 1)
}

impl Time {
    pub fn at(secs: i64, offset: i64) -> Time {
        let t = secs.saturating_add(offset).clamp(-(1 << 55), 1 << 55);
        let (year, month, day) = civil(t.div_euclid(86_400));
        let s = t.rem_euclid(86_400);
        Time { year, month, day, hour: s / 3600, min: s / 60 % 60, sec: s % 60, nanos: 0, offset }
    }

    /// `text` must be lowercase. `now` fills in missing leading fields.
    pub fn parse(text: &str, now: i64, local: i64) -> Option<Time> {
        let mut buf = Vec::from(text);
        let (mut hms, mut nanos, mut offset) = ([None; 3], 0, None);
        // Time of day: the first number followed by `:` or am/pm.
        let mut i = 0;
        while i < buf.len() {
            let mut s = Scan(&buf, i);
            let Some((hour, len)) = s.num(99) else {
                i += 1;
                continue;
            };
            let end = s.1;
            let mut found = false;
            if len <= 2
                && s.eat(b":")
                && let Some((m, _)) = s.num(2)
            {
                found = true;
                hms = [Some(hour), Some(m), None];
                if s.eat(b":")
                    && let Some((x, _)) = s.num(2)
                {
                    hms[2] = Some(x);
                    if matches!(s.peek(), b'.' | b',') {
                        s.1 += 1;
                        let (f, n) = s.num(9).unwrap_or((0, 9));
                        nanos = f * 10i64.pow(9 - n as u32);
                        s.num(99);
                    }
                }
            }
            let at = s.1;
            s.blanks();
            let meridian = match s.word() {
                b"am" => Some(0),
                b"pm" => Some(12),
                _ => None,
            };
            match meridian {
                Some(add) if len <= 2 && (found || hour <= 12) => {
                    hms[0] = Some(if hour > 12 { hour } else { hour % 12 + add });
                    found = true;
                }
                _ => s.1 = at,
            }
            if found {
                offset = s.zone();
                let stop = s.1;
                buf[i..stop].fill(b' ');
                break;
            }
            i = end;
        }

        // Date: [year, month, day], still ambiguous.
        let (mut y, mut m, mut d, mut yday) = (None::<Part>, None::<Part>, None::<Part>, None);
        let month = (0..buf.len()).find_map(|i| {
            let start = buf[i].is_ascii_alphabetic() && (i == 0 || !buf[i - 1].is_ascii_alphabetic());
            let mut s = Scan(&buf, i);
            Some((month_of(if start { s.word() } else { b"" })?, i, s.1))
        });
        if let Some((name, start, end)) = month {
            m = Some((name, 2));
            // "5th June" - a number directly before the name.
            let head = buf[..start].trim_ascii_end();
            let head = head.strip_suffix(b"-").unwrap_or(head);
            let tail = head.len() - head.iter().rev().take_while(|c| c.is_ascii_alphabetic()).count();
            let digits = head[..tail].iter().rev().take_while(|c| c.is_ascii_digit()).count();
            d = Scan(&head[tail - digits..tail], 0).num(99);
            let mut s = Scan(&buf, end);
            while s.eat(b" .,-'") {}
            let next = s.num(99);
            if d.is_some() {
                y = next;
            } else {
                d = next;
                s.word();
                while s.eat(b" ,-'") {}
                y = s.num(99);
            }
            if y.is_none() && d.is_some_and(|d| d.1 > 2) {
                (y, d) = (d, None);
            }
        } else if let Some(i) = buf.iter().position(u8::is_ascii_digit) {
            let mut s = Scan(&buf, i);
            let first = s.num(99);
            let sep = s.peek();
            let joined = matches!(sep, b'-' | b'/' | b'.');
            s.1 += 1;
            if joined && let Some(second) = s.num(99) {
                if s.eat(&[sep]) {
                    (y, m, d) = (first, Some(second), s.num(99));
                } else if sep == b'-' && second.1 == 3 {
                    (y, yday) = (first, Some(second.0));
                } else if sep == b'/' {
                    (m, d) = (first, Some(second));
                } else {
                    return None;
                }
            } else {
                // Unseparated digits: [yy]yymmdd[t]hhmmss, mmdd, dd.
                let (_, n) = first?;
                let mut s = Scan(&buf, i);
                match n {
                    2 => d = s.num(2),
                    3 => yday = s.num(3).map(|d| d.0),
                    4 => (m, d) = (s.num(2), s.num(2)),
                    6 | 12 => (y, m, d) = (s.num(2), s.num(2), s.num(2)),
                    7 => (y, yday) = (s.num(4), s.num(3).map(|d| d.0)),
                    8 | 14 => (y, m, d) = (s.num(4), s.num(2), s.num(2)),
                    _ => return None,
                }
                s.eat(b"t");
                if n >= 6 && hms[0].is_none() {
                    hms = [0; 3].map(|_| s.num(2).map(|d| d.0));
                    offset = s.zone();
                }
            }
        }
        if d.is_some_and(|d| d.1 > 2) {
            (y, d) = (d, y);
        }
        let (mut y, mut m, mut d) = (
            y.map(|(v, n)| if n > 2 { v } else { v + if v >= 69 { 1900 } else { 2000 } }),
            m.map(|m| m.0),
            d.map(|d| d.0),
        );
        if y.is_none() && m.is_none() && d.is_none() && yday.is_none() && hms[0].is_none() {
            return None;
        }
        let zone = offset.unwrap_or(local);
        let now = Time::at(now, zone);
        if let Some(n) = yday {
            let (_, month, day) = civil(days(y.unwrap_or(now.year), 1, 1) + n - 1);
            (m, d) = (Some(month), Some(day));
        }
        if y.is_none() {
            y = Some(now.year);
            if m.is_none() {
                m = Some(now.month);
                d = d.or(Some(now.day));
            }
        }
        let (year, month, day) = (y?, m.unwrap_or(1), d.unwrap_or(1));
        let [hour, min, sec] = hms.map(|v| v.unwrap_or(0));
        let ok = (1..=12).contains(&month) && (1..=31).contains(&day) && hour <= 24 && min < 60 && sec <= 60;
        if !ok || hour == 24 && min + sec > 0 {
            return None;
        }
        // Normalise 30 February and 24:00.
        let extra = hour / 24;
        let (month, day) = if day + extra > 28 {
            let (_, m, d) = civil(days(year.rem_euclid(400) + 2000, month, day + extra));
            (m, d)
        } else {
            (month, day + extra)
        };
        Some(Time { year, month, day, hour: hour % 24, min, sec, nanos, offset: zone })
    }

    fn weekday(&self) -> i64 {
        (days(self.year.rem_euclid(400) + 2000, self.month, self.day) + 4).rem_euclid(7)
    }
    fn yday(&self) -> i64 {
        let y = self.year.rem_euclid(400) + 2000;
        days(y, self.month, self.day) - days(y, 1, 1)
    }
    /// ISO 8601 (year, week).
    fn iso_week(&self) -> (i64, i64) {
        let (w, y) = ((self.weekday() + 6) % 7, self.year);
        let week = (self.yday() - w + 10) / 7;
        let weeks_in = |y: i64| {
            let y = y.rem_euclid(400) + 2000;
            let jan1 = (days(y, 1, 1) + 4).rem_euclid(7);
            let leap = days(y + 1, 1, 1) - days(y, 1, 1) == 366;
            if jan1 == 4 || leap && jan1 == 3 { 53 } else { 52 }
        };
        if week < 1 {
            (y - 1, weeks_in(y - 1))
        } else if week > weeks_in(y) {
            (y + 1, 1)
        } else {
            (y, week)
        }
    }

    pub fn format(&self, fmt: &str, out: &mut Vec<u8>) {
        let f = fmt.as_bytes();
        let mut i = 0;
        while i < f.len() {
            let start = i;
            i += 1;
            if f[start] != b'%' {
                out.push(f[start]);
                continue;
            }
            let (mut pad, mut upper, mut swap, mut colons, mut width) = (0, false, false, 0, 0);
            let c = loop {
                let c = f.get(i).copied().unwrap_or(0);
                i += 1;
                match c {
                    b'-' | b'_' => pad = c,
                    b'0' if width == 0 => pad = c,
                    b'^' => upper = true,
                    b'#' => swap = true,
                    b':' => colons += 1,
                    b'0'..=b'9' => width = (width * 10 + (c - b'0') as usize).min(1024),
                    b'E' | b'O' => {}
                    _ => break c,
                }
            };
            let hour12 = (self.hour + 11) % 12 + 1;
            let (at, mut fill) = (out.len(), b' ');
            let mut num = |v: i64, w: usize, blank: u8| {
                fill = if pad == b'_' {
                    b' '
                } else if pad == b'0' {
                    b'0'
                } else {
                    blank
                };
                let w = if pad == b'-' {
                    0
                } else if width > 0 {
                    width
                } else {
                    w
                };
                let at = out.len();
                if v < 0 {
                    out.push(b'-');
                }
                let digits = out.len();
                write_int(v.wrapping_abs(), out);
                let missing = w.saturating_sub(out.len() - at);
                out.splice(if fill == b'0' { digits..digits } else { at..at }, core::iter::repeat_n(fill, missing));
            };
            match c {
                b'Y' => num(self.year, if self.year < 0 { 5 } else { 4 }, b'0'),
                b'C' => num(self.year.div_euclid(100), 2, b'0'),
                b'y' => num(self.year.rem_euclid(100), 2, b'0'),
                b'm' => num(self.month, 2, b'0'),
                b'd' => num(self.day, 2, b'0'),
                b'e' => num(self.day, 2, b' '),
                b'j' => num(self.yday() + 1, 3, b'0'),
                b'H' => num(self.hour, 2, b'0'),
                b'k' => num(self.hour, 2, b' '),
                b'I' => num(hour12, 2, b'0'),
                b'l' => num(hour12, 2, b' '),
                b'M' => num(self.min, 2, b'0'),
                b'S' => num(self.sec, 2, b'0'),
                b'u' => num((self.weekday() + 6) % 7 + 1, 1, b'0'),
                b'w' => num(self.weekday(), 1, b'0'),
                b'G' => num(self.iso_week().0, 4, b'0'),
                b'g' => num(self.iso_week().0.rem_euclid(100), 2, b'0'),
                b'V' => num(self.iso_week().1, 2, b'0'),
                b'U' => num((self.yday() + 7 - self.weekday()) / 7, 2, b'0'),
                b'W' => num((self.yday() + 7 - (self.weekday() + 6) % 7) / 7, 2, b'0'),
                b's' => {
                    let day = days(self.year, self.month, self.day).wrapping_mul(86_400);
                    num(day.wrapping_add(self.hour * 3600 + self.min * 60 + self.sec - self.offset), 1, b'0')
                }
                b'L' | b'N' => {
                    let n = if width > 0 {
                        width
                    } else if c == b'L' {
                        3
                    } else {
                        9
                    };
                    let mut p = 100_000_000;
                    for _ in 0..n {
                        out.push(b'0' + if p > 0 { (self.nanos / p % 10) as u8 } else { 0 });
                        p /= 10;
                    }
                }
                b'z' => {
                    let v = self.offset.abs();
                    out.push(if self.offset < 0 { b'-' } else { b'+' });
                    let fields = [v / 3600, v / 60 % 60, v % 60];
                    for (k, v) in fields[..if colons == 2 { 3 } else { 2 }].iter().enumerate() {
                        if k > 0 && colons > 0 {
                            out.push(b':');
                        }
                        out.extend([b'0' + (v / 10) as u8, b'0' + (v % 10) as u8]);
                    }
                }
                b'Z' if self.offset == 0 => out.extend(b"UTC"),
                b'Z' => {}
                b'A' => out.extend(DAYS[self.weekday() as usize].bytes()),
                b'a' => out.extend(DAYS[self.weekday() as usize].bytes().take(3)),
                b'B' => out.extend(MONTHS[self.month as usize - 1].bytes()),
                b'b' | b'h' => out.extend(MONTHS[self.month as usize - 1].bytes().take(3)),
                b'p' | b'P' => {
                    let s: &[u8] = if self.hour < 12 { b"AM" } else { b"PM" };
                    out.extend(s);
                    if (c == b'P') != (swap && c == b'p') {
                        out[at..].make_ascii_lowercase();
                    }
                    swap = false;
                }
                b'%' => out.push(b'%'),
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'c' => self.format("%a %b %e %H:%M:%S %Y", out),
                b'D' | b'x' => self.format("%m/%d/%y", out),
                b'F' => self.format("%Y-%m-%d", out),
                b'T' | b'X' => self.format("%H:%M:%S", out),
                b'R' => self.format("%H:%M", out),
                b'r' => self.format("%I:%M:%S %p", out),
                b'v' => self.format("%e-%^b-%Y", out),
                b'+' => self.format("%a %b %e %H:%M:%S %Z %Y", out),
                _ => {
                    // Unknown directive: copy it through, whole characters only.
                    while i < f.len() && !fmt.is_char_boundary(i) {
                        i += 1;
                    }
                    out.extend_from_slice(&f[start..i.min(f.len())]);
                    continue;
                }
            }
            if upper || swap {
                out[at..].make_ascii_uppercase();
            }
            let missing = width.saturating_sub(out.len() - at);
            if missing > 0 && pad != b'-' {
                out.splice(at..at, core::iter::repeat_n(if pad == b'0' { b'0' } else { b' ' }, missing));
            }
        }
    }
}
