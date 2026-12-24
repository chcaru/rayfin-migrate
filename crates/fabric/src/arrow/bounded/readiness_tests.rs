use super::*;
use crate::testing::FakeClock;
use std::time::Duration;

#[test]
fn strict_date_time_spends_its_own_allocation_charge() {
    let clock = FakeClock::new();
    let deadline = clock.now() + Duration::from_secs(30);
    let cell = |left| {
        let mut budget = Budget::new(Some((&clock, deadline)));
        budget.charge(ALLOCATION - left, 1).unwrap();
        super::super::time_cell(0, &mut budget)
    };
    assert!(cell(64).is_ok());
    assert!(
        matches!(cell(63), Err(ArrowError::Malformed(text)) if text == "too many inflated or allocated bytes")
    );
}
