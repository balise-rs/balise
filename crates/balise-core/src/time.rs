//! Dates: `DateTime`, an instant in UTC, `Date`, a day of the calendar, and `Time`, a time
//! of day. Fields of an
//! `Input`, an `Output` and a model, written in ISO 8601 everywhere: JSON, logs, URLs.
//!
//! The calendar is delegated to `jiff`, which no public signature names.

use std::fmt;
use std::ops::{Add, Sub};
use std::str::FromStr;
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

/// An instant, in UTC: `2026-10-19T12:34:56Z` in JSON. `DateTime::now()` gives the current
/// one; a received value with an offset (`+02:00`, `-05:00`) is converted to UTC.
///
/// Parse from ISO 8601 with `"2026-10-19T12:34:56Z".parse::<DateTime>()` (`Z` or a numeric
/// offset such as `+02:00` or `-05:00`, converted to UTC), and write in UTC with
/// `.to_string()`. Today's date as text is `DateTime::now().date().to_string()`.
///
/// A `Duration`, `std::time::Duration`, in the prelude, moves it; `DateTime::days_ago(7)`
/// is seven days before now and `DateTime::days_from_now(7)` seven days after, for a filter
/// or a factory's timestamps:
///
/// ```ignore
/// let expires_at = DateTime::now() + Duration::from_secs(3600);
/// let week = Order::owned_by(&user).query().filter(|o| o.created_at.gte(DateTime::days_ago(7)));
/// let old = Order::fake().set(|o| o.created_at = DateTime::days_ago(30));
/// let due = Order::fake().set(|o| o.due_at = DateTime::days_from_now(7));
/// ```
///
/// Kept to the microsecond, as databases store it.
#[doc(alias(
    "timestamp",
    "datetime",
    "time",
    "now",
    "instant",
    "chrono",
    "created_at",
    "Duration",
    "days",
    "hours",
    "ago",
    "parse",
    "format",
    "to_string",
    "ISO 8601"
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime(Timestamp);

impl DateTime {
    /// The current instant.
    pub fn now() -> DateTime {
        DateTime::micros(Timestamp::now())
    }

    /// The instant `days` days of 24 hours before now: `DateTime::days_ago(7)`.
    pub fn days_ago(days: u32) -> DateTime {
        DateTime::now() - Duration::from_secs(u64::from(days) * 86_400)
    }

    /// The instant `days` days of 24 hours after now: `DateTime::days_from_now(7)`.
    pub fn days_from_now(days: u32) -> DateTime {
        DateTime::now() + Duration::from_secs(u64::from(days) * 86_400)
    }

    /// Its day, in UTC.
    pub fn date(&self) -> Date {
        Date(self.0.to_zoned_datetime(TimeZone::UTC).date())
    }

    /// Microseconds since the Unix epoch, as drivers store it.
    #[doc(hidden)]
    pub fn as_micros(&self) -> i64 {
        self.0.as_microsecond()
    }

    /// The instant this many microseconds after the Unix epoch.
    #[doc(hidden)]
    pub fn from_micros(micros: i64) -> Option<DateTime> {
        Timestamp::from_microsecond(micros).ok().map(DateTime)
    }

    /// Always the same length, so that text sorts as the instants do: SQLite compares it so.
    /// `2026-10-19T12:34:56.000000Z`.
    #[doc(hidden)]
    pub fn sortable_text(&self) -> String {
        self.0.strftime("%Y-%m-%dT%H:%M:%S%.6fZ").to_string()
    }

    fn micros(timestamp: Timestamp) -> DateTime {
        // Below the microsecond, a value would not survive a round trip through a database.
        let micros = timestamp.as_microsecond();
        DateTime(Timestamp::from_microsecond(micros).unwrap_or(timestamp))
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// `2026-10-19T12:34:56Z`, or with an offset: `2026-10-19T14:34:56+02:00`.
impl FromStr for DateTime {
    type Err = InvalidDate;

    fn from_str(text: &str) -> Result<DateTime, InvalidDate> {
        text.parse::<Timestamp>()
            .map(DateTime::micros)
            .map_err(|_| InvalidDate)
    }
}

impl Add<Duration> for DateTime {
    type Output = DateTime;

    /// Panics past the year 9999, like `Instant` past its own limits.
    fn add(self, duration: Duration) -> DateTime {
        let duration = SignedDuration::try_from(duration).expect("a duration of this size");
        DateTime::micros(self.0 + duration)
    }
}

impl Sub<Duration> for DateTime {
    type Output = DateTime;

    /// Panics before the year -9999.
    fn sub(self, duration: Duration) -> DateTime {
        let duration = SignedDuration::try_from(duration).expect("a duration of this size");
        DateTime::micros(self.0 - duration)
    }
}

/// A day of the calendar, without a time or a time zone: `2026-10-19` in JSON.
///
/// Parse from ISO 8601 with `"2026-10-19".parse::<Date>()`, and write as `YYYY-MM-DD` with
/// `date.to_string()`. Today's date as text is `Date::today().to_string()` (or
/// `DateTime::now().date().to_string()`).
#[doc(alias(
    "day",
    "calendar",
    "birthday",
    "naivedate",
    "parse",
    "format",
    "to_string",
    "ISO 8601"
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date(jiff::civil::Date);

impl Date {
    /// Today, in UTC.
    pub fn today() -> Date {
        DateTime::now().date()
    }

    /// Days since 1970-01-01, as drivers store it.
    #[doc(hidden)]
    pub fn days_since_epoch(&self) -> i32 {
        let epoch = jiff::civil::date(1970, 1, 1);
        (self.0 - epoch).get_days()
    }

    /// The day this many days after 1970-01-01.
    #[doc(hidden)]
    pub fn from_days_since_epoch(days: i32) -> Option<Date> {
        jiff::civil::date(1970, 1, 1)
            .checked_add(jiff::Span::new().days(i64::from(days)))
            .ok()
            .map(Date)
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// `2026-10-19`.
impl FromStr for Date {
    type Err = InvalidDate;

    fn from_str(text: &str) -> Result<Date, InvalidDate> {
        text.parse::<jiff::civil::Date>()
            .map(Date)
            .map_err(|_| InvalidDate)
    }
}

/// A time of day, without a date or a time zone: `14:30:00` in JSON. Kept to the
/// microsecond, as databases store it.
///
/// Parse from ISO 8601 with `"14:30:00".parse::<Time>()` (`"14:30"` and fractional seconds
/// such as `"14:30:00.5"` are accepted), and write as `HH:MM:SS` with `time.to_string()`.
#[doc(alias(
    "time_of_day",
    "hour",
    "clock",
    "naivetime",
    "opening_hours",
    "parse",
    "format",
    "to_string",
    "ISO 8601"
))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(jiff::civil::Time);

impl Time {
    /// The time `hour:minute:second`, or `None` out of range.
    pub fn new(hour: u8, minute: u8, second: u8) -> Option<Time> {
        let (hour, minute, second) = (
            i8::try_from(hour).ok()?,
            i8::try_from(minute).ok()?,
            i8::try_from(second).ok()?,
        );
        jiff::civil::Time::new(hour, minute, second, 0)
            .ok()
            .map(Time)
    }

    /// Microseconds since midnight, as drivers store it.
    #[doc(hidden)]
    pub fn micros_since_midnight(&self) -> i64 {
        let nanos = self
            .0
            .duration_since(jiff::civil::Time::midnight())
            .as_nanos();
        (nanos / 1_000) as i64
    }

    /// The time this many microseconds after midnight.
    #[doc(hidden)]
    pub fn from_micros_since_midnight(micros: i64) -> Option<Time> {
        if !(0..86_400_000_000).contains(&micros) {
            return None;
        }
        jiff::civil::Time::midnight()
            .checked_add(SignedDuration::from_micros(micros))
            .ok()
            .map(Time)
    }

    /// The text SQLite stores: fixed width, so that it sorts as times do.
    #[doc(hidden)]
    pub fn sortable_text(&self) -> String {
        self.0.strftime("%H:%M:%S%.6f").to_string()
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// `14:30`, `14:30:00`, `14:30:00.5`.
impl FromStr for Time {
    type Err = InvalidDate;

    fn from_str(text: &str) -> Result<Time, InvalidDate> {
        let time = text.parse::<jiff::civil::Time>().map_err(|_| InvalidDate)?;
        // Below the microsecond, a value would not survive a round trip through a database.
        let micros = time
            .duration_since(jiff::civil::Time::midnight())
            .as_nanos()
            / 1_000;
        Time::from_micros_since_midnight(micros as i64).ok_or(InvalidDate)
    }
}

/// A text that is not a date of the expected form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidDate;

impl fmt::Display for InvalidDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a date in ISO 8601")
    }
}

/// What messages say a date must look like.
const DATE_TIME_EXPECTED: &str = "a date and time in ISO 8601, such as `2026-10-19T12:34:56Z`";
const DATE_EXPECTED: &str = "a date in ISO 8601, such as `2026-10-19`";
const TIME_EXPECTED: &str = "a time in ISO 8601, such as `14:30:00`";

/// Fields, path parameters and log values read and write dates as text.
macro_rules! as_text {
    ($($t:ty => $kind:literal, $expected:expr, $param:expr);*) => {$(
        impl crate::input::InputValue for $t {
            fn kind() -> &'static str {
                $kind
            }

            fn expected() -> String {
                $expected.to_string()
            }

            fn from_json(value: crate::json::Value) -> Option<$t> {
                match value {
                    crate::json::Value::String(text) => text.parse().ok(),
                    _ => None,
                }
            }

            fn from_text(text: &str) -> Option<$t> {
                text.parse().ok()
            }

            fn read_json(value: crate::json::Value) -> Result<$t, String> {
                crate::input::read_text(value, |text| text.parse().ok())
            }
        }

        impl crate::output::OutputValue for $t {
            fn write_json(&self, out: &mut String) {
                crate::json::write_string(out, &self.to_string());
            }
        }

        impl crate::extract::FromParam for $t {
            const EXPECTED: &'static str = $param;
            fn from_param(text: &str) -> Option<$t> {
                text.parse().ok()
            }
            fn to_param(&self) -> String {
                self.to_string()
            }
        }

        impl crate::log::LogValue for $t {
            fn to_log_value(&self) -> crate::json::Value {
                crate::json::Value::String(self.to_string())
            }
        }
    )*};
}

as_text!(
    DateTime => "date_time", DATE_TIME_EXPECTED, "date and time in ISO 8601 (`2026-10-19T12:34:56Z`)";
    Date => "date", DATE_EXPECTED, "date in ISO 8601 (`2026-10-19`)";
    Time => "time", TIME_EXPECTED, "time in ISO 8601 (`14:30:00`)"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_ago_is_days_of_24_hours_before_now() {
        let before = DateTime::now();
        let week = DateTime::days_ago(7);
        let span = before.as_micros() - week.as_micros();
        assert!((7 * 86_400_000_000 - 1_000_000..=7 * 86_400_000_000).contains(&span));
    }

    #[test]
    fn days_from_now_is_days_of_24_hours_after_now() {
        let before = DateTime::now();
        let week = DateTime::days_from_now(7);
        let span = week.as_micros() - before.as_micros();
        assert!((7 * 86_400_000_000..=7 * 86_400_000_000 + 1_000_000).contains(&span));
    }

    #[test]
    fn dates_and_datetimes_round_trip_through_text() {
        let day: Date = "2026-10-19".parse().unwrap();
        assert_eq!(day.to_string(), "2026-10-19");
        assert_eq!(day.to_string().parse::<Date>().unwrap(), day);

        let utc: DateTime = "2026-10-19T12:34:56Z".parse().unwrap();
        assert_eq!(utc.to_string(), "2026-10-19T12:34:56Z");
        assert_eq!(utc.to_string().parse::<DateTime>().unwrap(), utc);

        let offset: DateTime = "2026-10-19T07:34:56-05:00".parse().unwrap();
        assert_eq!(offset, utc);
        assert_eq!(offset.to_string(), "2026-10-19T12:34:56Z");

        let today = DateTime::now().date().to_string();
        assert_eq!(today.len(), 10);
        assert_eq!(today.parse::<Date>().unwrap(), Date::today());
    }

    #[test]
    fn instants_are_read_in_utc_and_written_in_iso_8601() {
        let at: DateTime = "2026-10-19T14:34:56+02:00".parse().unwrap();
        assert_eq!(at.to_string(), "2026-10-19T12:34:56Z");
        assert_eq!(at.date().to_string(), "2026-10-19");
        let later = at + Duration::from_millis(1500);
        assert_eq!(later.to_string(), "2026-10-19T12:34:57.5Z");
        assert!(later > at && later - Duration::from_millis(1500) == at);
        assert_eq!("2026-10-19".parse::<DateTime>(), Err(InvalidDate));
    }

    #[test]
    fn times_are_written_in_iso_8601_and_stored_to_the_microsecond() {
        let time: Time = "14:30".parse().unwrap();
        assert_eq!(time.to_string(), "14:30:00");
        assert_eq!(Time::new(14, 30, 0), Some(time));
        assert_eq!(Time::new(24, 0, 0), None);
        let precise: Time = "08:05:01.250".parse().unwrap();
        assert_eq!(precise.sortable_text(), "08:05:01.250000");
        assert_eq!(
            Time::from_micros_since_midnight(precise.micros_since_midnight()),
            Some(precise)
        );
        assert!(precise < time);
        assert_eq!("25:00".parse::<Time>(), Err(InvalidDate));
    }

    #[test]
    fn drivers_get_numbers_and_sortable_text() {
        let at: DateTime = "2026-10-19T12:34:56.5Z".parse().unwrap();
        assert_eq!(DateTime::from_micros(at.as_micros()), Some(at));
        assert_eq!(at.sortable_text(), "2026-10-19T12:34:56.500000Z");
        let day: Date = "2026-10-19".parse().unwrap();
        assert_eq!(
            Date::from_days_since_epoch(day.days_since_epoch()),
            Some(day)
        );
        assert_eq!("1970-01-02".parse::<Date>().unwrap().days_since_epoch(), 1);
    }

    #[test]
    fn instants_keep_the_microsecond() {
        let at: DateTime = "2026-10-19T12:34:56.123456789Z".parse().unwrap();
        assert_eq!(at.to_string(), "2026-10-19T12:34:56.123456Z");
    }

    #[test]
    fn fields_read_and_write_dates_as_text() {
        use crate::input::InputValue;
        use crate::json::Value;
        let at = DateTime::from_json(Value::String("2026-10-19T12:00:00Z".into())).unwrap();
        let mut out = String::new();
        crate::output::OutputValue::write_json(&at, &mut out);
        assert_eq!(out, r#""2026-10-19T12:00:00Z""#);
        assert_eq!(DateTime::from_json(Value::String("tomorrow".into())), None);
        assert_eq!(Date::from_text("2026-10-19"), "2026-10-19".parse().ok());
    }

    #[test]
    fn dates_are_days_of_the_calendar() {
        let day: Date = "2026-10-19".parse().unwrap();
        assert_eq!(day.to_string(), "2026-10-19");
        assert!("2026-02-30".parse::<Date>().is_err());
        assert!(Date::today() >= day);
    }
}
