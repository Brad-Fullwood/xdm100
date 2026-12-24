//! Dates and times as people say them, in the time zone of this computer.
use jiff::{Timestamp, Zoned, tz::TimeZone};

fn local(unix: u64) -> Zoned {
    let at = i64::try_from(unix).ok().and_then(|secs| Timestamp::from_second(secs).ok());
    at.unwrap_or_default().to_zoned(TimeZone::system())
}

/// "14:05".
pub fn clock(unix: u64) -> String {
    local(unix).strftime("%H:%M").to_string()
}

/// "Today", "Yesterday" or "Monday 21 December".
pub fn day(unix: u64) -> String {
    day_from(&local(unix), &Zoned::now())
}

/// "22 December 2026", for text that is read on another day.
pub fn date(unix: u64) -> String {
    local(unix).strftime("%-d %B %Y").to_string()
}

/// "Tue 22".
pub fn short_day(unix: u64) -> String {
    local(unix).strftime("%a %-d").to_string()
}

/// The same in two lines, for a place too narrow for one.
pub fn day_in_two(unix: u64) -> [String; 2] {
    [local(unix).strftime("%a").to_string(), local(unix).strftime("%-d").to_string()]
}

/// "Today", "Yesterday" or "21 Dec", with the year when it is another one.
pub fn short_date(unix: u64) -> String {
    let (at, now) = (local(unix), Zoned::now());
    match day_from(&at, &now) {
        near if near == "Today" || near == "Yesterday" => near,
        _ if at.year() == now.year() => at.strftime("%-d %b").to_string(),
        _ => at.strftime("%-d %b %Y").to_string(),
    }
}

fn day_from(at: &Zoned, now: &Zoned) -> String {
    let same = |other: &Zoned| at.date() == other.date();
    if same(now) {
        "Today".into()
    } else if now.yesterday().is_ok_and(|y| same(&y)) {
        "Yesterday".into()
    } else if at.year() == now.year() {
        at.strftime("%A %-d %B").to_string()
    } else {
        at.strftime("%-d %B %Y").to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_named() {
        let at = |text: &str| text.parse::<Zoned>().unwrap();
        let now = at("2026-01-02T00:10[Europe/London]");
        assert_eq!(day_from(&at("2026-01-02T00:05[Europe/London]"), &now), "Today");
        assert_eq!(day_from(&at("2026-01-01T23:50[Europe/London]"), &now), "Yesterday");
        assert_eq!(day_from(&at("2025-12-31T23:50[Europe/London]"), &now), "31 December 2025");
        assert_eq!(day_from(&at("2026-01-02T09:00[Europe/London]"), &at("2026-03-02T09:00[Europe/London]")), "Friday 2 January");
    }
}
