//! The bars of a histogram: side by side, between round numbers or on whole
//! weeks, months and years. Every end is past the last value, so a bar is
//! always "from this, and less than that", the last one too.

/// About how many bars there are.
const BARS: f64 = 10.;

/// The ends of the bars that hold every number between these two.
pub fn numbers(least: f64, most: f64) -> Vec<(f64, f64)> {
    round(least, most).unwrap_or_else(|| vec![(least, most.next_up())])
}

/// None when the numbers are too large or too near to have round ones.
fn round(least: f64, most: f64) -> Option<Vec<(f64, f64)>> {
    let about = match most - least {
        0. if most == 0. => 1.,
        0. => most.abs(),
        wide => wide / BARS,
    };
    let mut power = about.log10().floor();
    let mut times = 1.;
    if most > least {
        let nearest = [1., 2., 5., 10.]
            .into_iter()
            .find(|times| times * 10f64.powf(power) >= about * 0.999)?;
        times = nearest;
    }
    if times == 10. {
        (times, power) = (1., power + 1.);
    }
    // A tenth is one between ten: three times it is the 0.3 a file writes.
    let end = |place: f64| {
        if power < 0. {
            place * times / 10f64.powf(-power)
        } else {
            place * times * 10f64.powf(power)
        }
    };
    let mut place = (least / end(1.)).floor();
    if end(place) > least {
        place -= 1.;
    }
    let mut bars = Vec::new();
    loop {
        let bar = (end(place), end(place + 1.));
        if !(bar.0.is_finite() && bar.1.is_finite() && bar.0 < bar.1) || bars.len() > 13 {
            return None;
        }
        if bar.1 > least {
            bars.push(bar);
        }
        if bar.1 > most {
            return Some(bars);
        }
        place += 1.;
    }
}

/// The days there are to filter by, from 0001-01-01 to the one after
/// 9999-12-31: no bar goes out of them.
const YEARS: (i64, i64) = (-719_162, 2_932_897);

/// The same for days, counted from 1970-01-01.
pub fn days(first: i64, last: i64) -> Vec<(f64, f64)> {
    const MOST: i64 = 13;
    let wide = last - first;
    let by_days = [1, 7].into_iter().find(|days| wide / days < MOST);
    let mut ends = Vec::new();
    if let Some(days) = by_days {
        // The 5th of January of 1970 was a Monday.
        let mut end = first
            - if days == 7 {
                (first - 4).rem_euclid(7)
            } else {
                0
            };
        ends.push(end);
        while end <= last {
            end += days;
            ends.push(end);
        }
    } else {
        let (from, to) = (month_of(first), month_of(last));
        let long = [1, 3, 12, 24, 60, 120, 240, 600, 1200, 6000, 12_000, 120_000]
            .into_iter()
            .find(|months| (to - from) / months < MOST)
            .unwrap_or(i64::MAX / 4);
        let mut month = from.div_euclid(long) * long;
        ends.push(first_of(month));
        while month <= to {
            month += long;
            ends.push(first_of(month));
        }
    }
    let inside = |end: i64| end.clamp(YEARS.0, YEARS.1) as f64;
    ends.windows(2)
        .map(|two| (inside(two[0]), inside(two[1])))
        .collect()
}

/// The day a month begins, the months counted from the year 0.
fn first_of(month: i64) -> i64 {
    // From March, so that the day a leap year adds is the last one.
    let from_march = month - 2;
    let year = from_march.div_euclid(12);
    let days = (153 * from_march.rem_euclid(12) + 2) / 5;
    365 * year + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + days - 719_468
}

fn month_of(day: i64) -> i64 {
    // Never before it, and at most one after.
    let near = (day + 719_528) * 4800 / 146_097;
    (near - 1..=near + 1)
        .rev()
        .find(|&month| first_of(month) <= day)
        .unwrap_or(near)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn holds(bars: &[(f64, f64)], least: f64, most: f64) {
        assert!(!bars.is_empty() && bars.len() <= 14, "{bars:?}");
        assert!(bars[0].0 <= least && least < bars[0].1, "{bars:?}");
        let last = bars[bars.len() - 1];
        assert!(last.0 <= most && most < last.1, "{most} in {bars:?}");
        assert!(bars.iter().all(|bar| bar.0 < bar.1));
        assert!(bars.windows(2).all(|two| two[0].1 == two[1].0));
    }

    #[test]
    fn numbers_have_round_ends_that_hold_them_all() {
        assert_eq!(numbers(3., 97.).first(), Some(&(0., 10.)));
        assert_eq!(numbers(3., 97.).last(), Some(&(90., 100.)));
        // The end of the last bar stays out, so 100 needs one more.
        assert_eq!(numbers(0., 100.).last(), Some(&(100., 110.)));
        // The very number a file writes, not three times a tenth.
        assert!(numbers(0., 1.).contains(&(0.3, 0.4)));
        assert_eq!(numbers(5., 5.), vec![(5., 6.)]);
        assert_eq!(numbers(0., 0.), vec![(0., 1.)]);
        for (least, most) in [
            (-12.5, 3.25),
            (0.0001, 0.0009),
            (-1e300, 1e300),
            (1e15, 1e15 + 1.),
            (-0.1, -0.1),
            (f64::MIN, f64::MAX),
            (12_345_678., 98_765_432.),
        ] {
            let bars = numbers(least, most);
            if most < f64::MAX {
                holds(&bars, least, most);
            } else {
                assert!(!bars.is_empty());
            }
        }
    }

    #[test]
    fn days_go_by_days_weeks_months_and_years() {
        // 2026-01-05 is a Monday: 20458 days.
        let monday = 20_458;
        let long = |bars: &[(f64, f64)]| bars[0].1 - bars[0].0;
        assert_eq!(long(&days(monday, monday + 6)), 1.);
        let weeks = days(monday + 2, monday + 60);
        assert_eq!((weeks[0].0, long(&weeks)), (monday as f64, 7.));
        // From 2025-01-15 to 2025-12-20: twelve months.
        let months = days(20_103, 20_442);
        assert_eq!(months.len(), 12);
        assert_eq!(months[0], (20_089., 20_120.));
        // Eleven years, from the first of January of each.
        let years = days(16_436, 20_458);
        assert_eq!((years.len(), years[0].0), (12, 16_436.));
        assert_eq!(days(monday, monday), vec![(20_458., 20_459.)]);
        for (first, last) in [(monday, monday + 400), (-700_000, 2_000_000), (0, 4_000)] {
            holds(&days(first, last), first as f64, last as f64);
        }
    }

    #[test]
    fn days_stay_in_the_years_that_a_filter_takes() {
        let (first, last) = (-719_162, 2_932_896);
        for (from, to) in [
            (first, last),
            (last - 3, last),
            (first, first),
            (last, last),
        ] {
            let bars = days(from, to);
            holds(&bars, from as f64, to as f64);
            assert!(bars[0].0 >= first as f64, "{bars:?}");
            assert!(bars[bars.len() - 1].1 <= last as f64 + 1., "{bars:?}");
        }
    }
}
