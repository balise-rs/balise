//! Cron schedules of five fields, `0 3 * * *`: what `#[balise::job(schedule = "…")]` reads.
//! The macro checks the text when the app compiles; the `jobs` module finds the next time it
//! matches, in the app's time zone. Lists (`1,15`), ranges (`1-5`), steps (`*/10`, `0-30/5`)
//! and the names of months and days (`jan`, `mon-fri`) are accepted; nothing else is.

/// A schedule: the minutes, hours, days of the month, months and days of the week at which a
/// job runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    /// Sunday is 0.
    weekdays: u8,
    /// A field written `*` or `*/n` does not restrict its days.
    any_day: bool,
    any_weekday: bool,
}

/// What a field of the schedule is, to read it.
struct Field {
    name: &'static str,
    min: u32,
    max: u32,
    names: &'static [&'static str],
    /// The first number a name stands for.
    names_from: u32,
}

const MINUTE: Field = Field {
    name: "minute",
    min: 0,
    max: 59,
    names: &[],
    names_from: 0,
};
const HOUR: Field = Field {
    name: "hour",
    min: 0,
    max: 23,
    names: &[],
    names_from: 0,
};
const DAY: Field = Field {
    name: "day of the month",
    min: 1,
    max: 31,
    names: &[],
    names_from: 0,
};
const MONTH: Field = Field {
    name: "month",
    min: 1,
    max: 12,
    names: &[
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ],
    names_from: 1,
};
// 7 is Sunday as well, as most crons read it.
const WEEKDAY: Field = Field {
    name: "day of the week",
    min: 0,
    max: 7,
    names: &["sun", "mon", "tue", "wed", "thu", "fri", "sat"],
    names_from: 0,
};

/// The days each month has, February's at most.
const MONTH_DAYS: [u32; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

impl Cron {
    /// Reads a schedule, or says what is wrong with it, in words for the agent.
    pub fn parse(text: &str) -> Result<Cron, String> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        if fields.len() != 5 {
            let said = match fields.len() {
                6 | 7 => {
                    " (seconds and years are not supported: the finest schedule is one minute)"
                }
                1 if text.trim_start().starts_with('@') => {
                    " (the shortcuts such as `@daily` are not supported: write `0 0 * * *`)"
                }
                _ => "",
            };
            return Err(format!(
                "`{text}` has {} fields, and a schedule has five, minute hour day-of-month month day-of-week, such as `0 3 * * *`{said}",
                fields.len()
            ));
        }
        let minutes = bits(fields[0], &MINUTE)?;
        let hours = bits(fields[1], &HOUR)?;
        let days = bits(fields[2], &DAY)?;
        let months = bits(fields[3], &MONTH)?;
        let mut weekdays = bits(fields[4], &WEEKDAY)?;
        // 7 is Sunday too.
        if weekdays & (1 << 7) != 0 {
            weekdays = (weekdays & !(1 << 7)) | 1;
        }
        let cron = Cron {
            minutes,
            hours: hours as u32,
            days: days as u32,
            months: months as u16,
            weekdays: weekdays as u8,
            any_day: fields[2].starts_with('*'),
            any_weekday: fields[4].starts_with('*'),
        };
        // A day that no month has: `30 2` is never.
        if !cron.any_day && cron.any_weekday {
            let possible = (1..=12).any(|month| {
                cron.has_month(month as u8)
                    && (1..=MONTH_DAYS[month - 1]).any(|day| cron.days & (1 << day) != 0)
            });
            if !possible {
                return Err(format!(
                    "`{text}` never runs: no month in it has the day of the month it names"
                ));
            }
        }
        Ok(cron)
    }

    /// Whether the job runs at this minute (0 to 59) of an hour it runs at.
    pub fn has_minute(&self, minute: u8) -> bool {
        self.minutes & (1 << minute) != 0
    }

    pub fn has_hour(&self, hour: u8) -> bool {
        self.hours & (1 << hour) != 0
    }

    pub fn has_month(&self, month: u8) -> bool {
        self.months & (1 << month) != 0
    }

    /// Whether the job runs on this day: its month, and its day of the month or its day of
    /// the week. When both are written, one is enough, as every cron reads it. `weekday` is 0
    /// for Sunday.
    pub fn has_day(&self, month: u8, day: u8, weekday: u8) -> bool {
        if !self.has_month(month) {
            return false;
        }
        let of_month = self.days & (1 << day) != 0;
        let of_week = self.weekdays & (1 << weekday) != 0;
        match (self.any_day, self.any_weekday) {
            (true, true) => true,
            (true, false) => of_week,
            (false, true) => of_month,
            (false, false) => of_month || of_week,
        }
    }
}

/// The numbers a field names, as bits.
fn bits(text: &str, field: &Field) -> Result<u64, String> {
    let mut set = 0u64;
    for item in text.split(',') {
        let (range, step) = match item.split_once('/') {
            Some((range, step)) => {
                let step = number(step, field, false)?;
                if step == 0 || step > field.max.max(1) {
                    return Err(format!(
                        "the step `{step}` of the {} is not between 1 and {}",
                        field.name,
                        field.max.max(1)
                    ));
                }
                (range, step)
            }
            None => (item, 1),
        };
        let (from, to) = match range {
            "*" => (field.min, if field.max == 7 { 6 } else { field.max }),
            range => match range.split_once('-') {
                Some((from, to)) => {
                    // `fri-sun`: Sunday ends the week.
                    let to_is_sunday = field.max == 7 && to.eq_ignore_ascii_case("sun");
                    let to = if to_is_sunday {
                        7
                    } else {
                        number(to, field, true)?
                    };
                    (number(from, field, true)?, to)
                }
                None => {
                    let single = number(range, field, true)?;
                    // `5/15` is not a schedule in every cron: refuse what has two readings.
                    if step != 1 || item.contains('/') {
                        return Err(format!(
                            "`{item}` is a step on a single value: write a range, `{range}-{}/{step}`, or `*/{step}`",
                            field.max
                        ));
                    }
                    (single, single)
                }
            },
        };
        if from > to {
            return Err(format!(
                "the range `{item}` of the {} goes backwards",
                field.name
            ));
        }
        let mut value = from;
        while value <= to {
            set |= 1 << value;
            value += step;
        }
    }
    Ok(set)
}

/// A number of a field, or the name of a month or a day.
fn number(text: &str, field: &Field, names: bool) -> Result<u32, String> {
    let named = names
        .then(|| {
            field
                .names
                .iter()
                .position(|name| name.eq_ignore_ascii_case(text))
        })
        .flatten();
    let value = match named {
        Some(index) => index as u32 + field.names_from,
        None => match text.parse::<u32>() {
            Ok(value) if text.bytes().all(|b| b.is_ascii_digit()) => value,
            _ => {
                let hint = match text {
                    "?" | "L" | "W" | "#" => " (this cron has no `?`, `L`, `W` or `#`)",
                    _ => "",
                };
                return Err(format!(
                    "`{text}` is not a number{} of the {}{hint}",
                    if field.names.is_empty() {
                        ""
                    } else {
                        " or a name"
                    },
                    field.name
                ));
            }
        },
    };
    if value < field.min || value > field.max {
        return Err(format!(
            "{value} is out of range for the {}, which goes from {} to {}",
            field.name, field.min, field.max
        ));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minutes(text: &str) -> Vec<u8> {
        let cron = Cron::parse(text).unwrap();
        (0..60).filter(|m| cron.has_minute(*m)).collect()
    }

    #[test]
    fn a_schedule_of_five_fields_is_read() {
        let cron = Cron::parse("0 3 * * *").unwrap();
        assert_eq!(minutes("0 3 * * *"), [0]);
        assert!(cron.has_hour(3) && !cron.has_hour(4));
        assert!(cron.has_day(7, 15, 2));
    }

    #[test]
    fn lists_ranges_and_steps_are_read() {
        assert_eq!(minutes("0,15,30 * * * *"), [0, 15, 30]);
        assert_eq!(minutes("10-14 * * * *"), [10, 11, 12, 13, 14]);
        assert_eq!(minutes("*/20 * * * *"), [0, 20, 40]);
        assert_eq!(minutes("5-30/10 * * * *"), [5, 15, 25]);
        assert_eq!(minutes("0-10/5,59 * * * *"), [0, 5, 10, 59]);
    }

    #[test]
    fn the_names_of_months_and_days_are_read() {
        let cron = Cron::parse("0 9 * jan,JUL mon-fri").unwrap();
        assert!(cron.has_month(1) && cron.has_month(7) && !cron.has_month(2));
        // 2026-01-05 is a Monday, the 3rd a Saturday.
        assert!(cron.has_day(1, 5, 1));
        assert!(!cron.has_day(1, 3, 6));
        assert!(!cron.has_day(2, 5, 1));
        let weekend = Cron::parse("0 0 * * sat-sun").unwrap();
        assert!(weekend.has_day(3, 7, 6) && weekend.has_day(3, 8, 0) && !weekend.has_day(3, 9, 1));
        // 7 is Sunday as well.
        let sunday = Cron::parse("0 0 * * 7").unwrap();
        assert!(sunday.has_day(3, 8, 0));
        let friday_to_sunday = Cron::parse("0 0 * * fri-sun").unwrap();
        assert!(friday_to_sunday.has_day(3, 6, 5) && friday_to_sunday.has_day(3, 8, 0));
    }

    #[test]
    fn a_day_of_the_month_and_a_day_of_the_week_are_either() {
        let cron = Cron::parse("0 0 13 * fri").unwrap();
        assert!(cron.has_day(2, 13, 4), "the 13th, not a Friday");
        assert!(cron.has_day(2, 6, 5), "a Friday, not the 13th");
        assert!(!cron.has_day(2, 7, 6));
    }

    #[test]
    fn what_is_not_a_schedule_says_why() {
        let refused = |text: &str, said: &str| {
            let error = Cron::parse(text).unwrap_err();
            assert!(error.contains(said), "`{text}`: {error}");
        };
        refused("0 3 * *", "has 4 fields");
        refused("0 0 3 * * *", "seconds");
        refused("@daily", "`@daily`");
        refused("60 * * * *", "60 is out of range for the minute");
        refused("* 24 * * *", "24 is out of range for the hour");
        refused("* * 0 * *", "0 is out of range for the day of the month");
        refused("* * * 13 *", "13 is out of range for the month");
        refused("* * * * 8", "8 is out of range for the day of the week");
        refused("*/0 * * * *", "step");
        refused("*/70 * * * *", "70 is out of range");
        refused("30-10 * * * *", "backwards");
        refused("5/15 * * * *", "step on a single value");
        refused("a * * * *", "not a number");
        refused("* * * foo *", "or a name");
        refused("* * L * *", "no `?`");
        refused("0 0 30 2 *", "never runs");
        refused("0 0 31 4,6 *", "never runs");
        refused("", "has 0 fields");
        refused("1- * * * *", "not a number");
        refused("-1 * * * *", "not a number");
    }

    #[test]
    fn the_29th_of_february_is_a_day() {
        assert!(Cron::parse("0 0 29 2 *").is_ok());
        assert!(Cron::parse("0 0 30 2 mon").is_ok(), "the weekday can match");
    }
}
