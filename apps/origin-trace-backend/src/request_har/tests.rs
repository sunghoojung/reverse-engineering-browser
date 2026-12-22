use super::*;

#[test]
fn monotonic_time_is_an_epoch_offset() {
    assert_eq!(iso_date(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso_date(1_500_123_456_789), "1970-01-01T00:25:00.123Z");
    // 2000-03-01, past a century leap rule.
    assert_eq!(
        iso_date(951_868_800_000_000_000),
        "2000-03-01T00:00:00.000Z"
    );
}
