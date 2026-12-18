//! A POSIX TZ rule, the footer of a TZif file, such as `EST5EDT,M3.2.0,M11.1.0`. Pure integer math.
//!
//! Not supported, so the caller falls back: a DST name with no rule (`EST5EDT`), a quoted name with other
//! characters, and a time or offset above 167 hours.

/// Calendar math stays in range: a local time further than this from 1970 is refused.
const LIMIT: i64 = 10_000_000_000_000;
const DAY: i64 = 86_400;

#[derive(Clone, Copy)]
enum Day {
    /// `Jn`: 1 to 365, February 29 is never counted.
    Julian1(i64),
    /// `n`: 0 to 365, February 29 is counted.
    Julian0(i64),
    /// `Mm.w.d`: month, week 1 to 5 (5 is the last), weekday with 0 as Sunday.
    Month(i64, i64, i64),
}

#[derive(Clone, Copy)]
struct Change {
    day: Day,
    time: i64,
}

#[derive(Clone, Copy)]
struct Dst {
    off: i64,
    start: Change,
    end: Change,
}

/// The standard offset and the optional DST rule, in seconds east of UTC.
pub struct Rule {
    std: i64,
    dst: Option<Dst>,
}

fn name(s: &[u8]) -> Option<&[u8]> {
    if s.first() == Some(&b'<') {
        let end = s.iter().position(|&c| c == b'>')?;
        let inner = s.get(1..end)?;
        let ok = inner.len() >= 3 && inner.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'+' || *c == b'-');
        if ok { s.get(end + 1..) } else { None }
    } else {
        let n = s.iter().take_while(|c| c.is_ascii_alphabetic()).count();
        if n >= 3 { s.get(n..) } else { None }
    }
}

fn digits(s: &[u8]) -> Option<(i64, &[u8])> {
    let n = s.iter().take_while(|c| c.is_ascii_digit()).count();
    if n == 0 || n > 6 {
        return None;
    }
    let value = s.get(..n)?.iter().fold(0i64, |a, c| a * 10 + i64::from(*c - b'0'));
    Some((value, s.get(n..)?))
}

fn part(s: &[u8]) -> Option<(Option<i64>, &[u8])> {
    match s.strip_prefix(b":") {
        Some(rest) => digits(rest).map(|(v, r)| (Some(v), r)),
        None => Some((None, s)),
    }
}

/// `[+-]hh[:mm[:ss]]` as signed seconds.
fn clock(s: &[u8]) -> Option<(i64, &[u8])> {
    let (sign, s) = match s.first()? {
        b'-' => (-1, s.get(1..)?),
        b'+' => (1, s.get(1..)?),
        _ => (1, s),
    };
    let (h, s) = digits(s)?;
    let (m, s) = part(s)?;
    let (sec, s) = if m.is_some() { part(s)? } else { (None, s) };
    let (m, sec) = (m.unwrap_or(0), sec.unwrap_or(0));
    if h > 167 || m > 59 || sec > 59 {
        return None;
    }
    Some((sign * (h * 3600 + m * 60 + sec), s))
}

fn day(s: &[u8]) -> Option<(Day, &[u8])> {
    match s.first()? {
        b'M' => {
            let (m, s) = digits(s.get(1..)?)?;
            let (w, s) = digits(s.strip_prefix(b".")?)?;
            let (d, s) = digits(s.strip_prefix(b".")?)?;
            let ok = (1..=12).contains(&m) && (1..=5).contains(&w) && d <= 6;
            ok.then_some((Day::Month(m, w, d), s))
        }
        b'J' => {
            let (n, s) = digits(s.get(1..)?)?;
            (1..=365).contains(&n).then_some((Day::Julian1(n), s))
        }
        _ => {
            let (n, s) = digits(s)?;
            (n <= 365).then_some((Day::Julian0(n), s))
        }
    }
}

/// A day with an optional `/time`, 02:00 by default.
fn change(s: &[u8]) -> Option<(Change, &[u8])> {
    let (day, s) = day(s)?;
    match s.strip_prefix(b"/") {
        Some(rest) => clock(rest).map(|(time, r)| (Change { day, time }, r)),
        None => Some((Change { day, time: 7200 }, s)),
    }
}

/// Reads a footer. `None` when it is empty or not a supported form.
pub fn parse(s: &[u8]) -> Option<Rule> {
    let s = name(s)?;
    let (v, s) = clock(s)?;
    let std = -v;
    if s.is_empty() {
        return Some(Rule { std, dst: None });
    }
    let s = name(s)?;
    let (off, s) = if s.first() == Some(&b',') { (std + 3600, s) } else { clock(s).map(|(v, r)| (-v, r))? };
    let (start, s) = change(s.strip_prefix(b",")?)?;
    let (end, s) = change(s.strip_prefix(b",")?)?;
    s.is_empty().then_some(Rule { std, dst: Some(Dst { off, start, end }) })
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    y.div_euclid(400) * 146_097 + doe - 719_468
}

fn year_of(days: i64) -> i64 {
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let year = yoe + z.div_euclid(146_097) * 400;
    if (5 * doy + 2) / 153 >= 10 { year + 1 } else { year }
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn month_days(y: i64, m: i64) -> i64 {
    match m {
        2 if is_leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The day number (days since 1970-01-01) of a rule day in year `y`.
fn day_number(y: i64, d: Day) -> i64 {
    let jan1 = days_from_civil(y, 1, 1);
    match d {
        Day::Julian0(n) => jan1 + n,
        Day::Julian1(n) => jan1 + n - 1 + i64::from(is_leap(y) && n >= 60),
        Day::Month(m, w, wd) => {
            let first = days_from_civil(y, m, 1);
            let weekday = (first + 4).rem_euclid(7);
            let day = first + (wd - weekday).rem_euclid(7) + 7 * (w - 1);
            if day >= first + month_days(y, m) { day - 7 } else { day }
        }
    }
}

impl Rule {
    /// The offset in seconds east of UTC at `utc`. `None` when the time is out of range.
    pub fn offset(&self, utc: i64) -> Option<i64> {
        let Some(dst) = &self.dst else { return Some(self.std) };
        let local = utc.checked_add(self.std)?;
        if !(-LIMIT..=LIMIT).contains(&local) {
            return None;
        }
        let y = year_of(local.div_euclid(DAY));
        let start = day_number(y, dst.start.day) * DAY + dst.start.time - self.std;
        let end = day_number(y, dst.end.day) * DAY + dst.end.time - dst.off;
        let inside = start <= utc && utc < end;
        let outside = end <= utc && utc < start;
        let on = if start < end { inside } else { !outside };
        Some(if on { dst.off } else { self.std })
    }
}
