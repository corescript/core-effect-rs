//! Parsing one field of a cron expression, with the rules of Effect's `Cron.parse`.

use super::cron::{CronField, CronParseError};

/// The values a field accepts.
pub(super) struct FieldSpec {
    field: CronField,
    min: u32,
    max: u32,
    /// Case-insensitive names for consecutive values starting at `first_named`.
    names: &'static [&'static str],
    first_named: u32,
}

pub(super) const MINUTE: FieldSpec =
    FieldSpec { field: CronField::Minute, min: 0, max: 59, names: &[], first_named: 0 };

pub(super) const HOUR: FieldSpec =
    FieldSpec { field: CronField::Hour, min: 0, max: 23, names: &[], first_named: 0 };

pub(super) const DAY_OF_MONTH: FieldSpec =
    FieldSpec { field: CronField::DayOfMonth, min: 1, max: 31, names: &[], first_named: 0 };

pub(super) const MONTH: FieldSpec = FieldSpec {
    field: CronField::Month,
    min: 1,
    max: 12,
    names: &["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"],
    first_named: 1,
};

/// Days of the week, where `7` is another name for Sunday, `0`.
pub(super) const DAY_OF_WEEK: FieldSpec = FieldSpec {
    field: CronField::DayOfWeek,
    min: 0,
    max: 7,
    names: &["sun", "mon", "tue", "wed", "thu", "fri", "sat"],
    first_named: 0,
};

/// What a field allows.
pub(super) struct ParsedField {
    /// The allowed values as bits, or `None` when the field is unrestricted.
    pub(super) values: Option<u64>,
    /// Whether the field starts with `*`, as `*/2` does.
    pub(super) starts_with_star: bool,
}

impl FieldSpec {
    /// The value `text` names: a number in range or a name.
    fn value(&self, text: &str) -> Option<u32> {
        let named = self.names.iter().position(|name| name.eq_ignore_ascii_case(text));
        let value = match named {
            Some(index) => self.first_named + u32::try_from(index).ok()?,
            None => decimal(text)?,
        };
        (self.min..=self.max).contains(&value).then_some(value)
    }

    /// The step `text` gives: a number from one to the field's maximum.
    fn step(&self, text: &str) -> Option<usize> {
        let step = decimal(text).filter(|step| (1..=self.max).contains(step))?;
        usize::try_from(step).ok()
    }

    /// The bit of `value`, with Sunday as `0`.
    fn bit(&self, value: u32) -> u64 {
        let value = if self.field == CronField::DayOfWeek { value % 7 } else { value };
        1 << value
    }

    /// Every value of the field.
    pub(super) fn all(&self) -> u64 {
        (self.min..=self.max).fold(0, |values, value| values | self.bit(value))
    }

    /// The first and last value of a range item: `*`, `a`, or `a-b`. A stepped single value runs
    /// to the field's maximum.
    fn bounds(&self, range: &str, stepped: bool) -> Option<(u32, u32)> {
        if range == "*" {
            return Some((self.min, self.max));
        }
        match range.split_once('-') {
            Some((low, high)) => {
                let (low, high) = (self.value(low)?, self.value(high)?);
                (low <= high).then_some((low, high))
            }
            None => self.value(range).map(|low| (low, if stepped { self.max } else { low })),
        }
    }

    /// Parses `text`: a comma-separated list of `*`, `a`, or `a-b`, each optionally stepped with
    /// `/n`. A leading `*` or `*/1` leaves the field unrestricted.
    pub(super) fn parse(&self, text: &str) -> Result<ParsedField, CronParseError> {
        let invalid = || CronParseError::InvalidField { field: self.field, text: text.to_owned() };
        let mut values = 0;
        let mut unrestricted = false;
        for (index, item) in text.split(',').enumerate() {
            let (range, step) = match item.split_once('/') {
                Some((range, step)) => (range, Some(self.step(step).ok_or_else(invalid)?)),
                None => (item, None),
            };
            unrestricted |= index == 0 && range == "*" && step.unwrap_or(1) == 1;
            let (low, high) = self.bounds(range, step.is_some()).ok_or_else(invalid)?;
            for value in (low..=high).step_by(step.unwrap_or(1)) {
                values |= self.bit(value);
            }
        }
        let starts_with_star = text.split([',', '/']).next() == Some("*");
        Ok(ParsedField { values: (!unrestricted).then_some(values), starts_with_star })
    }
}

/// A non-negative decimal integer without sign or spaces.
fn decimal(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}
