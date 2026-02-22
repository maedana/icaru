use anyhow::Result;
use chrono::{DateTime, NaiveDate, TimeZone};
use chrono_tz::Tz;

#[derive(Debug, Clone, PartialEq)]
pub enum EventTime {
    AllDay(NaiveDate),
    DateTime(DateTime<Tz>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub summary: String,
    pub start: EventTime,
    pub calendar_name: String,
}

impl Event {
    pub fn start_date(&self) -> NaiveDate {
        match &self.start {
            EventTime::AllDay(d) => *d,
            EventTime::DateTime(dt) => dt.date_naive(),
        }
    }
}

pub fn parse_ics(content: &str, calendar_name: &str) -> Result<Vec<Event>> {
    use icalendar::{Calendar, CalendarComponent, Component, DatePerhapsTime};
    let calendar: Calendar = content.parse().map_err(|e| anyhow::anyhow!("{}", e))?;

    let mut events = Vec::new();
    for component in calendar.components.iter() {
        if let CalendarComponent::Event(ev) = component {
            let summary = ev.get_summary().unwrap_or("(no title)").to_string();

            let start = match ev.get_start() {
                Some(DatePerhapsTime::Date(nd)) => EventTime::AllDay(nd),
                Some(DatePerhapsTime::DateTime(dt)) => {
                    use icalendar::CalendarDateTime;
                    match dt {
                        CalendarDateTime::Floating(naive) => {
                            let tz: Tz = "Asia/Tokyo".parse().unwrap();
                            let aware = tz
                                .from_local_datetime(&naive)
                                .single()
                                .ok_or_else(|| anyhow::anyhow!("ambiguous datetime"))?;
                            EventTime::DateTime(aware)
                        }
                        CalendarDateTime::Utc(utc) => {
                            let tz: Tz = "UTC".parse().unwrap();
                            let aware = tz.from_utc_datetime(&utc.naive_utc());
                            EventTime::DateTime(aware)
                        }
                        CalendarDateTime::WithTimezone { date_time, tzid } => {
                            let tz: Tz = tzid
                                .parse()
                                .unwrap_or_else(|_| "Asia/Tokyo".parse().unwrap());
                            let aware = tz
                                .from_local_datetime(&date_time)
                                .single()
                                .ok_or_else(|| anyhow::anyhow!("ambiguous datetime"))?;
                            EventTime::DateTime(aware)
                        }
                    }
                }
                None => continue,
            };

            events.push(Event {
                summary,
                start,
                calendar_name: calendar_name.to_string(),
            });
        }
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Timelike;

    fn make_allday_ics(date: &str, summary: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\n\
             VERSION:2.0\r\n\
             BEGIN:VEVENT\r\n\
             DTSTART;VALUE=DATE:{}\r\n\
             SUMMARY:{}\r\n\
             END:VEVENT\r\n\
             END:VCALENDAR\r\n",
            date, summary
        )
    }

    fn make_datetime_ics(dtstart: &str, summary: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\n\
             VERSION:2.0\r\n\
             BEGIN:VEVENT\r\n\
             DTSTART:{}\r\n\
             SUMMARY:{}\r\n\
             END:VEVENT\r\n\
             END:VCALENDAR\r\n",
            dtstart, summary
        )
    }

    fn make_tzid_ics(dtstart: &str, tzid: &str, summary: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\n\
             VERSION:2.0\r\n\
             BEGIN:VEVENT\r\n\
             DTSTART;TZID={}:{}\r\n\
             SUMMARY:{}\r\n\
             END:VEVENT\r\n\
             END:VCALENDAR\r\n",
            tzid, dtstart, summary
        )
    }

    #[test]
    fn test_parse_allday_event() {
        let ics = make_allday_ics("20260223", "終日イベント");
        let events = parse_ics(&ics, "テスト").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "終日イベント");
        assert_eq!(
            events[0].start,
            EventTime::AllDay(NaiveDate::from_ymd_opt(2026, 2, 23).unwrap())
        );
        assert_eq!(events[0].calendar_name, "テスト");
    }

    #[test]
    fn test_parse_datetime_event_utc() {
        let ics = make_datetime_ics("20260223T090000Z", "UTC会議");
        let events = parse_ics(&ics, "仕事").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "UTC会議");
        assert_eq!(
            events[0].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 23).unwrap()
        );
    }

    #[test]
    fn test_parse_datetime_event_with_tzid() {
        let ics = make_tzid_ics("20260223T090000", "Asia/Tokyo", "週次MTG");
        let events = parse_ics(&ics, "仕事").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "週次MTG");
        assert_eq!(
            events[0].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 23).unwrap()
        );
        if let EventTime::DateTime(dt) = &events[0].start {
            assert_eq!(dt.hour(), 9);
        } else {
            panic!("expected DateTime");
        }
    }

    #[test]
    fn test_parse_japanese_summary() {
        let ics = make_allday_ics("20260224", "学校参観日・日本語テスト");
        let events = parse_ics(&ics, "学校").unwrap();
        assert_eq!(events[0].summary, "学校参観日・日本語テスト");
    }

    #[test]
    fn test_parse_multiple_events() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART;VALUE=DATE:20260223\r\n\
                   SUMMARY:イベント1\r\n\
                   END:VEVENT\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART:20260224T100000Z\r\n\
                   SUMMARY:イベント2\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "家族").unwrap();
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn test_parse_empty_calendar() {
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n";
        let events = parse_ics(ics, "空").unwrap();
        assert!(events.is_empty());
    }
}
