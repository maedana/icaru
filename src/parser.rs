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
    pub end: Option<EventTime>,
    pub calendar_name: String,
    pub color: String,
    pub rrule: Option<String>,
    pub uid: Option<String>,
    pub recurrence_id: Option<EventTime>,
    pub exdates: Vec<EventTime>,
}

impl Event {
    pub fn start_date(&self) -> NaiveDate {
        match &self.start {
            EventTime::AllDay(d) => *d,
            EventTime::DateTime(dt) => dt.with_timezone(&chrono::Local).date_naive(),
        }
    }
}

fn date_perhaps_time_to_event_time(dpt: icalendar::DatePerhapsTime) -> Result<EventTime> {
    use icalendar::CalendarDateTime;
    match dpt {
        icalendar::DatePerhapsTime::Date(nd) => Ok(EventTime::AllDay(nd)),
        icalendar::DatePerhapsTime::DateTime(dt) => match dt {
            CalendarDateTime::Floating(naive) => {
                let local_dt = chrono::Local
                    .from_local_datetime(&naive)
                    .single()
                    .ok_or_else(|| anyhow::anyhow!("ambiguous datetime in local timezone"))?;
                let utc_tz = chrono_tz::UTC;
                let aware = utc_tz.from_utc_datetime(&local_dt.naive_utc());
                Ok(EventTime::DateTime(aware))
            }
            CalendarDateTime::Utc(utc) => {
                let tz: Tz = chrono_tz::UTC;
                let aware = tz.from_utc_datetime(&utc.naive_utc());
                Ok(EventTime::DateTime(aware))
            }
            CalendarDateTime::WithTimezone { date_time, tzid } => {
                let tz: Tz = tzid.parse().unwrap_or_else(|_| {
                    eprintln!("warning: unknown timezone '{}', falling back to UTC", tzid);
                    chrono_tz::UTC
                });
                let aware = tz
                    .from_local_datetime(&date_time)
                    .single()
                    .ok_or_else(|| anyhow::anyhow!("ambiguous datetime"))?;
                Ok(EventTime::DateTime(aware))
            }
        },
    }
}

fn parse_datetime_str(s: &str, tzid: Option<&str>) -> Option<EventTime> {
    let s = s.trim();
    if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) {
        // VALUE=DATE: YYYYMMDD
        let date = NaiveDate::parse_from_str(s, "%Y%m%d").ok()?;
        return Some(EventTime::AllDay(date));
    }
    if s.ends_with('Z') {
        // UTC datetime: YYYYMMDDTHHMMSSz
        let naive = chrono::NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%SZ").ok()?;
        let tz: Tz = chrono_tz::UTC;
        return Some(EventTime::DateTime(tz.from_utc_datetime(&naive)));
    }
    // Local datetime with TZID
    let naive = chrono::NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%S").ok()?;
    let tz: Tz = tzid.and_then(|t| t.parse().ok()).unwrap_or(chrono_tz::UTC);
    let aware = tz.from_local_datetime(&naive).single()?;
    Some(EventTime::DateTime(aware))
}

fn parse_exdates(props: Option<&[icalendar::Property]>) -> Vec<EventTime> {
    let Some(props) = props else {
        return vec![];
    };
    let mut exdates = Vec::new();
    for prop in props {
        let tzid = prop.params().get("TZID").map(|p| p.value());
        // EXDATE values can be comma-separated
        for val in prop.value().split(',') {
            if let Some(et) = parse_datetime_str(val, tzid) {
                exdates.push(et);
            }
        }
    }
    exdates
}

pub fn parse_ics(content: &str, calendar_name: &str, color: &str) -> Result<Vec<Event>> {
    use icalendar::{Calendar, CalendarComponent, Component};
    let calendar: Calendar = content.parse().map_err(|e| anyhow::anyhow!("{}", e))?;

    let mut events = Vec::new();
    for component in calendar.components.iter() {
        if let CalendarComponent::Event(ev) = component {
            let summary = ev.get_summary().unwrap_or("(no title)").to_string();

            let start = match ev.get_start() {
                Some(dpt) => date_perhaps_time_to_event_time(dpt)?,
                None => continue,
            };

            let end = ev
                .get_end()
                .and_then(|dpt| date_perhaps_time_to_event_time(dpt).ok());

            let rrule = ev.property_value("RRULE").map(str::to_string);
            let uid = ev.property_value("UID").map(str::to_string);

            let exdates = parse_exdates(ev.multi_properties().get("EXDATE").map(|v| v.as_slice()));

            let recurrence_id = ev
                .get_recurrence_id()
                .and_then(|dpt| date_perhaps_time_to_event_time(dpt).ok());

            events.push(Event {
                summary,
                start,
                end,
                calendar_name: calendar_name.to_string(),
                color: color.to_string(),
                rrule,
                uid,
                recurrence_id,
                exdates,
            });
        }
    }
    Ok(events)
}

enum Duration {
    Seconds(i64),
    Days(i64),
}

pub fn expand_recurring(events: Vec<Event>, from: NaiveDate, to: NaiveDate) -> Vec<Event> {
    use rrule::RRuleSet;
    use std::collections::HashMap;

    // Build exclusion map from RECURRENCE-ID overrides:
    // (calendar_name, uid) → list of original times to exclude from RRULE expansion
    let mut recurrence_id_exclusions: HashMap<(String, String), Vec<EventTime>> = HashMap::new();
    for event in &events {
        if let (Some(rid), Some(uid)) = (&event.recurrence_id, &event.uid) {
            recurrence_id_exclusions
                .entry((event.calendar_name.clone(), uid.clone()))
                .or_default()
                .push(rid.clone());
        }
    }

    let mut result = Vec::new();

    for event in events {
        let Some(ref rrule_str) = event.rrule else {
            result.push(event);
            continue;
        };

        let dtstart = match &event.start {
            EventTime::AllDay(d) => {
                format!("DTSTART;VALUE=DATE:{}\n", d.format("%Y%m%d"))
            }
            EventTime::DateTime(dt) => {
                format!("DTSTART:{}\n", dt.naive_utc().format("%Y%m%dT%H%M%SZ"))
            }
        };

        let rrule_input = format!("{}RRULE:{}", dtstart, rrule_str);

        let rruleset: RRuleSet = match rrule_input.parse() {
            Ok(r) => r,
            Err(_) => {
                result.push(event);
                continue;
            }
        };

        // Mismatched start/end variants (e.g. AllDay + DateTime) collapse to None
        // so the occurrence simply loses its end time instead of propagating garbage.
        let duration: Option<Duration> = match (&event.start, &event.end) {
            (EventTime::DateTime(s), Some(EventTime::DateTime(e))) => {
                Some(Duration::Seconds((*e - *s).num_seconds()))
            }
            (EventTime::AllDay(s), Some(EventTime::AllDay(e))) => {
                Some(Duration::Days((*e - *s).num_days()))
            }
            _ => None,
        };

        // Pre-compute the exclusion list for this event's RECURRENCE-ID overrides
        let rid_exclusions = event.uid.as_ref().and_then(|uid| {
            let key = (event.calendar_name.as_str(), uid.as_str());
            // Look up using references to avoid cloning
            recurrence_id_exclusions.iter().find_map(|((cn, u), v)| {
                if cn == key.0 && u == key.1 {
                    Some(v)
                } else {
                    None
                }
            })
        });

        // Safety cap: ~10 years of daily events. Guards against infinite rules.
        for dt in (&rruleset).into_iter().take(3_650) {
            let occurrence_date = dt.date_naive();
            if occurrence_date > to {
                break;
            }
            if occurrence_date < from {
                continue;
            }
            let new_start = match &event.start {
                EventTime::AllDay(_) => EventTime::AllDay(occurrence_date),
                EventTime::DateTime(_) => {
                    EventTime::DateTime(chrono_tz::UTC.from_utc_datetime(&dt.naive_utc()))
                }
            };

            let new_end = match (&duration, &new_start) {
                (Some(Duration::Seconds(secs)), EventTime::DateTime(s)) => {
                    Some(EventTime::DateTime(*s + chrono::Duration::seconds(*secs)))
                }
                (Some(Duration::Days(days)), EventTime::AllDay(d)) => {
                    Some(EventTime::AllDay(*d + chrono::Duration::days(*days)))
                }
                _ => None,
            };

            // Skip occurrences that match an EXDATE
            if event.exdates.iter().any(|ex| ex == &new_start) {
                continue;
            }

            // Skip occurrences that are overridden by a RECURRENCE-ID
            if let Some(exclusions) = rid_exclusions
                && exclusions.iter().any(|ex| ex == &new_start)
            {
                continue;
            }

            result.push(Event {
                summary: event.summary.clone(),
                start: new_start,
                end: new_end,
                calendar_name: event.calendar_name.clone(),
                color: event.color.clone(),
                rrule: None,
                uid: event.uid.clone(),
                recurrence_id: None,
                exdates: vec![],
            });
        }
    }

    // Deduplicate by (calendar_name, summary, local_date, local_hour, local_minute).
    // This removes duplicates that arise when an RRULE master event and a
    // RECURRENCE-ID override instance both expand to the same occurrence.
    let mut seen = std::collections::HashSet::new();
    result.retain(|e| {
        use chrono::Timelike;
        let date = e.start_date();
        let time_key = match &e.start {
            EventTime::AllDay(_) => (-1i32, -1i32),
            EventTime::DateTime(dt) => {
                let local = dt.with_timezone(&chrono::Local);
                (local.hour() as i32, local.minute() as i32)
            }
        };
        let identity = e.uid.as_deref().unwrap_or(&e.summary);
        seen.insert((
            e.calendar_name.clone(),
            identity.to_string(),
            date,
            time_key,
        ))
    });

    result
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

    fn make_rrule_ics(dtstart: &str, rrule: &str, summary: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\n\
             VERSION:2.0\r\n\
             BEGIN:VEVENT\r\n\
             DTSTART:{}\r\n\
             RRULE:{}\r\n\
             SUMMARY:{}\r\n\
             END:VEVENT\r\n\
             END:VCALENDAR\r\n",
            dtstart, rrule, summary
        )
    }

    #[test]
    fn test_parse_allday_event() {
        let ics = make_allday_ics("20260223", "All-day event");
        let events = parse_ics(&ics, "Test cal", "blue").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "All-day event");
        assert_eq!(
            events[0].start,
            EventTime::AllDay(NaiveDate::from_ymd_opt(2026, 2, 23).unwrap())
        );
        assert_eq!(events[0].calendar_name, "Test cal");
        assert_eq!(events[0].color, "blue");
        assert_eq!(events[0].rrule, None);
    }

    #[test]
    fn test_parse_datetime_event_utc() {
        let ics = make_datetime_ics("20260223T090000Z", "UTC meeting");
        let events = parse_ics(&ics, "Work", "red").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "UTC meeting");
        assert_eq!(
            events[0].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 23).unwrap()
        );
        assert_eq!(events[0].color, "red");
        assert_eq!(events[0].rrule, None);
    }

    #[test]
    fn test_parse_datetime_event_with_tzid() {
        let ics = make_tzid_ics("20260223T090000", "Asia/Tokyo", "Weekly meeting");
        let events = parse_ics(&ics, "Work", "green").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].summary, "Weekly meeting");
        assert_eq!(
            events[0].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 23).unwrap()
        );
        if let EventTime::DateTime(dt) = &events[0].start {
            assert_eq!(dt.hour(), 9);
        } else {
            panic!("expected DateTime");
        }
        assert_eq!(events[0].rrule, None);
    }

    #[test]
    fn test_parse_multibyte_summary() {
        let ics = make_allday_ics("20260224", "Cafe: special chars & symbols");
        let events = parse_ics(&ics, "school", "yellow").unwrap();
        assert_eq!(events[0].summary, "Cafe: special chars & symbols");
    }

    #[test]
    fn test_parse_multiple_events() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART;VALUE=DATE:20260223\r\n\
                   SUMMARY:Event 1\r\n\
                   END:VEVENT\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART:20260224T100000Z\r\n\
                   SUMMARY:Event 2\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "family", "cyan").unwrap();
        assert_eq!(events.len(), 2);
    }

    #[test]
    fn test_parse_empty_calendar() {
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n";
        let events = parse_ics(ics, "empty", "").unwrap();
        assert!(events.is_empty());
    }

    #[test]
    fn test_parse_rrule_field() {
        let ics = make_rrule_ics("20260216T090000Z", "FREQ=WEEKLY;BYDAY=MO", "Weekly meeting");
        let events = parse_ics(&ics, "Work", "blue").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].rrule, Some("FREQ=WEEKLY;BYDAY=MO".to_string()));
    }

    #[test]
    fn test_expand_non_recurring_unchanged() {
        let event = Event {
            summary: "meeting".to_string(),
            start: EventTime::AllDay(NaiveDate::from_ymd_opt(2026, 2, 18).unwrap()),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: None,
            uid: None,
            recurrence_id: None,
            exdates: vec![],
        };
        let from = NaiveDate::from_ymd_opt(2026, 2, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 2, 22).unwrap();
        let result = expand_recurring(vec![event.clone()], from, to);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0], event);
    }

    #[test]
    fn test_expand_recurring_weekly() {
        // Weekly Monday event starting 2026-02-09; range [2026-02-16, 2026-02-22] → 1 hit
        let event = Event {
            summary: "Weekly meeting".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 2, 9)
                        .unwrap()
                        .and_hms_opt(9, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: Some("FREQ=WEEKLY;BYDAY=MO".to_string()),
            uid: None,
            recurrence_id: None,
            exdates: vec![],
        };
        let from = NaiveDate::from_ymd_opt(2026, 2, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 2, 22).unwrap();
        let result = expand_recurring(vec![event], from, to);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].summary, "Weekly meeting");
        assert_eq!(result[0].color, "blue");
        assert_eq!(
            result[0].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 16).unwrap()
        );
        assert_eq!(result[0].rrule, None);
    }

    #[test]
    fn test_expand_recurring_deduplicates() {
        // Master (RRULE) + RECURRENCE-ID override for the same occurrence → 1 result
        let master = Event {
            summary: "Weekly meeting".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 2, 9)
                        .unwrap()
                        .and_hms_opt(9, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: Some("FREQ=WEEKLY;BYDAY=MO".to_string()),
            uid: None,
            recurrence_id: None,
            exdates: vec![],
        };
        let override_event = Event {
            summary: "Weekly meeting".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 2, 16)
                        .unwrap()
                        .and_hms_opt(9, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: None,
            uid: None,
            recurrence_id: None,
            exdates: vec![],
        };
        let from = NaiveDate::from_ymd_opt(2026, 2, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 2, 16).unwrap();
        let result = expand_recurring(vec![master, override_event], from, to);
        assert_eq!(result.len(), 1);
    }

    #[test]
    fn test_expand_recurring_daily() {
        // Daily event starting 2026-02-20; range [2026-02-20, 2026-02-22] → 3 hits
        let event = Event {
            summary: "Daily standup".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 2, 20)
                        .unwrap()
                        .and_hms_opt(10, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "habits".to_string(),
            color: "green".to_string(),
            rrule: Some("FREQ=DAILY".to_string()),
            uid: None,
            recurrence_id: None,
            exdates: vec![],
        };
        let from = NaiveDate::from_ymd_opt(2026, 2, 20).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 2, 22).unwrap();
        let result = expand_recurring(vec![event], from, to);
        assert_eq!(result.len(), 3);
        assert_eq!(
            result[0].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 20).unwrap()
        );
        assert_eq!(
            result[1].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 21).unwrap()
        );
        assert_eq!(
            result[2].start_date(),
            NaiveDate::from_ymd_opt(2026, 2, 22).unwrap()
        );
    }

    #[test]
    fn test_parse_exdate_utc() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART:20260316T060000Z\r\n\
                   RRULE:FREQ=DAILY;COUNT=5\r\n\
                   EXDATE:20260318T060000Z\r\n\
                   SUMMARY:Daily\r\n\
                   UID:exdate-test\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].exdates.len(), 1);
        if let EventTime::DateTime(dt) = &events[0].exdates[0] {
            assert_eq!(
                dt.naive_utc(),
                NaiveDate::from_ymd_opt(2026, 3, 18)
                    .unwrap()
                    .and_hms_opt(6, 0, 0)
                    .unwrap()
            );
        } else {
            panic!("expected DateTime exdate");
        }
    }

    #[test]
    fn test_parse_exdate_with_tzid() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART;TZID=Asia/Tokyo:20260316T150000\r\n\
                   RRULE:FREQ=DAILY;COUNT=5\r\n\
                   EXDATE;TZID=Asia/Tokyo:20260318T150000\r\n\
                   SUMMARY:Daily\r\n\
                   UID:exdate-tz-test\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        assert_eq!(events[0].exdates.len(), 1);
        if let EventTime::DateTime(dt) = &events[0].exdates[0] {
            assert_eq!(dt.hour(), 15);
        } else {
            panic!("expected DateTime exdate");
        }
    }

    #[test]
    fn test_parse_exdate_allday() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART;VALUE=DATE:20260316\r\n\
                   RRULE:FREQ=DAILY;COUNT=5\r\n\
                   EXDATE;VALUE=DATE:20260318\r\n\
                   SUMMARY:Daily\r\n\
                   UID:exdate-allday-test\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        assert_eq!(events[0].exdates.len(), 1);
        assert_eq!(
            events[0].exdates[0],
            EventTime::AllDay(NaiveDate::from_ymd_opt(2026, 3, 18).unwrap())
        );
    }

    #[test]
    fn test_parse_exdate_multiple_values() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART:20260316T060000Z\r\n\
                   RRULE:FREQ=DAILY;COUNT=5\r\n\
                   EXDATE:20260317T060000Z,20260319T060000Z\r\n\
                   SUMMARY:Daily\r\n\
                   UID:exdate-multi-test\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        assert_eq!(events[0].exdates.len(), 2);
    }

    #[test]
    fn test_expand_recurring_excludes_exdate() {
        // Daily event 3/16-3/20, EXDATE=3/18 → 4 occurrences (not 5)
        let event = Event {
            summary: "Daily".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 16)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: Some("FREQ=DAILY;COUNT=5".to_string()),
            uid: Some("exdate-expand-test".to_string()),
            recurrence_id: None,
            exdates: vec![EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 18)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            )],
        };
        let from = NaiveDate::from_ymd_opt(2026, 3, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 3, 20).unwrap();
        let result = expand_recurring(vec![event], from, to);
        assert_eq!(result.len(), 4);
        let dates: Vec<NaiveDate> = result.iter().map(|e| e.start_date()).collect();
        assert!(!dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 18).unwrap()));
    }

    #[test]
    fn test_expand_recurring_excludes_exdate_allday() {
        let event = Event {
            summary: "Daily".to_string(),
            start: EventTime::AllDay(NaiveDate::from_ymd_opt(2026, 3, 16).unwrap()),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: Some("FREQ=DAILY;COUNT=5".to_string()),
            uid: Some("exdate-allday-expand".to_string()),
            recurrence_id: None,
            exdates: vec![EventTime::AllDay(
                NaiveDate::from_ymd_opt(2026, 3, 18).unwrap(),
            )],
        };
        let from = NaiveDate::from_ymd_opt(2026, 3, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 3, 20).unwrap();
        let result = expand_recurring(vec![event], from, to);
        assert_eq!(result.len(), 4);
        let dates: Vec<NaiveDate> = result.iter().map(|e| e.start_date()).collect();
        assert!(!dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 18).unwrap()));
    }

    #[test]
    fn test_expand_recurring_excludes_recurrence_id_override() {
        // Master: weekly Wed 15:00 JST, UID=X
        // Override: RECURRENCE-ID=2026-03-18T06:00:00Z (Wed 15:00 JST), DTSTART=2026-03-19T06:00:00Z
        // Range [3/16, 3/22] → should show 3/19 (override) but NOT 3/18 (original)
        let master = Event {
            summary: "JFA 定例".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 11)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: Some("FREQ=WEEKLY;BYDAY=WE".to_string()),
            uid: Some("jfa-teirei".to_string()),
            recurrence_id: None,
            exdates: vec![],
        };
        let override_event = Event {
            summary: "JFA 定例".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 19)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: None,
            uid: Some("jfa-teirei".to_string()),
            recurrence_id: Some(EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 18)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            )),
            exdates: vec![],
        };
        let from = NaiveDate::from_ymd_opt(2026, 3, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 3, 22).unwrap();
        let result = expand_recurring(vec![master, override_event], from, to);

        let dates: Vec<NaiveDate> = result.iter().map(|e| e.start_date()).collect();
        // 3/18 should NOT appear (overridden), 3/19 should appear (override target)
        assert!(
            !dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 18).unwrap()),
            "3/18 should be excluded by recurrence-id override"
        );
        assert!(
            dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 19).unwrap()),
            "3/19 should appear as the override event"
        );
    }

    #[test]
    fn test_expand_recurring_exdate_and_recurrence_id_combined() {
        // Daily 3/16-3/20 (5 days), EXDATE=3/17, RECURRENCE-ID override moves 3/19→3/21
        // Expected: 3/16, 3/18, 3/20, 3/21 (4 events in range 3/16-3/21)
        let master = Event {
            summary: "Daily".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 16)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: Some("FREQ=DAILY;COUNT=5".to_string()),
            uid: Some("combined-test".to_string()),
            recurrence_id: None,
            exdates: vec![EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 17)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            )],
        };
        let override_event = Event {
            summary: "Daily".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 21)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            ),
            end: None,
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: None,
            uid: Some("combined-test".to_string()),
            recurrence_id: Some(EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 3, 19)
                        .unwrap()
                        .and_hms_opt(6, 0, 0)
                        .unwrap(),
                ),
            )),
            exdates: vec![],
        };
        let from = NaiveDate::from_ymd_opt(2026, 3, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 3, 21).unwrap();
        let result = expand_recurring(vec![master, override_event], from, to);

        let dates: Vec<NaiveDate> = result.iter().map(|e| e.start_date()).collect();
        assert_eq!(result.len(), 4, "dates: {:?}", dates);
        assert!(dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 16).unwrap()));
        assert!(!dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 17).unwrap())); // EXDATE
        assert!(dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 18).unwrap()));
        assert!(!dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 19).unwrap())); // RECURRENCE-ID
        assert!(dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 20).unwrap()));
        assert!(dates.contains(&NaiveDate::from_ymd_opt(2026, 3, 21).unwrap())); // override target
    }

    #[test]
    fn test_parse_recurrence_id_utc() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART:20260319T060000Z\r\n\
                   RECURRENCE-ID:20260318T060000Z\r\n\
                   SUMMARY:Moved meeting\r\n\
                   UID:recurrence-id-test\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        assert_eq!(events.len(), 1);
        assert!(events[0].recurrence_id.is_some());
        if let Some(EventTime::DateTime(dt)) = &events[0].recurrence_id {
            assert_eq!(
                dt.naive_utc(),
                NaiveDate::from_ymd_opt(2026, 3, 18)
                    .unwrap()
                    .and_hms_opt(6, 0, 0)
                    .unwrap()
            );
        } else {
            panic!("expected DateTime recurrence_id");
        }
    }

    #[test]
    fn test_parse_recurrence_id_with_tzid() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART;TZID=Asia/Tokyo:20260319T150000\r\n\
                   RECURRENCE-ID;TZID=Asia/Tokyo:20260318T150000\r\n\
                   SUMMARY:Moved meeting\r\n\
                   UID:recurrence-id-tz-test\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        assert!(events[0].recurrence_id.is_some());
        if let Some(EventTime::DateTime(dt)) = &events[0].recurrence_id {
            assert_eq!(dt.hour(), 15);
        } else {
            panic!("expected DateTime recurrence_id");
        }
    }

    #[test]
    fn test_parse_dtend_utc() {
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART:20260223T090000Z\r\n\
                   DTEND:20260223T100000Z\r\n\
                   SUMMARY:Meeting\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        assert_eq!(events.len(), 1);
        match &events[0].end {
            Some(EventTime::DateTime(dt)) => {
                assert_eq!(
                    dt.naive_utc(),
                    NaiveDate::from_ymd_opt(2026, 2, 23)
                        .unwrap()
                        .and_hms_opt(10, 0, 0)
                        .unwrap()
                );
            }
            other => panic!("expected DateTime end, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_dtend_with_tzid() {
        use chrono::Timelike;
        let ics = "BEGIN:VCALENDAR\r\n\
                   VERSION:2.0\r\n\
                   BEGIN:VEVENT\r\n\
                   DTSTART;TZID=Asia/Tokyo:20260223T090000\r\n\
                   DTEND;TZID=Asia/Tokyo:20260223T103000\r\n\
                   SUMMARY:Meeting\r\n\
                   END:VEVENT\r\n\
                   END:VCALENDAR\r\n";
        let events = parse_ics(ics, "Work", "blue").unwrap();
        match &events[0].end {
            Some(EventTime::DateTime(dt)) => {
                assert_eq!(dt.hour(), 10);
                assert_eq!(dt.minute(), 30);
            }
            other => panic!("expected DateTime end, got {:?}", other),
        }
    }

    #[test]
    fn test_parse_missing_dtend_is_none() {
        let ics = make_datetime_ics("20260223T090000Z", "No end");
        let events = parse_ics(&ics, "Work", "blue").unwrap();
        assert_eq!(events[0].end, None);
    }

    #[test]
    fn test_expand_recurring_preserves_duration() {
        // Weekly Monday meeting, 1-hour duration. Expand over a 3-week range
        // and confirm each occurrence has end = start + 1 hour.
        let event = Event {
            summary: "Weekly meeting".to_string(),
            start: EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 2, 9)
                        .unwrap()
                        .and_hms_opt(9, 0, 0)
                        .unwrap(),
                ),
            ),
            end: Some(EventTime::DateTime(
                chrono_tz::UTC.from_utc_datetime(
                    &NaiveDate::from_ymd_opt(2026, 2, 9)
                        .unwrap()
                        .and_hms_opt(10, 0, 0)
                        .unwrap(),
                ),
            )),
            calendar_name: "Work".to_string(),
            color: "blue".to_string(),
            rrule: Some("FREQ=WEEKLY;BYDAY=MO".to_string()),
            uid: None,
            recurrence_id: None,
            exdates: vec![],
        };
        let from = NaiveDate::from_ymd_opt(2026, 2, 16).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 3, 2).unwrap();
        let result = expand_recurring(vec![event], from, to);
        assert_eq!(result.len(), 3);
        for ev in &result {
            let (s, e) = match (&ev.start, &ev.end) {
                (EventTime::DateTime(s), Some(EventTime::DateTime(e))) => (*s, *e),
                _ => panic!("expected DateTime start and end"),
            };
            assert_eq!((e - s).num_seconds(), 3600);
        }
    }
}
