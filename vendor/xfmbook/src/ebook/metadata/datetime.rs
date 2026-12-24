// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
//! Date and time utility for ebooks.

use std::fmt::Display;
use std::iter::Peekable;

/// The [date](Date) and [time](Time) components.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    date: Date,
    time: Time,
}

impl DateTime {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();

        let (date_str, time_str) = raw
            .split_once(['T', ' '])
            .map_or((raw, None), |(date, time)| (date, Some(time)));

        Some(Self {
            date: Date::parse(date_str)?,
            // If `None`, default the time to `00:00:00`
            time: time_str.and_then(Time::parse).unwrap_or(Time::EMPTY),
        })
    }

    /// The [date](Date) (`2025-12-31`).
    pub fn date(&self) -> Date {
        self.date
    }

    /// The [time](Time) (`16:52:20Z`).
    pub fn time(&self) -> Time {
        self.time
    }
}

impl Display for DateTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}T{}", self.date, self.time)
    }
}

/// The date, encompassing the [year](Self::year),
/// [month](Self::month), and [day](Self::day).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    year: i16,
    month: u8,
    day: u8,
}

impl Date {
    fn new_clamped(year: i16, month: u8, day: u8) -> Self {
        Self {
            year: year.clamp(-9999, 9999),
            month: month.clamp(1, 12),
            day: day.clamp(1, 31),
        }
    }

    /// If no month or day is provided, the 1st is assumed.
    fn parse(raw: &str) -> Option<Self> {
        fn take_date_num(
            chars: &mut Peekable<impl Iterator<Item = char>>,
            max_count: usize,
        ) -> Option<u32> {
            // Iterate to valid ASCII digit
            while let Some(c) = chars.peek() {
                match c {
                    c if c.is_ascii_digit() => break,
                    _ => chars.next(),
                };
            }
            take_num(chars, max_count)
        }

        let mut chars = raw.chars().peekable();

        // Extract the year
        let year = take_date_num(&mut chars, 4)? as i16;
        // Default month/day to the 1st
        let mut month = 1;
        let mut day = 1;

        // Optional month
        if let Some(m) = take_date_num(&mut chars, 2) {
            month = m as u8;

            // Optional day (paired with month)
            if let Some(d) = take_date_num(&mut chars, 2) {
                day = d as u8;
            }
        }

        Some(Self::new_clamped(year, month, day))
    }

    /// The year (typically `0000-9999`).
    pub fn year(&self) -> i16 {
        self.year
    }

    /// The month (`1-12`).
    pub fn month(&self) -> u8 {
        self.month
    }

    /// The day (`1-31`).
    pub fn day(&self) -> u8 {
        self.day
    }
}

impl Display for Date {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:0>4}-{:0>2}-{:0>2}", self.year, self.month, self.day)
    }
}

/// The time, encompassing the [hour](Self::hour),
/// [minute](Self::minute), [second](Self::second), and [offset](Self::offset).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time {
    hour: u8,
    minute: u8,
    second: u8,
    offset: Option<i16>,
}

impl Time {
    const EMPTY: Self = Self {
        hour: 0,
        minute: 0,
        second: 0,
        offset: None,
    };

    fn new_clamped(hour: u8, minute: u8, second: u8, offset: Option<i16>) -> Self {
        Self {
            hour: hour.min(23),
            minute: minute.min(59),
            second: second.min(59),
            // Clamp the offset between -12:00 (-720) and +14:00 (840)
            offset: offset.map(|minutes| minutes.clamp(-12 * 60, 14 * 60)),
        }
    }

    /// If no minute or second is provided, 0 is assumed.
    fn parse(raw: &str) -> Option<Self> {
        fn take_time_num(
            chars: &mut Peekable<impl Iterator<Item = char>>,
            max_count: usize,
        ) -> Option<u32> {
            // Iterate to valid ASCII digit
            while let Some(c) = chars.peek() {
                match c {
                    // Characters used to denote the time offset
                    'Z' | '-' | '+' => return None,
                    c if c.is_ascii_digit() => break,
                    _ => chars.next(),
                };
            }
            take_num(chars, max_count)
        }

        let mut chars = raw.chars().peekable();

        // Extract the hour
        let hour = take_time_num(&mut chars, 2)? as u8;
        let mut minute = 0;
        let mut second = 0;
        let mut offset = None;

        // Optional minute
        if let Some(m) = take_time_num(&mut chars, 2) {
            minute = m as u8;

            // Optional second (paired with minute)
            if let Some(s) = take_time_num(&mut chars, 2) {
                second = s as u8;
            }
        }

        // Check if there is an offset
        while let Some(c) = chars.next() {
            if c == 'Z' {
                offset = Some(0);
                break;
            } else if matches!(c, '-' | '+') {
                let sign = if c == '+' { 1 } else { -1 };
                // Need to parse the numbers following the sign
                let hours = take_time_num(&mut chars, 2).unwrap_or(0) as i16;
                let minutes = take_time_num(&mut chars, 2).unwrap_or(0) as i16;
                offset = Some(sign * (hours * 60 + minutes));
                break;
            }
        }

        Some(Self::new_clamped(hour, minute, second, offset))
    }

    /// The number of hours (`0-23`).
    pub fn hour(&self) -> u8 {
        self.hour
    }

    /// The number of minutes (`0-59`).
    pub fn minute(&self) -> u8 {
        self.minute
    }

    /// The number of seconds (`0-59`).
    pub fn second(&self) -> u8 {
        self.second
    }

    /// The total UTC offset in minutes (e.g., `+08:30` → `510`).
    pub fn offset(&self) -> Option<i16> {
        self.offset
    }

    /// The hour component of the UTC [offset](Self::offset) with the sign retained.
    pub fn offset_hour(&self) -> Option<i16> {
        self.offset.map(|offset| offset / 60)
    }

    /// The minute component of the UTC [offset](Self::offset) with the sign retained.
    pub fn offset_minute(&self) -> Option<i16> {
        self.offset.map(|offset| offset % 60)
    }

    /// Returns `true` if the [offset](Self::offset) is [`None`]
    /// (no specified UTC offset).
    pub fn is_local(&self) -> bool {
        self.offset.is_none()
    }

    /// Returns `true` if the [offset](Self::offset) is [`Some`].
    pub fn is_offset(&self) -> bool {
        self.offset.is_some()
    }

    /// Returns `true` if the [offset](Self::offset) is `0`.
    pub fn is_utc(&self) -> bool {
        self.offset.is_some_and(|offset| offset == 0)
    }
}

impl Display for Time {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:0>2}:{:0>2}:{:0>2}",
            self.hour, self.minute, self.second,
        )?;

        // Write offset
        match self.offset {
            Some(0) => write!(f, "Z"),
            Some(offset) => {
                let sign = if offset < 0 { '-' } else { '+' };
                let offset = offset.abs();

                write!(f, "{sign}{:0>2}:{:0>2}", offset / 60, offset % 60)
            }
            _ => Ok(()),
        }
    }
}

fn take_num(chars: &mut Peekable<impl Iterator<Item = char>>, max_count: usize) -> Option<u32> {
    // Extract the number
    let mut num = 0;
    let mut found = false;
    for _ in 0..max_count {
        if let Some(&c) = chars.peek()
            && let Some(digit) = c.to_digit(10)
        {
            num = num * 10 + digit;
            found = true;
            chars.next();
            continue;
        }
        // Break early if the character encountered is not a digit
        break;
    }

    found.then_some(num)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_datetime() {
        #[rustfmt::skip]
        let expected = [
            ((2025, 1, 1, 0, 0, 0, None), "2025"),
            ((2023, 10, 27, 15, 30, 5, Some(0)), "2023-10-27T15:30:05Z"),
            ((2023, 10, 27, 15, 30, 0, Some(120)), "2023-10-27 15:30+02:00"),
            ((2025, 12, 1, 0, 0, 0, None), "2025-13-01"),
            ((2025, 1, 1, 0, 0, 0, None), "2025-00-00"),
            ((2025, 1, 31, 0, 0, 0, None), "2025-01-32"),
            ((2025, 1, 1, 23, 59, 59, Some(0)), "2025-01-01 25:61:99Z"),
            ((2020, 1, 1, 20, 0, 0, None), "2020-01-01T20"),
            ((2020, 5, 20, 0, 0, 0, None), "20200520"),
            ((1999, 12, 31, 23, 59, 0, None), "1999/12/31 23:59"),
            ((2022, 1, 1, 12, 0, 0, Some(-480)), "2022.01.01 12:00:00-0800[T/Z]"),
            ((2021, 1, 1, 0, 0, 0, None), "  2021-01-01  "),
            ((2021, 6, 1, 0, 0, 0, None), "2021-06-unknown"),
            ((5, 1, 1, 0, 0, 0, None), "0005-01-01"),
            ((5, 12, 1, 0, 0, 0, None), "5-50T"),
        ];

        for ((y, m, d, hh, mm, ss, off), raw) in expected {
            let datetime =
                DateTime::parse(raw).unwrap_or_else(|| panic!("Failed to parse: {}", raw));
            let expected_date = Date {
                year: y,
                month: m,
                day: d,
            };
            let expected_time = Time {
                hour: hh,
                minute: mm,
                second: ss,
                offset: off,
            };

            assert_eq!(datetime.date, expected_date, "Date mismatch for: {raw}");
            assert_eq!(datetime.time, expected_time, "Time mismatch for: {raw}");
        }
    }

    #[test]
    fn test_parse_datetime_fail() {
        #[rustfmt::skip]
        let expected = [
            "T12:00:00",
        ];

        for raw in expected {
            assert_eq!(None, DateTime::parse(raw), "{raw}");
        }
    }

    #[test]
    fn test_parse_date() {
        #[rustfmt::skip]
        let expected = [
            ((0, 1, 1), "0"),
            ((1902, 2, 11), "- 1902  2  11 "),
            ((2025, 1, 1), "2025"),
            ((2025, 8, 1), "20258"),
            ((2025, 12, 1), "202518"),
            ((2025, 12, 2), "202518/2"),
            ((2003, 10, 23), "2003.10.23"),
            ((2025, 8, 1), "2025/8"),
            ((2021, 12, 1), "2021-16-a"),
            ((2070, 5, 1), "2070-b-5"),
            ((2030, 12, 1), "203012"),
            ((2025, 12, 1), "2025-12"),
            ((2025, 12, 31), "2025-12-31"),
            ((2001, 6, 7),  " 2001 / 06 / 07 "),
            ((2026, 4, 5), "2026/4/5"),
            ((2029, 8, 16), "2029/8/16"),
            ((589, 5, 5), "589/5/05"),
            ((5, 5, 5), "5-5-5"),
        ];

        for ((year, month, day), raw) in expected {
            assert_eq!(
                Some(Date { year, month, day }),
                Date::parse(raw),
                "Date mismatch for: {raw}",
            );
        }
    }

    #[test]
    fn test_parse_date_fail() {
        #[rustfmt::skip]
        let expected = [
            "",
            "abc",
            "---",
            "/",
            "n/a",
        ];

        for raw in expected {
            assert_eq!(None, Date::parse(raw), "{raw}");
        }
    }

    #[test]
    fn test_parse_time() {
        #[rustfmt::skip]
        let expected = [
            ((13, 0, 0, Some(615)), "13+10:15"),
        ];

        for ((hour, minute, second, offset), raw) in expected {
            assert_eq!(
                Some(Time {
                    hour,
                    minute,
                    second,
                    offset,
                }),
                Time::parse(raw),
                "Time mismatch for: {raw}",
            );
        }
    }

    #[test]
    fn test_parse_time_fail() {
        #[rustfmt::skip]
        let expected = [
            "Z",
            "",
            "xyz",
            "---Z",
            "+3",
            "-9",
            "n/a",
            "+00",
            "-10:03",
        ];

        for raw in expected {
            assert_eq!(None, Time::parse(raw));
        }
    }
}
