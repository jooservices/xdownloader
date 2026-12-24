//! Dates of the wire: the stamp of a signature, and the ISO 8601 dates of the answers.

/// Days before the first of each month in a year that is no leap year.
const BEFORE_MONTH: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

/// Leap years from year 1 up to and including `year`.
fn leaps_until(year: i64) -> i64 {
    year / 4 - year / 100 + year / 400
}

/// Days from 1970-01-01 to a day of the civil calendar. A month outside 1 to 12 counts as the
/// nearest one.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let month = month.clamp(1, 12);
    let leap = leaps_until(year) > leaps_until(year - 1);
    let in_leap = i64::from(leap && month > 2);
    let before_month = BEFORE_MONTH[usize::try_from(month - 1).unwrap_or_default()];
    (year - 1970) * 365 + leaps_until(year - 1) - leaps_until(1969) + before_month + in_leap + day
        - 1
}

/// The day of the civil calendar that is `days` after 1970-01-01: year, month, day.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `20130524T000000Z` for Unix seconds.
pub(crate) fn stamp(at: i64) -> String {
    let (year, month, day) = civil_from_days(at.div_euclid(86_400));
    let second_of_day = at.rem_euclid(86_400);
    let (hour, minute, second) = (
        second_of_day / 3600,
        second_of_day % 3600 / 60,
        second_of_day % 60,
    );
    format!("{year:04}{month:02}{day:02}T{hour:02}{minute:02}{second:02}Z")
}

/// `2013-05-24T00:00:00Z`, with an optional fraction of a second, as Unix milliseconds. `None`
/// for anything else.
pub(crate) fn parse_iso(text: &str) -> Option<i64> {
    let (main, rest) = text.split_at_checked(19)?;
    let rest = rest.strip_suffix('Z')?;
    let shape = main.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 => byte == b'-',
        10 => byte == b'T',
        13 | 16 => byte == b':',
        _ => byte.is_ascii_digit(),
    });
    let fraction = rest.strip_prefix('.').unwrap_or(rest);
    let fraction_ok = fraction.bytes().all(|byte| byte.is_ascii_digit());
    let dot_ok = rest.is_empty() || rest.starts_with('.');
    if !(shape && fraction_ok && dot_ok) {
        return None;
    }
    let number = |from: usize, to: usize| main[from..to].parse::<i64>().unwrap_or_default();
    let (month, day) = (number(5, 7), number(8, 10));
    let (hour, minute, second) = (number(11, 13), number(14, 16), number(17, 19));
    let seconds =
        days_from_civil(number(0, 4), month, day) * 86_400 + hour * 3600 + minute * 60 + second;
    let millis = format!("{fraction:0<3}")[..3]
        .parse::<i64>()
        .unwrap_or_default();
    Some(seconds * 1000 + millis)
}
