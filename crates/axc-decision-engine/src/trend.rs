//! Deterministic trend algorithms and timezone-aware period helpers.
//!
//! Time is always supplied by the caller; these helpers never read the system
//! clock. Calendar arithmetic uses `chrono-tz` so that Rust and WASM share the
//! same IANA timezone database.
use crate::protocol::{EngineError, unit_seconds};
use chrono::{
    DateTime, Datelike, Days, FixedOffset, LocalResult, Months, NaiveDate, TimeZone, Timelike, Utc,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const NATURAL_UNITS: [&str; 6] = ["hour", "day", "week", "month", "quarter", "year"];

pub fn trend_from_series(
    algorithm: &str,
    points: &[f64],
    thresholds: &Value,
    min_total: i64,
) -> Result<Value, EngineError> {
    let n = points.len();
    let (value, category, detail) = match algorithm {
        "half" if n >= 2 => {
            let split = n / 2;
            let before: f64 = points[..split].iter().sum();
            let after: f64 = points[split..].iter().sum();
            let value = ratio_change(before, after);
            let category = zero_base_category(before, after, thresholds);
            (
                value,
                category,
                json!({"total": before + after, "before": before, "after": after}),
            )
        }
        "slope" => {
            let total: f64 = points.iter().sum();
            let mean = if n == 0 { 0.0 } else { total / n as f64 };
            let value = if mean == 0.0 {
                0.0
            } else {
                let x_mean = (n - 1) as f64 / 2.0;
                let denominator: f64 = (0..n).map(|i| (i as f64 - x_mean).powi(2)).sum();
                let numerator: f64 = points
                    .iter()
                    .enumerate()
                    .map(|(i, y)| (i as f64 - x_mean) * (*y - mean))
                    .sum();
                if denominator == 0.0 {
                    0.0
                } else {
                    numerator / denominator / mean * 100.0
                }
            };
            (
                Some(round_half_away(value)),
                classify(value, thresholds),
                json!({"total": total, "mean": mean}),
            )
        }
        "streak" => {
            let mut run = 0i64;
            let mut direction = 0i8;
            if n >= 2 {
                // Count backward from the newest point: an earlier direction
                // change must not shorten the streak that ends at the latest point.
                for pair in points.windows(2).rev() {
                    let next = match (pair[1] - pair[0]).partial_cmp(&0.0) {
                        Some(std::cmp::Ordering::Greater) => 1,
                        Some(std::cmp::Ordering::Less) => -1,
                        _ => 0,
                    };
                    if next == 0 || (direction != 0 && next != direction) {
                        break;
                    }
                    direction = next;
                    run += 1;
                }
            }
            let signed = run * i64::from(direction);
            (
                Some(signed as f64),
                classify(signed as f64, thresholds),
                json!({"total": total(points), "run": signed}),
            )
        }
        _ => {
            return Err(EngineError::input(
                "definitionsInvalid",
                format!("invalid trend series algorithm '{algorithm}'"),
            ));
        }
    };
    let insufficient = detail["total"]
        .as_f64()
        .is_some_and(|total| total < min_total as f64);
    if insufficient {
        return Ok(json!({"value": null, "category": "insufficient", "detail": detail}));
    }
    Ok(json!({"value": value, "category": category, "detail": detail}))
}

pub fn trend_from_periods(
    current: f64,
    previous: f64,
    thresholds: &Value,
    min_total: i64,
) -> Result<Value, EngineError> {
    let total = current + previous;
    let detail = json!({"total": total, "current": current, "previous": previous});
    if total < min_total as f64 {
        return Ok(json!({"value": null, "category": "insufficient", "detail": detail}));
    }
    if previous <= 0.0 {
        let category = if current > 0.0 { "up" } else { "flat" };
        return Ok(json!({"value": null, "category": category, "detail": detail}));
    }
    let raw = (current / previous - 1.0) * 100.0;
    Ok(
        json!({"value": round_half_away(raw), "category": classify(raw, thresholds), "detail": detail}),
    )
}

fn total(points: &[f64]) -> f64 {
    points.iter().sum()
}
fn ratio_change(before: f64, after: f64) -> Option<f64> {
    (before > 0.0).then(|| round_half_away((after / before - 1.0) * 100.0))
}
fn zero_base_category(before: f64, after: f64, thresholds: &Value) -> &'static str {
    if before <= 0.0 {
        if after > 0.0 { "up" } else { "flat" }
    } else {
        classify((after / before - 1.0) * 100.0, thresholds)
    }
}
fn classify(value: f64, thresholds: &Value) -> &'static str {
    let rounded = round_half_away(value);
    if rounded > 0.0 && rounded >= thresholds["up"].as_f64().unwrap_or(0.0) {
        "up"
    } else if rounded < 0.0 && rounded <= -thresholds["down"].as_f64().unwrap_or(0.0) {
        "down"
    } else {
        "flat"
    }
}

/// Round to two decimals, with exact half-way cases rounded away from zero.
/// The epsilon only absorbs binary representation error at decimal half ties;
/// it is far below the precision relevant to a two-decimal result.
pub fn round_half_away(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let scaled = value.abs() * 100.0;
    let floor = scaled.floor();
    let fraction = scaled - floor;
    let magnitude = if fraction >= 0.5 - 1e-12 {
        floor + 1.0
    } else {
        floor
    };
    let rounded = magnitude.copysign(value) / 100.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn parse_timezone(timezone: &str) -> Result<chrono_tz::Tz, EngineError> {
    timezone.parse().map_err(|_| {
        EngineError::input("hostInvalid", format!("unknown IANA timezone '{timezone}'"))
    })
}

fn local_boundary(
    tz: chrono_tz::Tz,
    naive: chrono::NaiveDateTime,
) -> Result<DateTime<FixedOffset>, EngineError> {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(t) => Ok(t.fixed_offset()),
        // During a fall-back overlap either wall-clock occurrence is valid.
        // Choosing the first makes the boundary deterministic.
        LocalResult::Ambiguous(a, b) => Ok(if a <= b { a } else { b }.fixed_offset()),
        LocalResult::None => {
            // Find the first real instant after the missing wall-clock time.
            let utc_guess =
                DateTime::<Utc>::from_naive_utc_and_offset(naive - chrono::Duration::days(2), Utc);
            let mut candidate = utc_guess;
            for _ in 0..(6 * 24 * 60) {
                let local = candidate.with_timezone(&tz).naive_local();
                if local >= naive {
                    // Minute scanning is fast for modern zones; refine to the
                    // exact first second for historical sub-minute DST offsets.
                    let mut low = candidate - chrono::Duration::minutes(1);
                    let mut high = candidate;
                    while high - low > chrono::Duration::seconds(1) {
                        let middle = low + (high - low) / 2;
                        if middle.with_timezone(&tz).naive_local() < naive {
                            low = middle;
                        } else {
                            high = middle;
                        }
                    }
                    return Ok(high.with_timezone(&tz).fixed_offset());
                }
                candidate += chrono::Duration::minutes(1);
            }
            Err(EngineError::input(
                "hostInvalid",
                format!("cannot resolve local boundary {naive} in {tz}"),
            ))
        }
    }
}

/// Current natural calendar period, `(start, end]`, in the named timezone.
pub fn current_period(
    t: DateTime<FixedOffset>,
    unit: &str,
    timezone: &str,
) -> Result<(DateTime<FixedOffset>, DateTime<FixedOffset>), EngineError> {
    if !NATURAL_UNITS.contains(&unit) {
        return Err(EngineError::input(
            "definitionsInvalid",
            format!("invalid natural period unit '{unit}'"),
        ));
    }
    let tz = parse_timezone(timezone)?;
    let local = t.with_timezone(&tz);
    let date = local.date_naive();
    let start = if unit == "hour" {
        date.and_hms_opt(local.hour(), 0, 0).unwrap()
    } else if unit == "day" {
        date.and_hms_opt(0, 0, 0).unwrap()
    } else if unit == "week" {
        let monday = date - chrono::Duration::days(date.weekday().num_days_from_monday() as i64);
        monday.and_hms_opt(0, 0, 0).unwrap()
    } else if unit == "month" {
        NaiveDate::from_ymd_opt(date.year(), date.month(), 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
    } else if unit == "quarter" {
        NaiveDate::from_ymd_opt(date.year(), ((date.month() - 1) / 3) * 3 + 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
    } else {
        NaiveDate::from_ymd_opt(date.year(), 1, 1)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
    };
    let start_naive = start;
    let start = local_boundary(tz, start_naive)?;
    let end = if unit == "hour" {
        // An hour period is elapsed time even when the local clock falls back.
        start + chrono::Duration::hours(1)
    } else {
        let naive_end = if unit == "day" {
            shift_local_days(start_naive, 1)?
        } else if unit == "week" {
            shift_local_days(start_naive, 7)?
        } else {
            let months = if unit == "quarter" {
                3
            } else if unit == "year" {
                12
            } else {
                1
            };
            shift_months(start.with_timezone(&tz).naive_local(), months)?
        };
        local_boundary(tz, naive_end)?
    };
    Ok((start, end))
}

/// Previous natural calendar period in the named timezone.
pub fn previous_period(
    t: DateTime<FixedOffset>,
    unit: &str,
    timezone: &str,
) -> Result<(DateTime<FixedOffset>, DateTime<FixedOffset>), EngineError> {
    let (current_start, _) = current_period(t, unit, timezone)?;
    let tz = parse_timezone(timezone)?;
    let current_local = current_start.with_timezone(&tz);
    let start = if unit == "hour" {
        current_local.naive_local() - chrono::Duration::hours(1)
    } else {
        // Calendar boundaries are midnight even when the current boundary was
        // normalized from a nonexistent local midnight to its first real instant.
        let midnight = current_local.date_naive().and_hms_opt(0, 0, 0).unwrap();
        if unit == "day" {
            shift_local_days(midnight, -1)?
        } else if unit == "week" {
            shift_local_days(midnight, -7)?
        } else if unit == "month" {
            shift_months(midnight, -1)?
        } else if unit == "quarter" {
            shift_months(midnight, -3)?
        } else {
            shift_months(midnight, -12)?
        }
    };
    Ok((local_boundary(tz, start)?, current_start))
}

fn shift_local_days(
    t: chrono::NaiveDateTime,
    days: i64,
) -> Result<chrono::NaiveDateTime, EngineError> {
    let shifted = if days >= 0 {
        t.checked_add_days(Days::new(days as u64))
    } else {
        t.checked_sub_days(Days::new(days.unsigned_abs()))
    };
    shifted.ok_or_else(|| EngineError::input("definitionsInvalid", "calendar day overflow"))
}
fn shift_months(
    t: chrono::NaiveDateTime,
    months: i32,
) -> Result<chrono::NaiveDateTime, EngineError> {
    let end_of_month = if months > 0 {
        t.date()
            .and_time(t.time())
            .checked_add_months(Months::new(months as u32))
    } else {
        // checked_sub_months also clamps to the target month's last day.
        t.date()
            .and_time(t.time())
            .checked_sub_months(Months::new(months.unsigned_abs()))
    };
    end_of_month.ok_or_else(|| EngineError::input("definitionsInvalid", "calendar month overflow"))
}

/// Subtract a duration. Seconds through weeks are fixed-length; calendar units
/// clamp to the last day of the target month, preserving local wall time.
pub fn subtract_duration(
    t: DateTime<FixedOffset>,
    count: i64,
    unit: &str,
    timezone: &str,
) -> Result<DateTime<FixedOffset>, EngineError> {
    let count = count
        .checked_neg()
        .ok_or_else(|| EngineError::input("definitionsInvalid", "duration overflow"))?;
    add_duration(t, count, unit, timezone)
}

pub fn add_duration(
    t: DateTime<FixedOffset>,
    count: i64,
    unit: &str,
    timezone: &str,
) -> Result<DateTime<FixedOffset>, EngineError> {
    let seconds_per_unit = unit_seconds(unit).ok_or_else(|| {
        EngineError::input("definitionsInvalid", format!("unknown time unit '{unit}'"))
    })?;
    let tz = parse_timezone(timezone)?;
    let local = t.with_timezone(&tz);
    if matches!(unit, "month" | "quarter" | "year") {
        let factor = if unit == "month" {
            1
        } else if unit == "quarter" {
            3
        } else {
            12
        };
        let months = count.checked_mul(factor).ok_or_else(|| {
            EngineError::input("definitionsInvalid", "calendar duration overflow")
        })?;
        let amount = i32::try_from(months)
            .map_err(|_| EngineError::input("definitionsInvalid", "calendar duration overflow"))?;
        return local_boundary(tz, shift_months(local.naive_local(), amount)?);
    }
    let seconds = seconds_per_unit * count as f64;
    if !seconds.is_finite() || seconds.abs() > i64::MAX as f64 {
        return Err(EngineError::input(
            "definitionsInvalid",
            "duration overflow",
        ));
    }
    // Fixed units are elapsed time, not wall-clock time (including across DST).
    let millis = (seconds * 1000.0).round() as i64;
    t.checked_add_signed(chrono::Duration::milliseconds(millis))
        .map(|t| t.fixed_offset())
        .ok_or_else(|| EngineError::input("definitionsInvalid", "duration overflow"))
}

/// Duration in fixed seconds, used by validation and max-lag estimates only.
pub fn fixed_duration_seconds(count: i64, unit: &str) -> Result<f64, EngineError> {
    unit_seconds(unit).map(|u| u * count as f64).ok_or_else(|| {
        EngineError::input("definitionsInvalid", format!("unknown time unit '{unit}'"))
    })
}

/// Rolling window `(t - duration, t]` as fixed instants.
pub fn rolling_window(
    t: DateTime<FixedOffset>,
    count: i64,
    unit: &str,
    timezone: &str,
) -> Result<(DateTime<FixedOffset>, DateTime<FixedOffset>), EngineError> {
    Ok((subtract_duration(t, count, unit, timezone)?, t))
}

/// Deduplicated, sorted known leaf names (useful for dependency analysis).
pub fn sorted_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    names
        .into_iter()
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod rounding_tests {
    use super::*;

    #[test]
    fn rounding_is_half_away_from_zero_and_normalizes_zero() {
        assert_eq!(round_half_away(12.345), 12.35);
        assert_eq!(round_half_away(-12.345), -12.35);
        assert_eq!(round_half_away(0.004), 0.0);
        assert_eq!(round_half_away(-0.004), 0.0);
        assert_eq!(round_half_away(1.005), 1.01);
    }
}
#[cfg(test)]
mod tests;
