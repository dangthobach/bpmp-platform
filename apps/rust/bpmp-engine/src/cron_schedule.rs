//! Pure deterministic 5-field cron schedule parser (`minute hour dom month dow`)
//! with fixed-offset timezone support and next-fire-time calculation for BPMN
//! timer cycle expressions without external dependencies.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CronSchedule {
    minutes: BTreeSet<u32>,
    hours: BTreeSet<u32>,
    days_of_month: BTreeSet<u32>,
    months: BTreeSet<u32>,
    days_of_week: BTreeSet<u32>,
    timezone_offset_minutes: i32,
}

impl CronSchedule {
    /// Parses a standard 5-field UTC cron expression (`min hour dom month dow`).
    ///
    /// # Errors
    ///
    /// Returns a descriptive error string when the expression has the wrong field
    /// count or out-of-range values.
    pub fn parse(expression: &str) -> Result<Self, String> {
        Self::parse_with_timezone(expression, 0)
    }

    /// Parses a 5-field cron expression evaluated in a fixed timezone offset
    /// (e.g. `+420` for `UTC+07:00`, `-300` for `UTC-05:00`).
    ///
    /// # Errors
    ///
    /// Returns an error if the expression is malformed or the timezone offset is
    /// outside `[-720, +840]` minutes.
    pub fn parse_with_timezone(
        expression: &str,
        timezone_offset_minutes: i32,
    ) -> Result<Self, String> {
        if !(-720..=840).contains(&timezone_offset_minutes) {
            return Err(format!(
                "timezone offset {timezone_offset_minutes} minutes out of valid range [-720..=840]"
            ));
        }
        let fields: Vec<&str> = expression.split_whitespace().collect();
        if fields.len() != 5 {
            return Err(format!(
                "cron expression must have exactly 5 fields (min hour dom month dow), found {}",
                fields.len()
            ));
        }
        Ok(Self {
            minutes: parse_field(fields[0], 0, 59)?,
            hours: parse_field(fields[1], 0, 23)?,
            days_of_month: parse_field(fields[2], 1, 31)?,
            months: parse_field(fields[3], 1, 12)?,
            days_of_week: parse_field(fields[4], 0, 6)?,
            timezone_offset_minutes,
        })
    }

    /// Returns true if the given timestamp components match this cron schedule.
    pub fn matches_utc(&self, minute: u32, hour: u32, dom: u32, month: u32, dow: u32) -> bool {
        self.minutes.contains(&minute)
            && self.hours.contains(&hour)
            && self.days_of_month.contains(&dom)
            && self.months.contains(&month)
            && self.days_of_week.contains(&(dow % 7))
    }

    /// Computes the next UTC epoch timestamp in milliseconds strictly after
    /// `after_epoch_ms` that matches this schedule (searching up to 4 years).
    pub fn next_run_after_epoch_ms(&self, after_epoch_ms: u64) -> Option<u64> {
        // Round up to the next full minute strictly after `after_epoch_ms`.
        let mut candidate_min = (after_epoch_ms / 60_000).saturating_add(1);
        let offset_min = i64::from(self.timezone_offset_minutes);
        // Search up to 4 years (~2.1M minutes) to cover leap years deterministically.
        let max_steps: u64 = 4 * 366 * 24 * 60;
        for _ in 0..max_steps {
            let local_min = i64::try_from(candidate_min).ok()?.checked_add(offset_min)?;
            let (minute, hour, dom, month, dow) = civil_components_from_epoch_minutes(local_min);
            if self.matches_utc(minute, hour, dom, month, dow) {
                return candidate_min.checked_mul(60_000);
            }
            candidate_min = candidate_min.saturating_add(1);
        }
        None
    }
}

/// Converts minutes since 1970-01-01T00:00:00 into `(minute, hour, dom, month, dow)`
/// where `dow` is `0` for Sunday through `6` for Saturday.
fn civil_components_from_epoch_minutes(epoch_minutes: i64) -> (u32, u32, u32, u32, u32) {
    let days = epoch_minutes.div_euclid(1_440);
    let mins_in_day = epoch_minutes.rem_euclid(1_440);
    let hour = u32::try_from(mins_in_day / 60).unwrap_or(0);
    let minute = u32::try_from(mins_in_day % 60).unwrap_or(0);
    // 1970-01-01 was Thursday (dow = 4).
    let dow = u32::try_from((days + 4).rem_euclid(7)).unwrap_or(0);

    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dom = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (minute, hour, dom, month, dow)
}

fn parse_field(field: &str, min: u32, max: u32) -> Result<BTreeSet<u32>, String> {
    let mut values = BTreeSet::new();
    for part in field.split(',') {
        let (range_part, step) = if let Some((left, right)) = part.split_once('/') {
            let step: u32 = right
                .parse()
                .map_err(|_| format!("invalid cron step '{right}'"))?;
            if step == 0 {
                return Err("cron step must be positive".into());
            }
            (left, step)
        } else {
            (part, 1)
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let a: u32 = a.parse().map_err(|_| format!("invalid cron bound '{a}'"))?;
            let b: u32 = b.parse().map_err(|_| format!("invalid cron bound '{b}'"))?;
            if a < min || b > max || a > b {
                return Err(format!("cron range {a}-{b} outside [{min}..={max}]"));
            }
            (a, b)
        } else {
            let v: u32 = range_part
                .parse()
                .map_err(|_| format!("invalid cron value '{range_part}'"))?;
            if v < min || v > max {
                return Err(format!("cron value {v} outside [{min}..={max}]"));
            }
            (v, v)
        };

        let mut current = start;
        while current <= end {
            values.insert(current);
            current = current.saturating_add(step);
        }
    }
    if values.is_empty() {
        return Err(format!("cron field '{field}' matched no values"));
    }
    Ok(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_five_minutes_weekday_schedule() {
        let cron = CronSchedule::parse("*/5 9-17 * * 1-5").expect("valid cron");
        assert!(cron.matches_utc(0, 9, 15, 6, 1));
        assert!(cron.matches_utc(15, 17, 15, 6, 5));
        assert!(!cron.matches_utc(3, 9, 15, 6, 1));
        assert!(!cron.matches_utc(0, 9, 15, 6, 0));
    }

    #[test]
    fn computes_next_run_with_timezone_offset() {
        // 09:00 UTC+07:00 == 02:00 UTC.
        let cron = CronSchedule::parse_with_timezone("0 9 * * *", 420).expect("valid tz cron");
        // 1970-01-01T00:00:00Z -> next run is 1970-01-01T02:00:00Z (7_200_000 ms).
        assert_eq!(cron.next_run_after_epoch_ms(0), Some(7_200_000));
    }

    #[test]
    fn rejects_invalid_cron_fields() {
        assert!(CronSchedule::parse("* * *").is_err());
        assert!(CronSchedule::parse("60 * * * *").is_err());
        assert!(CronSchedule::parse("*/0 * * * *").is_err());
        assert!(CronSchedule::parse_with_timezone("* * * * *", 999).is_err());
    }
}
