//! Calendar aggregation. A missing observation is not a zero. Tokens are additive;
//! a quota is a balance, so preserve the range and the last sample in each bucket.
use crate::quota_log::Sample;
use chrono::{Datelike, Local, NaiveDate, TimeZone};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Period {
    Hour,
    #[default]
    Day,
    Week,
    Month,
}

impl Period {
    pub fn width(self) -> i64 {
        match self {
            Self::Hour => 24,
            Self::Day => 28,
            Self::Week | Self::Month => 12,
        }
    }

    fn date_key(self, day: NaiveDate) -> i64 {
        let n = i64::from(day.num_days_from_ce());
        match self {
            Self::Day => n,
            // 0001-01-01 was Monday. Keep weeks intact across New Year.
            Self::Week => (n - 1).div_euclid(7),
            Self::Month => i64::from(day.year()) * 12 + i64::from(day.month0()),
            Self::Hour => unreachable!(),
        }
    }

    pub fn current(self) -> i64 {
        let now = Local::now();
        if self == Self::Hour {
            now.timestamp().div_euclid(3600)
        } else {
            self.date_key(now.date_naive())
        }
    }

    fn start(self, key: i64) -> Option<NaiveDate> {
        match self {
            Self::Day => NaiveDate::from_num_days_from_ce_opt(key.try_into().ok()?),
            Self::Week => NaiveDate::from_num_days_from_ce_opt((key * 7 + 1).try_into().ok()?),
            Self::Month => NaiveDate::from_ymd_opt(
                key.div_euclid(12).try_into().ok()?,
                key.rem_euclid(12) as u32 + 1,
                1,
            ),
            Self::Hour => None,
        }
    }

    pub fn label(self, key: i64, full: bool) -> String {
        if self == Self::Hour {
            return local_time(key * 3600, if full { "%m-%d %H:%M" } else { "%H:%M" });
        }
        let Some(start) = self.start(key) else {
            return "—".into();
        };
        match (self, full) {
            (Self::Week, true) => format!(
                "{} – {}",
                start.format("%Y-%m-%d"),
                (start + chrono::Days::new(6)).format("%m-%d")
            ),
            (Self::Month, _) => start.format("%Y-%m").to_string(),
            (_, true) => start.format("%Y-%m-%d").to_string(),
            _ => start.format("%m-%d").to_string(),
        }
    }
}

pub fn local_time(at: i64, fmt: &str) -> String {
    Local
        .timestamp_opt(at, 0)
        .single()
        .map(|date| date.format(fmt).to_string())
        .unwrap_or_else(|| "—".to_owned())
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Bin {
    pub count: usize,
    pub tokens: u64,
    pub parts: [Option<u64>; 2],
    pub last: f64,
    pub low: f64,
    pub high: f64,
    pub at: i64,
    pub reset: Option<i64>,
}

impl Bin {
    fn sample(&mut self, s: &Sample) {
        let pct = 100. * s.remaining;
        self.low = if self.count == 0 {
            pct
        } else {
            self.low.min(pct)
        };
        self.high = self.high.max(pct);
        self.count += 1;
        if self.count == 1 || s.at >= self.at {
            self.at = s.at;
            self.reset = s.reset;
            self.last = pct;
        }
    }
}

#[derive(Default)]
pub struct Series {
    bins: [BTreeMap<i64, Bin>; 4],
}

const CALENDAR: [Period; 3] = [Period::Day, Period::Week, Period::Month];

impl Series {
    /// Aggregate the union of reported dates. Each date counts once, even when
    /// both sources have observations. Keep absent contributions distinct from zero.
    pub fn stacked(codex: &BTreeMap<NaiveDate, u64>, agy: &BTreeMap<NaiveDate, u64>) -> Self {
        let mut combined = Series::default();
        for (index, days) in [codex, agy].into_iter().enumerate() {
            for (&day, &n) in days {
                for period in CALENDAR {
                    let b = combined.bins[period as usize]
                        .entry(period.date_key(day))
                        .or_default();
                    b.tokens = b.tokens.saturating_add(n);
                    let part = b.parts[index].get_or_insert(0);
                    *part = part.saturating_add(n);
                    if index == 0 || !codex.contains_key(&day) {
                        b.count += 1;
                    }
                }
            }
        }
        combined
    }

    pub fn tokens(days: &BTreeMap<NaiveDate, u64>) -> Self {
        let mut data = Series::default();
        for (day, &value) in days {
            for period in CALENDAR {
                let b = data.bins[period as usize]
                    .entry(period.date_key(*day))
                    .or_default();
                b.tokens += value;
                b.count += 1;
            }
        }
        data
    }

    pub fn quotas(samples: Vec<Sample>) -> BTreeMap<String, Self> {
        let mut data = BTreeMap::<String, Self>::new();
        for s in samples {
            let Some(at) = Local.timestamp_opt(s.at, 0).single() else {
                continue;
            };
            let series = data.entry(s.id.clone()).or_default();
            series.bins[Period::Hour as usize]
                .entry(s.at.div_euclid(3600))
                .or_default()
                .sample(&s);
            for period in CALENDAR {
                let key = period.date_key(at.date_naive());
                series.bins[period as usize]
                    .entry(key)
                    .or_default()
                    .sample(&s);
            }
        }
        data
    }

    pub fn bins(&self, period: Period) -> &BTreeMap<i64, Bin> {
        &self.bins[period as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacks_by_calendar_date_and_preserves_gaps() {
        let a = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let b = a.succ_opt().unwrap();
        let c = b.succ_opt().unwrap();
        let data = Series::stacked(
            &BTreeMap::from([(a, 12), (b, 0)]),
            &BTreeMap::from([(a, 5), (c, 7)]),
        );
        let days = data.bins(Period::Day);
        assert_eq!(days[&Period::Day.date_key(a)].parts, [Some(12), Some(5)]);
        assert_eq!(days[&Period::Day.date_key(b)].parts, [Some(0), None]);
        assert_eq!(days[&Period::Day.date_key(c)].parts, [None, Some(7)]);
        for period in [Period::Month, Period::Week] {
            let bin = &data.bins(period)[&period.date_key(a)];
            assert_eq!(bin.tokens, 24);
            assert_eq!(bin.parts, [Some(12), Some(12)]);
            assert_eq!(bin.count, 3);
        }
    }

    #[test]
    fn monday_start_and_month_cross_year() {
        let days = BTreeMap::from([
            (NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(), 12),
            (NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(), 30),
            (NaiveDate::from_ymd_opt(2026, 1, 5).unwrap(), 0),
        ]);
        let series = Series::tokens(&days);
        let weeks = series.bins(Period::Week);
        assert_eq!(weeks.len(), 2);
        assert_eq!(weeks.first_key_value().unwrap().1.tokens, 42);
        assert_eq!(weeks.last_key_value().unwrap().1.tokens, 0);
        assert_eq!(series.bins(Period::Month).len(), 2);
        assert_eq!(series.bins(Period::Day).len(), 3);
        assert_eq!(
            Period::Week.label(*weeks.first_key_value().unwrap().0, true),
            "2025-12-29 – 01-04"
        );
    }

    #[test]
    fn separate_windows_and_preserve_balance_after_reset() {
        let sample = |id: &str, at, remaining| Sample {
            id: id.to_owned(),
            at,
            remaining,
            reset: None,
        };
        let data = Series::quotas(vec![
            sample("5h", 100, 0.8),
            sample("5h", 110, 0.),
            sample("5h", 125, 1.),
            sample("weekly", 105, 0.4),
            sample("5h", 7400, 0.55),
        ]);
        let hours = data["5h"].bins(Period::Hour);
        assert_eq!(hours.len(), 2);
        assert!(!hours.contains_key(&1));
        assert_eq!(
            (hours[&0].low, hours[&0].high, hours[&0].last),
            (0., 100., 100.)
        );
        assert_eq!(data["weekly"].bins(Period::Hour)[&0].last, 40.);
        assert_eq!(hours[&0].count, 3);
    }
}
