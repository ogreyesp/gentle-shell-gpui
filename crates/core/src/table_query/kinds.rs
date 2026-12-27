//! What a column holds, told by its values one by one: numbers with a decimal
//! point or comma, days in the usual ways, a list when few are different. One
//! value that doesn't fit makes the column a text.

use super::Kind;
use std::collections::HashSet;

/// How a column's text is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    Text,
    List,
    Number(Decimals),
    Date(Day),
}

/// How a column writes its numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decimals {
    /// `3,14` and not `3.14`.
    pub comma: bool,
    /// With the other mark between the thousands.
    pub grouped: bool,
}

/// How a column writes its days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Day {
    pub order: Order,
    pub separator: char,
    /// Every month and day has two digits.
    pub padded: bool,
    /// The times seen after a day, see [`Day::ALONE`] and the ones after it.
    pub times: u8,
    /// Some end with `Z` or `+02:00`. The day is the one written.
    pub zoned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    YearFirst,
    DayFirst,
    MonthFirst,
    /// With two digits for the year.
    DayFirstShort,
    MonthFirstShort,
}

impl Day {
    pub const ALONE: u8 = 1;
    pub const MINUTES: u8 = 2;
    pub const SECONDS: u8 = 4;
    pub const FRACTION: u8 = 8;
    /// `1:05 PM`, and with seconds.
    pub const HALVES: u8 = 16;
    pub const HALVES_SECONDS: u8 = 32;
}

impl How {
    pub fn kind(self) -> Kind {
        match self {
            Self::Text => Kind::Text,
            Self::List => Kind::List,
            Self::Number(_) => Kind::Number,
            Self::Date(_) => Kind::Date,
        }
    }

    pub fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::List)
    }
}

/// The ways to write a number, the first the most usual.
const POINT: u8 = 1;
const COMMA: u8 = 2;
const COMMA_GROUPS: u8 = 4;
const POINT_GROUPS: u8 = 8;
const NUMBERS: u8 = 15;

/// The ways to write a day, one bit each, the first the one that is taken
/// when the values don't say.
const DAYS: [(Order, u8); 11] = [
    (Order::YearFirst, b'-'),
    (Order::YearFirst, b'/'),
    (Order::YearFirst, b'.'),
    (Order::DayFirst, b'-'),
    (Order::DayFirst, b'/'),
    (Order::DayFirst, b'.'),
    (Order::MonthFirst, b'-'),
    (Order::MonthFirst, b'/'),
    (Order::DayFirstShort, b'-'),
    (Order::DayFirstShort, b'/'),
    (Order::MonthFirstShort, b'/'),
];

/// A column with more different values than these isn't a list.
const LIST: usize = 30;
/// Nor is one with a longer one.
const LIST_VALUE: usize = 100;
/// Past these digits a number loses the last ones: it is a code.
const DIGITS: usize = 15;

/// What the values of a column seen so far let it be.
#[derive(Clone, Debug)]
pub struct Guess {
    seen: u64,
    numbers: u8,
    /// Some number wasn't only digits.
    marked: bool,
    days: u16,
    times: u8,
    loose: bool,
    /// Written as only `2026-03-02T10:11:12Z` is.
    exact: bool,
    zoned: bool,
    /// The different values, while they are few.
    values: Option<HashSet<Box<str>>>,
}

impl Default for Guess {
    fn default() -> Self {
        Self {
            seen: 0,
            numbers: NUMBERS,
            marked: false,
            days: (1 << DAYS.len()) - 1,
            times: 0,
            loose: false,
            exact: false,
            zoned: false,
            values: Some(HashSet::new()),
        }
    }
}

impl Guess {
    /// A value that isn't empty.
    pub fn see(&mut self, value: &str) {
        self.seen += 1;
        if self.numbers != 0 {
            let (ways, marked) = numbers(value.trim_matches(' ').as_bytes());
            self.numbers &= ways;
            self.marked |= marked;
        }
        if self.days != 0 {
            match Moment::of(value.trim_matches(' ')) {
                Some(moment) => {
                    self.days &= moment.ways;
                    self.times |= moment.time;
                    self.loose |= !moment.padded;
                    self.exact |= moment.exact;
                    self.zoned |= moment.zoned;
                }
                None => self.days = 0,
            }
        }
        if let Some(values) = &mut self.values {
            if value.len() > LIST_VALUE {
                self.values = None;
            } else if !values.contains(value) {
                if values.len() == LIST {
                    self.values = None;
                } else {
                    values.insert(value.into());
                }
            }
        }
    }

    /// What another part of the same column saw.
    pub fn join(&mut self, other: Self) {
        self.seen += other.seen;
        self.numbers &= other.numbers;
        self.marked |= other.marked;
        self.days &= other.days;
        self.times |= other.times;
        self.loose |= other.loose;
        self.exact |= other.exact;
        self.zoned |= other.zoned;
        self.values = match (self.values.take(), other.values) {
            (Some(mut one), Some(two)) => {
                one.extend(two);
                (one.len() <= LIST).then_some(one)
            }
            _ => None,
        };
    }

    /// Its comma can only be a decimal one, or its points thousands.
    fn has_comma(&self) -> bool {
        self.seen > 0 && self.numbers != 0 && self.numbers & (POINT | COMMA_GROUPS) == 0
    }

    fn settle(&self, comma: bool, semicolons: bool) -> How {
        if self.seen == 0 {
            return How::Text;
        }
        let number = |comma, grouped| How::Number(Decimals { comma, grouped });
        let ways = self.numbers;
        if ways & POINT != 0 {
            // `1.234` everywhere, next to a column of decimal commas.
            if comma && self.marked && ways & POINT_GROUPS != 0 {
                return number(true, true);
            }
            return number(false, false);
        }
        if ways & COMMA != 0 && (comma || semicolons || ways & COMMA_GROUPS == 0) {
            return number(true, false);
        }
        if ways & COMMA_GROUPS != 0 {
            return number(false, true);
        }
        if ways & POINT_GROUPS != 0 {
            return number(true, true);
        }
        let halves = self.times & (Day::HALVES | Day::HALVES_SECONDS) != 0;
        if self.days != 0 && !(self.exact && (self.loose || halves)) {
            let (order, separator) = DAYS[self.days.trailing_zeros() as usize];
            return How::Date(Day {
                order,
                separator: separator.into(),
                padded: !self.loose,
                times: self.times,
                zoned: self.zoned,
            });
        }
        let few = |values: &HashSet<_>| 2 * values.len() as u64 <= self.seen;
        if self.values.as_ref().is_some_and(few) {
            How::List
        } else {
            How::Text
        }
    }
}

/// How each column of a table is read, all looked at together: a comma that
/// can only be a decimal in one says what `1,234` is in another. The
/// delimiter helps when none does (`;` goes with decimal commas).
pub fn settle(guesses: &[Guess], delimiter: u8) -> Vec<How> {
    let comma = guesses.iter().any(Guess::has_comma);
    let one = |guess: &Guess| guess.settle(comma, delimiter == b';');
    guesses.iter().map(one).collect()
}

/// The ways of writing numbers that this is one of, and whether it has more
/// than digits.
fn numbers(value: &[u8]) -> (u8, bool) {
    let digits = match value {
        [b'-' | b'+', rest @ ..] => rest,
        _ => value,
    };
    let whole = digits
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if whole == digits.len() {
        let code = whole > DIGITS || whole > 1 && digits[0] == b'0';
        return (if whole == 0 || code { 0 } else { NUMBERS }, false);
    }
    let mut ways = 0;
    for (way, mark, group) in [
        (POINT, b'.', None),
        (COMMA, b',', None),
        (COMMA_GROUPS, b'.', Some(b',')),
        (POINT_GROUPS, b',', Some(b'.')),
    ] {
        if fits(digits, mark, group) {
            ways |= way;
        }
    }
    (ways, true)
}

fn fits(digits: &[u8], mark: u8, group: Option<u8>) -> bool {
    let is_number = |part: &[u8]| !part.is_empty() && part.iter().all(u8::is_ascii_digit);
    // `1e-3`, with a point and without groups.
    let power = digits.iter().position(|byte| matches!(byte, b'e' | b'E'));
    if let Some(at) = power {
        return mark == b'.'
            && group.is_none()
            && fits(&digits[..at], mark, group)
            && is_number(
                digits[at + 1..].strip_prefix(b"-").unwrap_or(
                    digits[at + 1..]
                        .strip_prefix(b"+")
                        .unwrap_or(&digits[at + 1..]),
                ),
            )
            && str::from_utf8(digits)
                .ok()
                .and_then(|text| text.parse::<f64>().ok())
                .is_some_and(f64::is_finite);
    }
    let point = digits.iter().position(|&byte| byte == mark);
    let (whole, after) = match point {
        Some(at) => (&digits[..at], Some(&digits[at + 1..])),
        None => (digits, None),
    };
    if after.is_some_and(|after| !is_number(after)) {
        return false;
    }
    let long = whole.iter().filter(|byte| byte.is_ascii_digit()).count();
    if long > DIGITS || long > 1 && whole[0] == b'0' {
        return false;
    }
    match group.filter(|group| whole.contains(group)) {
        Some(group) => {
            let mut groups = whole.split(|&byte| byte == group);
            let first = groups.next().unwrap_or_default();
            is_number(first)
                && first.len() <= 3
                && groups.all(|part| part.len() == 3 && is_number(part))
        }
        None => whole.is_empty() && after.is_some() || is_number(whole),
    }
}

/// A day and maybe its time.
struct Moment {
    ways: u16,
    time: u8,
    padded: bool,
    exact: bool,
    zoned: bool,
}

impl Moment {
    fn of(value: &str) -> Option<Self> {
        let bytes = value.as_bytes();
        if !(6..=40).contains(&bytes.len()) || !bytes[0].is_ascii_digit() {
            return None;
        }
        let end = bytes.iter().position(|byte| matches!(byte, b' ' | b'T'));
        let (day, rest) = bytes.split_at(end.unwrap_or(bytes.len()));
        let (mut ways, padded) = day_ways(day)?;
        let (time, zoned) = match rest {
            [] => (Day::ALONE, false),
            [_, time @ ..] => {
                let (time, zone) = time_of(time)?;
                (time, zone)
            }
        };
        let exact = zoned || rest.first() == Some(&b'T');
        if exact {
            ways &= 1;
        }
        Some(Self {
            ways,
            time,
            padded,
            exact,
            zoned,
        })
    }
}

fn digits(part: &[u8], longest: usize) -> Option<u32> {
    let good = (1..=longest).contains(&part.len()) && part.iter().all(u8::is_ascii_digit);
    good.then(|| {
        part.iter()
            .fold(0, |sum, byte| sum * 10 + u32::from(byte - b'0'))
    })
}

/// The ways of writing a day that this is one of, and whether its month and
/// day have two digits.
fn day_ways(day: &[u8]) -> Option<(u16, bool)> {
    let separator = *day.iter().find(|byte| !byte.is_ascii_digit())?;
    let mut parts = day.split(|&byte| byte == separator);
    let (one, two, three) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let (a, b, c) = (digits(one, 4)?, digits(two, 2)?, digits(three, 4)?);
    // Two digits are of this century or the last one, as the engine reads them.
    let short = if c < 69 { 2000 + c } else { 1900 + c };
    let mut ways = 0;
    for (at, (order, own)) in DAYS.iter().enumerate() {
        let good = *own == separator
            && match order {
                Order::YearFirst => one.len() == 4 && three.len() <= 2 && is_day(a, b, c),
                Order::DayFirst => one.len() <= 2 && three.len() == 4 && is_day(c, b, a),
                Order::MonthFirst => one.len() <= 2 && three.len() == 4 && is_day(c, a, b),
                Order::DayFirstShort => one.len() <= 2 && three.len() == 2 && is_day(short, b, a),
                Order::MonthFirstShort => one.len() <= 2 && three.len() == 2 && is_day(short, a, b),
            };
        ways |= u16::from(good) << at;
    }
    let other = if one.len() == 4 { three } else { one };
    (ways != 0).then_some((ways, two.len() == 2 && other.len() == 2))
}

/// Whether the calendar has it.
pub fn is_day(year: u32, month: u32, day: u32) -> bool {
    let leap = year.is_multiple_of(4) && !year.is_multiple_of(100) || year.is_multiple_of(400);
    let days = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    year > 0 && (1..=days).contains(&day)
}

/// How a time is written, and whether it says its zone.
fn time_of(time: &[u8]) -> Option<(u8, bool)> {
    let (clock, zone) = match time
        .iter()
        .position(|byte| matches!(byte, b'Z' | b'+' | b'-'))
    {
        Some(at) => time.split_at(at),
        None => (time, &[][..]),
    };
    let zoned = match zone {
        [] => false,
        b"Z" => true,
        [_, rest @ ..] => {
            let (hours, minutes) = rest.split_at_checked(2)?;
            let minutes = minutes.strip_prefix(b":").unwrap_or(minutes);
            digits(hours, 2).filter(|hours| *hours < 24)?;
            if !minutes.is_empty() {
                digits(minutes, 2).filter(|_| minutes.len() == 2)?;
            }
            true
        }
    };
    let upper = clock.to_ascii_uppercase();
    let halves = upper.strip_suffix(b" AM").or(upper.strip_suffix(b" PM"));
    let clock = halves.unwrap_or(clock);
    let (clock, fraction) = match clock.iter().position(|&byte| byte == b'.') {
        Some(at) => (&clock[..at], Some(&clock[at + 1..])),
        None => (clock, None),
    };
    let mut parts = clock.split(|&byte| byte == b':');
    let hour = digits(parts.next()?, 2)?;
    let two = |part: &[u8]| (part.len() == 2 && digits(part, 2)? < 60).then_some(());
    two(parts.next()?)?;
    let seconds = parts.next().map(two);
    let good = match halves {
        Some(_) => (1..=12).contains(&hour) && !zoned && fraction.is_none(),
        None => hour < 24,
    };
    if !good || seconds == Some(None) || parts.next().is_some() {
        return None;
    }
    let way = match (halves.is_some(), seconds.is_some(), fraction) {
        (true, false, _) => Day::HALVES,
        (true, true, _) => Day::HALVES_SECONDS,
        (_, false, None) => Day::MINUTES,
        (_, true, None) => Day::SECONDS,
        (_, true, Some(fraction)) => {
            digits(fraction, 6)?;
            Day::FRACTION
        }
        (_, false, Some(_)) => return None,
    };
    Some((way, zoned))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guess(values: &[&str]) -> Guess {
        let mut guess = Guess::default();
        values.iter().for_each(|value| guess.see(value));
        guess
    }

    fn how(values: &[&str]) -> How {
        settle(&[guess(values)], b',')[0]
    }

    fn number(comma: bool, grouped: bool) -> How {
        How::Number(Decimals { comma, grouped })
    }

    fn order(values: &[&str]) -> Option<(Order, char)> {
        match how(values) {
            How::Date(day) => Some((day.order, day.separator)),
            _ => None,
        }
    }

    #[test]
    fn numbers_with_either_decimal_mark() {
        assert_eq!(
            how(&["1", "-20", "3.5", ".5", "1e-3"]),
            number(false, false)
        );
        assert_eq!(how(&["1", "3,5", "-0,25"]), number(true, false));
        assert_eq!(
            how(&["950.5", "1,234.50", "1,234,567"]),
            number(false, true)
        );
        assert_eq!(
            how(&["950,5", "1.234,50", "12.345.678"]),
            number(true, true)
        );
        assert_eq!(how(&[" 7 ", "8"]), number(false, false));
    }

    #[test]
    fn what_could_be_either_is_settled_by_the_rest_of_the_table() {
        // Alone, between commas: thousands. Between `;`: decimals.
        assert_eq!(settle(&[guess(&["1,234"])], b',')[0], number(false, true));
        assert_eq!(settle(&[guess(&["1,234"])], b';')[0], number(true, false));
        // A decimal comma in the next column makes these points thousands.
        let both = [guess(&["1.234", "950"]), guess(&["0,5"])];
        assert_eq!(settle(&both, b';')[0], number(true, true));
        let points = [guess(&["1.234", "950"]), guess(&["0.5"])];
        assert_eq!(settle(&points, b';')[0], number(false, false));
    }

    #[test]
    fn what_is_no_number_is_text() {
        // Codes that lose something as a number: zeros in front, too many digits.
        for values in [
            &["08001", "28013", "7"][..],
            &["12345678901234567"],
            &["1", "n/a", "3"],
            &["1,23,4"],
            &["1e999"],
            &["5.", "6."],
            &["-"],
            &["NaN", "inf"],
            &["1_000"],
            &["0,1", "0.1"],
            &[],
        ] {
            assert_eq!(how(values), How::Text, "{values:?}");
        }
    }

    #[test]
    fn days_in_the_usual_ways() {
        use Order::*;
        assert_eq!(order(&["2026-03-02"]), Some((YearFirst, '-')));
        assert_eq!(order(&["2026/3/2"]), Some((YearFirst, '/')));
        // The values say which goes first; when they don't, the day does.
        assert_eq!(order(&["02/03/2026", "25/03/2026"]), Some((DayFirst, '/')));
        assert_eq!(
            order(&["02/03/2026", "03/25/2026"]),
            Some((MonthFirst, '/'))
        );
        assert_eq!(order(&["02/03/2026"]), Some((DayFirst, '/')));
        assert_eq!(order(&["02.03.2026"]), Some((DayFirst, '.')));
        assert_eq!(order(&["2/3/26"]), Some((DayFirstShort, '/')));
        assert_eq!(order(&["25/03/2026", "03/25/2026"]), None);
        assert_eq!(order(&["2026-02-30"]), None);
        assert_eq!(order(&["2026-02-03", "02/03/2026"]), None);
        assert_eq!(order(&["1.10.12"]), None);
    }

    #[test]
    fn days_with_their_time() {
        let day = |values: &[&str]| match how(values) {
            How::Date(day) => day,
            other => panic!("{values:?} is {other:?}"),
        };
        let one = day(&["2026-03-02 10:11", "2026-03-02T10:11:12.5Z", "2026-03-02"]);
        assert!(one.zoned && one.padded);
        assert_eq!(one.times, Day::ALONE | Day::MINUTES | Day::FRACTION);
        let other = day(&["2/3/2026 9:05", "2/3/2026 11:05:59"]);
        assert!(!other.zoned && !other.padded);
        assert_eq!(other.times, Day::MINUTES | Day::SECONDS);
        assert_eq!(day(&["3/25/2026 1:05 PM"]).times, Day::HALVES);
        for none in ["2026-03-02 24:10", "2/3/2026 13:05 PM", "2026-03-02 "] {
            // A space at the end is nothing.
            assert_eq!(order(&[none]).is_some(), none.ends_with(' '), "{none}");
        }
    }

    #[test]
    fn few_different_texts_are_a_list() {
        assert_eq!(how(&["yes", "no", "yes", "no"]), How::List);
        assert_eq!(how(&["Ana", "Luis", "Eva"]), How::Text);
        let many: Vec<String> = (0..200).map(|n| format!("t{}", n % 60)).collect();
        assert_eq!(
            how(&many.iter().map(String::as_str).collect::<Vec<_>>()),
            How::Text
        );
        assert_eq!(How::List.kind(), Kind::List);
        assert_eq!(number(true, false).kind(), Kind::Number);
        assert_eq!(how(&["2026-03-02"]).kind(), Kind::Date);
    }

    #[test]
    fn parts_seen_apart_say_the_same() {
        let mut one = guess(&["02/03/2026", "yes"]);
        one.join(guess(&["25/03/2026", "yes", "yes", "yes"]));
        assert_eq!(settle(&[one], b',')[0], How::List);
        let mut two = guess(&["02/03/2026"]);
        two.join(guess(&["25/03/2026 10:00"]));
        let How::Date(day) = settle(&[two], b',')[0] else {
            panic!("a day")
        };
        assert_eq!(day.times, Day::ALONE | Day::MINUTES);
        let mut none = Guess::default();
        none.join(guess(&["1,5"]));
        assert_eq!(settle(&[none], b',')[0], number(true, false));
    }
}
