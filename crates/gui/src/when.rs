//! Dates and times as people say them, in the time zone of this computer.
use jiff::{Timestamp, ToSpan, Zoned, tz::TimeZone};

fn local(unix: u64) -> Zoned {
    let at = i64::try_from(unix).ok().and_then(|secs| Timestamp::from_second(secs).ok());
    at.unwrap_or_default().to_zoned(TimeZone::system())
}

/// "14:05".
pub fn clock(unix: u64) -> String {
    local(unix).strftime("%H:%M").to_string()
}

/// "14:05:32".
pub fn clock_seconds(unix: u64) -> String {
    local(unix).strftime("%H:%M:%S").to_string()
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

/// The time of a line in the log of systemd, which leaves the year out: "Dec 24 05:55:33".
pub fn from_log(line: &str) -> Option<u64> {
    let now = Zoned::now();
    let read = |year: i16| {
        let at = jiff::civil::DateTime::strptime("%Y %b %d %H:%M:%S", format!("{year} {line}")).ok()?;
        at.to_zoned(TimeZone::system()).ok()
    };
    // In January the log still has lines of December.
    let at = read(now.year()).filter(|at| at.timestamp() <= now.timestamp() + 1.hours()).or_else(|| read(now.year() - 1))?;
    u64::try_from(at.timestamp().as_second()).ok()
}

/// Every midnight between two times.
pub fn midnights(from: u64, to: u64) -> Vec<u64> {
    let mut all = Vec::new();
    let mut day = local(to).start_of_day().ok();
    while let Some(at) = day.filter(|at| at.timestamp().as_second() > from as i64) {
        all.insert(0, at.timestamp().as_second() as u64);
        day = at.checked_sub(1.day()).ok();
    }
    all
}

/// "22 Dec".
pub fn day_month(unix: u64) -> String {
    local(unix).strftime("%-d %b").to_string()
}

/// "This week", "Last week" or "Week of 7 December".
pub fn week(unix: u64) -> String {
    week_from(&local(unix), &Zoned::now())
}

fn week_from(at: &Zoned, now: &Zoned) -> String {
    let monday = |of: &Zoned| {
        let days = i64::from(of.weekday().to_monday_zero_offset());
        of.date().checked_sub(days.days()).unwrap_or(of.date())
    };
    let (start, this) = (monday(at), monday(now));
    match this.checked_sub(7.days()) {
        _ if start == this => "This week".into(),
        Ok(last) if start == last => "Last week".into(),
        _ if start.year() == this.year() => format!("Week of {}", start.strftime("%-d %B")),
        _ => format!("Week of {}", start.strftime("%-d %B %Y")),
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
    fn weeks_start_on_monday() {
        let at = |text: &str| format!("{text}T12:00[Europe/London]").parse::<Zoned>().unwrap();
        let friday = at("2026-12-25");
        assert_eq!(week_from(&at("2026-12-21"), &friday), "This week");
        assert_eq!(week_from(&at("2026-12-20"), &friday), "Last week");
        assert_eq!(week_from(&at("2026-12-13"), &friday), "Week of 7 December");
        assert_eq!(week_from(&at("2025-12-31"), &friday), "Week of 29 December 2025");
    }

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
