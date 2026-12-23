use super::*;
fn time(value: &str) -> DateTime<FixedOffset> {
    DateTime::parse_from_rfc3339(value).unwrap()
}

#[test]
fn algorithms_and_rounding_follow_protocol() {
    let thresholds = json!({"up": 10.0, "down": 10.0});
    assert_eq!(round_half_away(12.345), 12.35);
    assert_eq!(round_half_away(-12.345), -12.35);
    let half = trend_from_series("half", &[1.0, 2.0, 3.0, 6.0], &thresholds, 0).unwrap();
    assert_eq!(half["value"], 200.0);
    assert_eq!(half["detail"]["before"], 3.0);
    let streak = trend_from_series("streak", &[1.0, 2.0, 3.0, 4.0], &thresholds, 0).unwrap();
    assert_eq!(streak["value"], 3.0);
    assert_eq!(streak["detail"]["run"], 3);
    let reversed_tail = trend_from_series(
        "streak",
        &[1.0, 2.0, 3.0, 2.0, 1.0],
        &json!({"up": 10, "down": 2}),
        0,
    )
    .unwrap();
    assert_eq!(reversed_tail["value"], -2.0);
    assert_eq!(reversed_tail["detail"]["run"], -2);
    assert_eq!(reversed_tail["category"], "down");
    assert_eq!(
        trend_from_series(
            "streak",
            &[4.0, 3.0, 2.0, 1.0],
            &json!({"up": 10, "down": 3}),
            0
        )
        .unwrap()["category"],
        "down"
    );
    assert_eq!(
        trend_from_series("slope", &[0.0; 4], &thresholds, 0).unwrap()["value"],
        0.0
    );
    assert_eq!(
        trend_from_periods(1.0, 0.0, &thresholds, 0).unwrap()["category"],
        "up"
    );
    assert_eq!(
        trend_from_periods(0.0, 0.0, &thresholds, 0).unwrap()["category"],
        "flat"
    );
    assert_eq!(
        trend_from_periods(1.0, 1.0, &thresholds, 3).unwrap()["category"],
        "insufficient"
    );
}

#[test]
fn natural_periods_cross_months_and_dst() {
    let (start, end) =
        previous_period(time("2024-03-01T12:00:00+08:00"), "month", "Asia/Shanghai").unwrap();
    assert_eq!(start, time("2024-02-01T00:00:00+08:00"));
    assert_eq!(end, time("2024-03-01T00:00:00+08:00"));
    let (start, end) = current_period(
        time("2024-03-11T12:00:00-04:00"),
        "week",
        "America/New_York",
    )
    .unwrap();
    assert_eq!(start, time("2024-03-11T00:00:00-04:00"));
    assert_eq!(end, time("2024-03-18T00:00:00-04:00"));
    // Nonexistent local midnight shifts to the first real instant (01:00).
    let (start, _) = current_period(
        time("2018-11-04T12:00:00-02:00"),
        "day",
        "America/Sao_Paulo",
    )
    .unwrap();
    assert_eq!(start, time("2018-11-04T01:00:00-02:00"));
}

#[test]
fn rolling_calendar_units_clamp_and_fixed_units_do_not_shift_dst() {
    assert_eq!(
        subtract_duration(
            time("2024-03-31T12:00:00+02:00"),
            1,
            "month",
            "Europe/Berlin"
        )
        .unwrap()
        .to_rfc3339(),
        "2024-02-29T12:00:00+01:00"
    );
    assert_eq!(
        subtract_duration(
            time("2024-03-11T12:00:00-04:00"),
            1,
            "day",
            "America/New_York"
        )
        .unwrap()
        .to_rfc3339(),
        "2024-03-10T12:00:00-04:00"
    );
}
#[test]
fn calendar_and_rolling_error_edges() {
    let offset = chrono::FixedOffset::east_opt(0).unwrap();
    let min = offset.from_utc_datetime(&chrono::NaiveDate::MIN.and_hms_opt(0, 0, 0).unwrap());
    let max = offset.from_utc_datetime(&chrono::NaiveDate::MAX.and_hms_opt(23, 59, 59).unwrap());
    assert!(previous_period(min, "day", "UTC").is_err());
    assert!(current_period(max, "day", "UTC").is_err());
    assert!(current_period(max, "week", "UTC").is_err());
    assert!(current_period(max, "month", "UTC").is_err());
    assert!(rolling_window(min, 1, "bad", "UTC").is_err());
    assert!(add_duration(max, i64::MAX, "month", "UTC").is_err());
}
