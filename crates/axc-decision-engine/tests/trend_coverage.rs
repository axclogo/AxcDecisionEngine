//! Focused trend regression coverage: algorithms, calendar arithmetic, errors,
//! non-finite inputs, and timezone transition boundaries.

use axc_decision_engine::{
    add_duration, current_period, fixed_duration_seconds, previous_period, rolling_window,
    round_half_away, sorted_names, subtract_duration, trend_from_periods, trend_from_series,
};
use chrono::{DateTime, FixedOffset, NaiveDate, TimeZone, Utc};
use serde_json::{Value, json};
use std::fs;

fn time(value: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(value).unwrap()
}

fn thresholds() -> Value {
    json!({"up": 10.0, "down": 10.0})
}

fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            format!(
                "{{{}}}",
                entries
                    .into_iter()
                    .map(|(key, value)| {
                        format!(
                            "{}:{}",
                            serde_json::to_string(key).unwrap(),
                            canonical(value)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            )
        }
        Value::Array(values) => format!(
            "[{}]",
            values.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        Value::Number(number) => {
            if let Some(value) = number.as_f64() {
                if value == 0.0 {
                    return "0".to_owned();
                }
                if value.fract() == 0.0 && value.abs() < 1e21 {
                    return format!("{value:.0}");
                }
            }
            number.to_string()
        }
        _ => serde_json::to_string(value).unwrap(),
    }
}

fn assert_error<T: std::fmt::Debug>(
    result: Result<T, axc_decision_engine::EngineError>,
    code: &str,
    detail: &str,
) {
    let error = result.expect_err("expected EngineError");
    assert_eq!(error.kind, "engineInput");
    assert_eq!(error.code, code);
    assert_eq!(error.detail, detail);
}

#[test]
fn shared_trend_fixtures_match_exactly() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/trend.json");
    let cases: Vec<Value> = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(cases.len(), 18);
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let args = &case["args"];
        let actual = match case["fn"].as_str().unwrap() {
            "series" => trend_from_series(
                args["algorithm"].as_str().unwrap(),
                &args["points"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|point| point.as_f64().unwrap())
                    .collect::<Vec<_>>(),
                &args["thresholds"],
                args["minTotal"].as_i64().unwrap(),
            )
            .unwrap(),
            "periods" => trend_from_periods(
                args["current"].as_f64().unwrap(),
                args["previous"].as_f64().unwrap(),
                &args["thresholds"],
                args["minTotal"].as_i64().unwrap(),
            )
            .unwrap(),
            other => panic!("unknown fixture function {other}"),
        };
        assert_eq!(
            canonical(&actual),
            canonical(&case["expect"]),
            "fixture {name}"
        );
    }
}

#[test]
fn series_rejects_unknown_algorithms_and_half_requires_two_points() {
    for algorithm in ["", "unknown", "HALF"] {
        assert_error(
            trend_from_series(algorithm, &[1.0, 2.0], &thresholds(), 0),
            "definitionsInvalid",
            &format!("invalid trend series algorithm '{algorithm}'"),
        );
    }
    for points in [&[][..], &[5.0][..]] {
        assert_error(
            trend_from_series("half", points, &thresholds(), 0),
            "definitionsInvalid",
            "invalid trend series algorithm 'half'",
        );
    }
}

#[test]
fn slope_handles_empty_singleton_zero_mean_and_positive_negative_flat_series() {
    let t = thresholds();
    let empty = trend_from_series("slope", &[], &t, 0).unwrap();
    assert_eq!(
        canonical(&empty),
        canonical(&json!({"value": 0, "category": "flat", "detail": {"total": 0, "mean": 0}}))
    );
    let singleton = trend_from_series("slope", &[2.0], &t, 0).unwrap();
    assert_eq!(singleton["value"], 0.0);
    assert_eq!(singleton["detail"], json!({"total": 2.0, "mean": 2.0}));

    // A non-zero singleton mean has a zero denominator.
    let linear = trend_from_series("slope", &[1.0, 2.0, 3.0], &t, 0).unwrap();
    assert_eq!(linear["value"], 50.0);
    assert_eq!(linear["category"], "up");
    let falling = trend_from_series("slope", &[3.0, 2.0, 1.0], &t, 0).unwrap();
    assert_eq!(falling["value"], -50.0);
    assert_eq!(falling["category"], "down");
    let flat = trend_from_series("slope", &[2.0, 2.0, 2.0], &t, 0).unwrap();
    assert_eq!(flat["value"], 0.0);
    assert_eq!(flat["category"], "flat");
    let zero_mean = trend_from_series("slope", &[-2.0, -1.0, 1.0, 2.0], &t, 0).unwrap();
    assert_eq!(zero_mean["value"], 0.0);
    assert_eq!(zero_mean["detail"]["mean"], 0.0);
    let insufficient = trend_from_series("slope", &[1.0, 2.0, 3.0], &t, 7).unwrap();
    assert_eq!(insufficient["value"], Value::Null);
    assert_eq!(insufficient["category"], "insufficient");
    assert_eq!(insufficient["detail"], linear["detail"]);
}

#[test]
fn streak_handles_short_flat_nan_direction_changes_and_threshold_defaults() {
    let t = json!({"up": 1, "down": 1});
    for points in [&[][..], &[3.0][..], &[3.0, 3.0][..]] {
        let result = trend_from_series("streak", points, &t, 0).unwrap();
        assert_eq!(result["value"], 0.0);
        assert_eq!(result["category"], "flat");
    }
    assert_eq!(
        trend_from_series("streak", &[1.0, 2.0], &t, 4).unwrap()["category"],
        "insufficient"
    );
    assert_eq!(
        trend_from_series("streak", &[1.0, 2.0], &json!({}), 0).unwrap()["value"],
        1.0
    );
    assert_eq!(
        trend_from_series("streak", &[2.0, 1.0], &json!({}), 0).unwrap()["value"],
        -1.0
    );

    // NaN comparisons have no ordering and stop the run.
    let nan = trend_from_series("streak", &[1.0, 2.0, f64::NAN, 3.0], &t, 0).unwrap();
    assert_eq!(nan["value"], 0.0);
    assert_eq!(nan["category"], "flat");
    // Equal points also stop the newest run.
    assert_eq!(
        trend_from_series("streak", &[1.0, 2.0, 2.0, 1.0], &t, 0).unwrap()["value"],
        -1.0
    );
}

#[test]
fn half_covers_zero_negative_bases_missing_thresholds_and_rounding() {
    let t = thresholds();
    let zero_up = trend_from_series("half", &[0.0, -1.0, 2.0, 3.0], &t, 0).unwrap();
    assert_eq!(zero_up["value"], Value::Null);
    assert_eq!(zero_up["category"], "up");
    let zero_flat = trend_from_series("half", &[0.0, -2.0, -1.0, -3.0], &t, -100).unwrap();
    assert_eq!(zero_flat["category"], "flat");
    let negative = trend_from_series("half", &[-4.0, -2.0, -1.0, -1.0], &t, -100).unwrap();
    assert_eq!(negative["value"], Value::Null);
    assert_eq!(negative["category"], "flat");
    let rounded = trend_from_series("half", &[100.0, 100.0, 112.345, 112.345], &t, 0).unwrap();
    assert_eq!(rounded["value"], 12.35);
    let missing = trend_from_series("half", &[1.0, 1.0, 2.0, 2.0], &json!({}), 0).unwrap();
    assert_eq!(missing["category"], "up");
    let insufficient = trend_from_series("half", &[1.0, 1.0, 2.0, 2.0], &t, 7).unwrap();
    assert_eq!(insufficient["value"], Value::Null);
    assert_eq!(insufficient["category"], "insufficient");
}

#[test]
fn periods_cover_negative_previous_rounding_thresholds_and_insufficient() {
    let t = thresholds();
    let zero_up = trend_from_periods(5.0, 0.0, &t, 0).unwrap();
    assert_eq!(zero_up["value"], Value::Null);
    assert_eq!(zero_up["category"], "up");
    let negative_flat = trend_from_periods(-5.0, -1.0, &t, -100).unwrap();
    assert_eq!(negative_flat["value"], Value::Null);
    assert_eq!(negative_flat["category"], "flat");
    assert_eq!(
        trend_from_periods(0.0, 0.0, &t, 1).unwrap()["category"],
        "insufficient"
    );
    assert_eq!(
        trend_from_periods(110.0, 100.0, &t, 0).unwrap()["value"],
        10.0
    );
    assert_eq!(
        trend_from_periods(90.0, 100.0, &t, 0).unwrap()["value"],
        -10.0
    );
    assert_eq!(
        trend_from_periods(100.0, 100.0, &t, 0).unwrap()["category"],
        "flat"
    );
    assert_eq!(
        trend_from_periods(101.0, 100.0, &json!({}), 0).unwrap()["category"],
        "up"
    );
    assert_eq!(
        trend_from_periods(99.0, 100.0, &json!({}), 0).unwrap()["category"],
        "down"
    );
    assert_eq!(
        trend_from_periods(87.655, 100.0, &t, 0).unwrap()["value"],
        -12.35
    );
}

#[test]
fn non_finite_series_and_period_results_serialize_as_json_null() {
    let t = thresholds();
    let slope = trend_from_series("slope", &[1.0, f64::NAN], &t, 0).unwrap();
    assert_eq!(slope["value"], Value::Null);
    assert_eq!(slope["category"], "flat");
    assert_eq!(slope["detail"]["total"], Value::Null);
    assert_eq!(slope["detail"]["mean"], Value::Null);

    let half = trend_from_series("half", &[1.0, 1.0, 1.0, f64::INFINITY], &t, 0).unwrap();
    assert_eq!(half["value"], Value::Null);
    assert_eq!(half["category"], "up");
    assert_eq!(half["detail"]["total"], Value::Null);
    assert_eq!(half["detail"]["after"], Value::Null);

    let streak = trend_from_series("streak", &[1.0, f64::NAN], &t, 0).unwrap();
    assert_eq!(streak["value"], 0.0);
    assert_eq!(streak["detail"]["total"], Value::Null);

    let periods = trend_from_periods(f64::INFINITY, 1.0, &t, 0).unwrap();
    assert_eq!(periods["value"], Value::Null);
    assert_eq!(periods["category"], "up");
    assert_eq!(periods["detail"]["total"], Value::Null);
}

#[test]
fn rounding_handles_ties_epsilon_negative_zero_and_non_finite_values() {
    for (input, expected) in [
        (12.345, 12.35),
        (-12.345, -12.35),
        (12.344, 12.34),
        (-12.344, -12.34),
        (0.004, 0.0),
        (-0.004, 0.0),
        (0.005, 0.01),
        (-0.005, -0.01),
        (1.234999999999, 1.23),
        (-1.234999999999, -1.23),
    ] {
        assert_eq!(round_half_away(input), expected, "input {input}");
    }
    assert!(round_half_away(-0.0).is_sign_positive());
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let rounded = round_half_away(value);
        if value.is_nan() {
            assert!(rounded.is_nan());
        } else {
            assert_eq!(rounded, value);
        }
    }
}

#[test]
fn all_natural_periods_have_expected_utc_boundaries_and_previous_ranges() {
    let t = time("2024-05-15T12:34:56+00:00");
    let cases = [
        (
            "hour",
            "2024-05-15T12:00:00+00:00",
            "2024-05-15T13:00:00+00:00",
            "2024-05-15T11:00:00+00:00",
        ),
        (
            "day",
            "2024-05-15T00:00:00+00:00",
            "2024-05-16T00:00:00+00:00",
            "2024-05-14T00:00:00+00:00",
        ),
        (
            "week",
            "2024-05-13T00:00:00+00:00",
            "2024-05-20T00:00:00+00:00",
            "2024-05-06T00:00:00+00:00",
        ),
        (
            "month",
            "2024-05-01T00:00:00+00:00",
            "2024-06-01T00:00:00+00:00",
            "2024-04-01T00:00:00+00:00",
        ),
        (
            "quarter",
            "2024-04-01T00:00:00+00:00",
            "2024-07-01T00:00:00+00:00",
            "2024-01-01T00:00:00+00:00",
        ),
    ];
    for (unit, start, end, previous_start) in cases {
        assert_eq!(
            current_period(t, unit, "UTC").unwrap(),
            (time(start), time(end)),
            "{unit}"
        );
        assert_eq!(
            previous_period(t, unit, "UTC").unwrap(),
            (time(previous_start), time(start)),
            "previous {unit}"
        );
    }
    let year = current_period(t, "year", "UTC").unwrap();
    assert_eq!(year.0, time("2024-01-01T00:00:00+00:00"));
    assert_eq!(
        previous_period(t, "year", "UTC").unwrap(),
        (time("2023-01-01T00:00:00+00:00"), year.0)
    );
}

#[test]
fn invalid_period_units_and_timezones_return_protocol_errors() {
    let t = time("2024-01-01T00:00:00+00:00");
    assert_error(
        current_period(t, "fortnight", "UTC"),
        "definitionsInvalid",
        "invalid natural period unit 'fortnight'",
    );
    assert_error(
        current_period(t, "", "UTC"),
        "definitionsInvalid",
        "invalid natural period unit ''",
    );
    for unit in ["day", "year"] {
        assert_error(
            current_period(t, unit, "Not/A_Zone"),
            "hostInvalid",
            "unknown IANA timezone 'Not/A_Zone'",
        );
        assert_error(
            previous_period(t, unit, "Not/A_Zone"),
            "hostInvalid",
            "unknown IANA timezone 'Not/A_Zone'",
        );
    }
}

#[test]
fn historical_missing_midnight_refines_to_first_real_second_and_overlap_uses_first() {
    // Monrovia jumped from -00:44:30 to UTC at local midnight. Minute scanning
    // finds 00:44 UTC and binary refinement restores the missing 30 seconds.
    let (start, end) =
        current_period(time("1972-01-07T12:00:00+00:00"), "day", "Africa/Monrovia").unwrap();
    assert_eq!(start, time("1972-01-07T00:44:30+00:00"));
    assert_eq!(end, time("1972-01-08T00:00:00+00:00"));

    // Havana repeats midnight during its fall-back transition; the earlier
    // offset is selected deterministically.
    let (start, _) =
        current_period(time("2024-11-03T12:00:00-05:00"), "day", "America/Havana").unwrap();
    assert_eq!(start, time("2024-11-03T00:00:00-04:00"));
}

#[test]
fn calendar_arithmetic_clamps_month_ends_and_preserves_wall_time() {
    let t = time("2024-03-31T12:34:56+02:00");
    assert_eq!(
        subtract_duration(t, 1, "month", "Europe/Berlin").unwrap(),
        time("2024-02-29T12:34:56+01:00")
    );
    assert_eq!(
        add_duration(time("2024-01-31T12:34:56+00:00"), 1, "month", "UTC").unwrap(),
        time("2024-02-29T12:34:56+00:00")
    );
    assert_eq!(
        add_duration(time("2023-01-31T12:34:56+00:00"), 1, "quarter", "UTC").unwrap(),
        time("2023-04-30T12:34:56+00:00")
    );
    assert_eq!(
        add_duration(time("2024-02-29T12:34:56+00:00"), 1, "year", "UTC").unwrap(),
        time("2025-02-28T12:34:56+00:00")
    );
    assert_eq!(
        subtract_duration(time("2024-03-31T12:34:56+00:00"), 1, "quarter", "UTC").unwrap(),
        time("2023-12-31T12:34:56+00:00")
    );
    assert_eq!(
        subtract_duration(time("2024-02-29T12:34:56+00:00"), 1, "year", "UTC").unwrap(),
        time("2023-02-28T12:34:56+00:00")
    );
}

#[test]
fn fixed_duration_units_are_elapsed_time_even_across_dst() {
    let t = time("2024-03-10T01:30:00-05:00");
    assert_eq!(
        add_duration(t, 1, "hour", "America/New_York").unwrap(),
        time("2024-03-10T03:30:00-04:00")
    );
    assert_eq!(
        add_duration(t, 1, "day", "America/New_York").unwrap(),
        time("2024-03-11T01:30:00-05:00")
    );
    assert_eq!(
        subtract_duration(t, 1, "day", "America/New_York").unwrap(),
        time("2024-03-09T01:30:00-05:00")
    );
    // The elapsed-time result retains the caller's fixed offset representation.
    let elapsed = add_duration(t, 1, "day", "America/New_York").unwrap();
    assert_eq!(elapsed, time("2024-03-11T01:30:00-05:00"));
    assert_eq!(
        elapsed.naive_utc(),
        time("2024-03-11T06:30:00+00:00").naive_utc()
    );
    for (count, unit, seconds) in [
        (2, "second", 2.0),
        (2, "minute", 120.0),
        (2, "hour", 7200.0),
        (2, "day", 172800.0),
        (2, "week", 1209600.0),
        (1, "month", 2592000.0),
        (1, "quarter", 7776000.0),
        (1, "year", 31536000.0),
    ] {
        assert_eq!(
            fixed_duration_seconds(count, unit).unwrap(),
            seconds,
            "{unit}"
        );
    }
}

#[test]
fn rolling_windows_cover_fixed_and_calendar_units() {
    let t = time("2024-03-31T12:00:00+02:00");
    assert_eq!(
        rolling_window(t, 2, "hour", "Europe/Berlin").unwrap(),
        (time("2024-03-31T10:00:00+02:00"), t)
    );
    assert_eq!(
        rolling_window(t, 1, "month", "Europe/Berlin").unwrap(),
        (time("2024-02-29T12:00:00+01:00"), t)
    );
    assert_eq!(rolling_window(t, 0, "day", "UTC").unwrap(), (t, t));
}

#[test]
fn duration_and_period_overflows_and_unknown_units_return_errors() {
    assert_error(
        subtract_duration(time("2024-01-01T00:00:00+00:00"), i64::MIN, "second", "UTC"),
        "definitionsInvalid",
        "duration overflow",
    );
    assert_error(
        add_duration(
            time("2024-01-01T00:00:00+00:00"),
            i64::MAX,
            "fortnight",
            "UTC",
        ),
        "definitionsInvalid",
        "unknown time unit 'fortnight'",
    );
    assert_error(
        fixed_duration_seconds(1, "fortnight"),
        "definitionsInvalid",
        "unknown time unit 'fortnight'",
    );
    assert_error(
        add_duration(
            time("2024-01-01T00:00:00+00:00"),
            i64::MAX,
            "quarter",
            "UTC",
        ),
        "definitionsInvalid",
        "calendar duration overflow",
    );
    assert_error(
        add_duration(time("2024-01-01T00:00:00+00:00"), i64::MAX, "second", "UTC"),
        "definitionsInvalid",
        "duration overflow",
    );
    assert_error(
        add_duration(time("2024-01-01T00:00:00+00:00"), i64::MAX, "day", "UTC"),
        "definitionsInvalid",
        "duration overflow",
    );
    assert_error(
        add_duration(time("2024-01-01T00:00:00+00:00"), 1, "day", "Invalid/Zone"),
        "hostInvalid",
        "unknown IANA timezone 'Invalid/Zone'",
    );

    // Exercise chrono's checked_add_signed failure, not just the large-count guard.
    let max = DateTime::<Utc>::MAX_UTC.naive_utc();
    let max = FixedOffset::east_opt(0).unwrap().from_utc_datetime(&max);
    assert_error(
        add_duration(max, 1, "second", "UTC"),
        "definitionsInvalid",
        "duration overflow",
    );

    // Calendar month arithmetic also has an independently checked overflow.
    assert_error(
        add_duration(max, 1, "month", "UTC"),
        "definitionsInvalid",
        "calendar month overflow",
    );
}

#[test]
fn previous_period_at_minimum_date_reports_calendar_overflow() {
    let min_date = NaiveDate::MIN;
    let min = min_date.and_hms_opt(0, 0, 0).unwrap();
    let min = FixedOffset::east_opt(0).unwrap().from_utc_datetime(&min);
    for (unit, message) in [
        ("day", "calendar day overflow"),
        ("month", "calendar month overflow"),
        ("year", "calendar month overflow"),
    ] {
        assert_error(
            previous_period(min, unit, "UTC"),
            "definitionsInvalid",
            message,
        );
    }
    // Positive day shifting at the lower bound is valid.
    let (_, end) = current_period(min, "day", "UTC").unwrap();
    assert_eq!(end.date_naive(), min_date.succ_opt().unwrap());
}

#[test]
fn sorted_names_deduplicates_and_uses_lexicographic_unicode_order() {
    assert_eq!(sorted_names(Vec::<&str>::new()), Vec::<String>::new());
    assert_eq!(
        sorted_names(["z", "a", "z", "é", "A", "a"]),
        vec!["A", "a", "z", "é"]
    );
    assert_eq!(sorted_names(["b", "a"].into_iter()), vec!["a", "b"]);
}
