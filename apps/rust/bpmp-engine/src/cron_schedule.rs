//! Pure deterministic 5-field cron schedule parser (`minute hour dom month dow`)
//! for BPMN timer cycle expressions without external dependencies.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct CronSchedule {
    minutes: BTreeSet<u32>,
    hours: BTreeSet<u32>,
    days_of_month: BTreeSet<u32>,
    months: BTreeSet<u32>,
    days_of_week: BTreeSet<u32>,
}

impl CronSchedule {
    /// Parses a standard 5-field cron expression (`min hour dom month dow`).
    ///
    /// # Errors
    ///
    /// Returns a descriptive error string when the expression has the wrong field
    /// count or out-of-range values.
    pub fn parse(expression: &str) -> Result<Self, String> {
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
        })
    }

    /// Returns true if the given UTC timestamp components match this cron schedule.
    pub fn matches_utc(&self, minute: u32, hour: u32, dom: u32, month: u32, dow: u32) -> bool {
        self.minutes.contains(&minute)
            && self.hours.contains(&hour)
            && self.days_of_month.contains(&dom)
            && self.months.contains(&month)
            && self.days_of_week.contains(&(dow % 7))
    }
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
    fn rejects_invalid_cron_fields() {
        assert!(CronSchedule::parse("* * *").is_err());
        assert!(CronSchedule::parse("60 * * * *").is_err());
        assert!(CronSchedule::parse("*/0 * * * *").is_err());
    }
}
