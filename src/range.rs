use anyhow::{Result, bail};
use chrono::{Datelike, Duration, Months, NaiveDate};

pub enum RangeKind {
    Today,
    Yesterday,
    Tomorrow,
    Date(NaiveDate),
    ThisWeek,
    NextWeek,
    LastWeek,
    ThisMonth,
    NextMonth,
    LastMonth,
    Days(u32),
}

pub fn compute_range(kind: RangeKind, today: NaiveDate) -> Result<(NaiveDate, NaiveDate)> {
    match kind {
        RangeKind::Today => Ok((today, today)),
        RangeKind::Yesterday => {
            let d = today - Duration::days(1);
            Ok((d, d))
        }
        RangeKind::Tomorrow => {
            let d = today + Duration::days(1);
            Ok((d, d))
        }
        RangeKind::Date(date) => Ok((date, date)),
        RangeKind::ThisWeek => Ok(week_bounds(today)),
        RangeKind::NextWeek => {
            let (mon, sun) = week_bounds(today);
            Ok((mon + Duration::days(7), sun + Duration::days(7)))
        }
        RangeKind::LastWeek => {
            let (mon, sun) = week_bounds(today);
            Ok((mon - Duration::days(7), sun - Duration::days(7)))
        }
        RangeKind::ThisMonth => Ok(month_bounds(today)),
        RangeKind::NextMonth => {
            let anchor = today.checked_add_months(Months::new(1)).unwrap();
            Ok(month_bounds(anchor))
        }
        RangeKind::LastMonth => {
            let anchor = today.checked_sub_months(Months::new(1)).unwrap();
            Ok(month_bounds(anchor))
        }
        RangeKind::Days(n) => {
            if n == 0 {
                bail!("days must be at least 1");
            }
            Ok((today, today + Duration::days(n as i64 - 1)))
        }
    }
}

fn week_bounds(today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let days_from_monday = today.weekday().num_days_from_monday() as i64;
    let monday = today - Duration::days(days_from_monday);
    let sunday = monday + Duration::days(6);
    (monday, sunday)
}

fn month_bounds(anchor: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = anchor.with_day(1).unwrap();
    let last = first
        .checked_add_months(Months::new(1))
        .unwrap()
        .pred_opt()
        .unwrap();
    (first, last)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn today_returns_single_day() {
        let today = d(2026, 4, 12);
        let got = compute_range(RangeKind::Today, today).unwrap();
        assert_eq!(got, (today, today));
    }

    #[test]
    fn yesterday_returns_prior_day() {
        let today = d(2026, 4, 12);
        let got = compute_range(RangeKind::Yesterday, today).unwrap();
        assert_eq!(got, (d(2026, 4, 11), d(2026, 4, 11)));
    }

    #[test]
    fn tomorrow_returns_next_day() {
        let today = d(2026, 4, 12);
        let got = compute_range(RangeKind::Tomorrow, today).unwrap();
        assert_eq!(got, (d(2026, 4, 13), d(2026, 4, 13)));
    }

    #[test]
    fn date_returns_given_day() {
        let today = d(2026, 4, 12);
        let got = compute_range(RangeKind::Date(d(2026, 7, 1)), today).unwrap();
        assert_eq!(got, (d(2026, 7, 1), d(2026, 7, 1)));
    }

    #[test]
    fn this_week_midweek_spans_monday_sunday() {
        let today = d(2026, 4, 15);
        let got = compute_range(RangeKind::ThisWeek, today).unwrap();
        assert_eq!(got, (d(2026, 4, 13), d(2026, 4, 19)));
    }

    #[test]
    fn this_week_on_sunday() {
        let today = d(2026, 4, 12);
        let got = compute_range(RangeKind::ThisWeek, today).unwrap();
        assert_eq!(got, (d(2026, 4, 6), d(2026, 4, 12)));
    }

    #[test]
    fn next_week_shifts_plus_seven() {
        let today = d(2026, 4, 15);
        let got = compute_range(RangeKind::NextWeek, today).unwrap();
        assert_eq!(got, (d(2026, 4, 20), d(2026, 4, 26)));
    }

    #[test]
    fn last_week_shifts_minus_seven() {
        let today = d(2026, 4, 15);
        let got = compute_range(RangeKind::LastWeek, today).unwrap();
        assert_eq!(got, (d(2026, 4, 6), d(2026, 4, 12)));
    }

    #[test]
    fn this_month_spans_first_to_last_of_april() {
        let today = d(2026, 4, 15);
        let got = compute_range(RangeKind::ThisMonth, today).unwrap();
        assert_eq!(got, (d(2026, 4, 1), d(2026, 4, 30)));
    }

    #[test]
    fn next_month_spans_may_1_to_31() {
        let today = d(2026, 4, 15);
        let got = compute_range(RangeKind::NextMonth, today).unwrap();
        assert_eq!(got, (d(2026, 5, 1), d(2026, 5, 31)));
    }

    #[test]
    fn last_month_spans_march_1_to_31() {
        let today = d(2026, 4, 15);
        let got = compute_range(RangeKind::LastMonth, today).unwrap();
        assert_eq!(got, (d(2026, 3, 1), d(2026, 3, 31)));
    }

    #[test]
    fn next_month_year_rollover() {
        let today = d(2026, 12, 15);
        let got = compute_range(RangeKind::NextMonth, today).unwrap();
        assert_eq!(got, (d(2027, 1, 1), d(2027, 1, 31)));
    }

    #[test]
    fn last_month_year_rollover() {
        let today = d(2026, 1, 10);
        let got = compute_range(RangeKind::LastMonth, today).unwrap();
        assert_eq!(got, (d(2025, 12, 1), d(2025, 12, 31)));
    }

    #[test]
    fn last_month_handles_shorter_month() {
        let today = d(2026, 3, 31);
        let got = compute_range(RangeKind::LastMonth, today).unwrap();
        assert_eq!(got, (d(2026, 2, 1), d(2026, 2, 28)));
    }

    #[test]
    fn days_one_is_today_only() {
        let today = d(2026, 4, 12);
        let got = compute_range(RangeKind::Days(1), today).unwrap();
        assert_eq!(got, (today, today));
    }

    #[test]
    fn days_three_is_today_plus_two() {
        let today = d(2026, 4, 12);
        let got = compute_range(RangeKind::Days(3), today).unwrap();
        assert_eq!(got, (today, d(2026, 4, 14)));
    }

    #[test]
    fn days_zero_errors() {
        let today = d(2026, 4, 12);
        let err = compute_range(RangeKind::Days(0), today).unwrap_err();
        assert!(err.to_string().contains("at least 1"));
    }
}
