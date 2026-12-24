use std::time::{SystemTime, UNIX_EPOCH};

use lattice_base::pytext::parse_iso;

pub fn naive_local_now() -> f64 {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let utc_secs = since_epoch.as_secs() as i64;
    let fraction = f64::from(since_epoch.subsec_nanos()) / 1e9;
    naive_local_secs(utc_secs).unwrap_or(utc_secs as f64) + fraction
}

fn naive_local_secs(utc_secs: i64) -> Option<f64> {
    let iso = lattice_graph_store::graph_write::clock::local_iso_for(utc_secs)?;
    parse_iso(Some(&iso))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_lands_within_one_local_offset_of_utc() {
        let now = naive_local_now();
        let utc = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("epoch")
            .as_secs_f64();
        assert!(
            (now - utc).abs() <= 14.0 * 3600.0 + 5.0,
            "naive local now {now} is nowhere near utc {utc}"
        );
        assert!(now > 1_700_000_000.0);
        let local = naive_local_secs(1_785_585_600).expect("unix hosts convert");
        assert_eq!((local - 1_785_585_600.0) % 60.0, 0.0);
        assert!(naive_local_secs(0).is_some());
    }
}
