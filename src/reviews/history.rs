//! Steam's public store histogram is independent of the reader's filters.
use chrono::{DateTime, Datelike, Months};
use serde::Deserialize;

const DAY: u32 = 86_400;
const MAX_BYTES: usize = 256 * 1024;

/// Both endpoints are inclusive UTC seconds for GetAppReviews.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Period {
    pub start: u32,
    pub end: u32,
    pub up: u32,
    pub down: u32,
}

pub(crate) fn fetch(app: u32) -> Option<Vec<Period>> {
    if app == 0 {
        return None;
    }
    let path = format!("/appreviewhistogram/{app}?l=russian&review_score_preference=0");
    let bytes = crate::native::fetch_progress(
        "store.steampowered.com",
        &path,
        false,
        Some(MAX_BYTES),
        |_| {},
    )?;
    parse(&bytes, crate::library::now())
}

#[derive(Deserialize)]
struct Histogram {
    success: u8,
    results: Report,
}

#[derive(Deserialize)]
struct Report {
    start_date: u32,
    end_date: u32,
    rollup_type: String,
    #[serde(default)]
    rollups: Vec<Counts>,
    #[serde(default)]
    recent: Vec<Counts>,
}

#[derive(Deserialize)]
struct Counts {
    date: u32,
    recommendations_up: u32,
    recommendations_down: u32,
}

fn next_boundary(date: u32, unit: &str) -> Option<u32> {
    match unit {
        "day" => date.checked_add(DAY),
        "week" => date.checked_add(7 * DAY),
        "month" => {
            let first = DateTime::from_timestamp(i64::from(date), 0)?;
            if first.day() != 1 {
                return None;
            }
            let next = first.checked_add_months(Months::new(1))?;
            next.timestamp().try_into().ok()
        }
        _ => None,
    }
}

fn parse(bytes: &[u8], now: u64) -> Option<Vec<Period>> {
    // fetch_progress can return a prefix when the limit is reached.
    if bytes.len() >= MAX_BYTES {
        return None;
    }
    let Histogram {
        success,
        results: r,
    } = serde_json::from_slice(bytes).ok()?;
    let span = r.end_date.checked_sub(r.start_date)?;
    if success != 1
        || r.start_date < 946_684_800 // 2000-01-01, before Steam
        || r.start_date % DAY != 0
        || r.end_date % DAY != 0
        || u64::from(r.end_date) > now
    {
        return None;
    }
    // end_date names the last day, including reviews on that date.
    let end = r.end_date.checked_add(DAY - 1)?;
    // The store uses recent *instead* of rollups for short histories.
    // Combining the two would double count reviews from the last 30 days.
    let (unit, mut rows) = if span < 30 * DAY
        && r.recent
            .iter()
            .any(|c| c.recommendations_up != 0 || c.recommendations_down != 0)
    {
        ("day", r.recent)
    } else {
        (r.rollup_type.as_str(), r.rollups)
    };
    rows.sort_unstable_by_key(|c| c.date);
    let mut periods = Vec::with_capacity(rows.len());
    let mut total = 0u32;
    let mut previous_end = 0;
    for row in rows {
        // Sparse reports omit inactive weeks. Never extend a bar into the gap.
        let start = row.date.max(r.start_date);
        let end = end.min(next_boundary(row.date, unit)?.checked_sub(1)?);
        if row.date % DAY != 0 || start > end || start <= previous_end {
            return None;
        }
        let up = row.recommendations_up;
        let down = row.recommendations_down;
        total = total.checked_add(up)?.checked_add(down)?;
        periods.push(Period {
            start,
            end,
            up,
            down,
        });
        previous_end = end;
    }
    (total > 0).then_some(periods)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const FEB: u32 = 1_706_745_600; // 2024-02-01 UTC

    fn row(day: u32) -> Value {
        json!({"date":FEB + day * DAY, "recommendations_up":2, "recommendations_down":1})
    }

    fn report(unit: &str, days: u32, rows: Vec<Value>) -> Value {
        json!({"success":1,"results":{
            "start_date":FEB, "end_date":FEB + (days - 1) * DAY,
            "rollup_type":unit, "rollups":rows
        }})
    }

    fn read(value: &Value) -> Option<Vec<Period>> {
        parse(value.to_string().as_bytes(), u64::from(FEB + 100 * DAY))
    }

    #[test]
    fn calendar_months_include_leap_day_and_clip_to_report() {
        let mut data = report("month", 32, vec![row(29), row(0)]);
        data["results"]["start_date"] = json!(FEB + DAY);
        data["results"]["recent"] = json!([row(31)]);
        let periods = read(&data).unwrap();
        assert_eq!(
            periods,
            [
                Period {
                    start: FEB + DAY,
                    end: FEB + 29 * DAY - 1,
                    up: 2,
                    down: 1
                },
                Period {
                    start: FEB + 29 * DAY,
                    end: FEB + 32 * DAY - 1,
                    up: 2,
                    down: 1
                },
            ]
        );
    }

    #[test]
    fn sparse_weeks_and_daily_history_do_not_overlap() {
        let mut data = report("week", 15, vec![row(0), row(14)]);
        let weeks = read(&data).unwrap();
        assert_eq!(weeks[0].end, FEB + 7 * DAY - 1);
        assert_eq!(weeks[1].end, FEB + 15 * DAY - 1);
        data["results"]["recent"] = json!((0..15).map(row).collect::<Vec<_>>());
        let days = read(&data).unwrap();
        assert_eq!(days.len(), 15);
        assert_eq!(days[0].end, FEB + DAY - 1);
        assert_eq!(days[14], weeks[1]);
    }

    #[test]
    fn rejects_invalid_intervals_counts_and_failed_requests() {
        assert!(fetch(0).is_none());
        assert!(parse(b"{", 0).is_none());
        assert!(read(&report("week", 10, vec![row(0), row(6)])).is_none());
        assert!(read(&report("day", 2, vec![row(2)])).is_none());
        assert!(read(&report("month", 35, vec![row(1)])).is_none());
        assert!(read(&report("week", 102, vec![row(0)])).is_none());
        assert!(read(&report("day", 1, vec![])).is_none());
        for (field, invalid) in [
            ("date", json!(FEB + 1)),
            ("recommendations_up", json!(-1)),
            ("recommendations_down", json!(u32::MAX)),
            ("recommendations_down", Value::Null),
        ] {
            let mut bad = row(0);
            bad[field] = invalid;
            assert!(read(&report("day", 1, vec![bad])).is_none());
        }
        let mut data = report("day", 1, vec![row(0)]);
        data["success"] = json!(0);
        assert!(read(&data).is_none());
    }

    #[test]
    #[ignore = "read-only public Steam histogram, no account"]
    fn public_review_history() {
        let rows = fetch(367520).expect("Hollow Knight history");
        assert!(rows.len() > 12);
        assert!(rows.windows(2).all(|w| w[0].end < w[1].start));
        assert!(rows.iter().any(|p| p.up > 0 && p.down > 0));
    }
}
