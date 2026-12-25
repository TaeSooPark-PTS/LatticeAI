//! What holds for every pair of instants, of the same boot or not.

use super::*;

fn any_instant() -> BootMs {
    BootMs::new(kani::any(), kani::any())
}

#[kani::proof]
#[kani::unwind(17)]
fn a_deadline_ends_at_its_boot_and_at_its_time() {
    let (now, deadline) = (any_instant(), any_instant());
    let same = now.boot_id == deadline.boot_id;
    assert_eq!(now.is_before(deadline), same && now.ms < deadline.ms);
    assert!(!(now.is_before(deadline) && deadline.is_before(now)));
    match deadline.since(now) {
        Some(left) => assert!(same && now.ms + left == deadline.ms),
        None => assert!(!same || deadline.ms < now.ms),
    }
}

#[kani::proof]
#[kani::unwind(17)]
fn a_permit_never_outlives_its_time_or_its_lease() {
    let (now, lease_end, later) = (any_instant(), any_instant(), any_instant());
    let ttl: u64 = kani::any();
    kani::assume(now.is_before(lease_end));
    let deadline = now.plus(ttl).min_same_boot(lease_end);
    if later.is_before(deadline) {
        assert!(later.is_before(lease_end));
        assert!(later.ms < now.ms || later.ms - now.ms < ttl);
    }
    kani::cover!(later.is_before(deadline) && now.is_before(later));
}
