use lattice_harness_api::contract::{Contract, Mismatch, Version};

const SAMPLE: Contract = Contract {
    name: "sample",
    oldest: Version::new(2, 1),
    current: Version::new(4, 3),
};

#[test]
fn every_version_from_the_oldest_to_a_newer_minor_is_accepted() {
    for (found, agreed) in [
        ((2, 1), (2, 1)),
        ((3, 9), (3, 9)),
        ((4, 0), (4, 0)),
        ((4, 3), (4, 3)),
        ((4, 8), (4, 3)),
    ] {
        assert_eq!(
            SAMPLE.agree(Version::new(found.0, found.1)),
            Ok(Version::new(agreed.0, agreed.1))
        );
    }
}

#[test]
fn a_newer_major_and_anything_below_the_oldest_are_refused_with_what_to_do() {
    let newer = SAMPLE.agree(Version::new(5, 0)).unwrap_err().to_string();
    assert_eq!(
        newer,
        "sample 5.0 is newer than this build understands (4.3); update Lattice AI"
    );
    for old in [Version::new(2, 0), Version::new(0, 0)] {
        assert!(matches!(SAMPLE.agree(old), Err(Mismatch::TooOld { .. })));
    }
}
