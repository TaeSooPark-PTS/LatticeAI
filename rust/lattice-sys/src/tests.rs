use super::*;
use std::time::Duration;

#[test]
fn detect_reports_the_running_machine() {
    let profile = detect();
    assert_eq!(profile.version, PROFILE_VERSION);
    assert!(profile.fingerprint.starts_with("sha256:"));
    assert_eq!(profile.fingerprint.len(), 7 + 64);
    assert_eq!(profile.os.arch, std::env::consts::ARCH);
    assert!(profile.cpu.logical >= 1);
    assert!(profile.cpu.physical() >= 1);
    if cfg!(any(target_os = "macos", target_os = "linux", windows)) {
        assert!(profile.memory.total > 0);
        let available = profile.memory.available.unwrap_or(0);
        assert!(available > 0 && available <= profile.memory.total);
    }
}

#[test]
fn fingerprint_is_stable_and_sensitive_to_identity_fields() {
    let os = OsInfo {
        family: "macos".into(),
        version: "27.2".into(),
        arch: "aarch64".into(),
    };
    let base = fingerprint(&os, "Apple M5", 32 << 30, &[], "");
    assert_eq!(base, fingerprint(&os, "Apple M5", 32 << 30, &[], ""));
    let patch = OsInfo {
        version: "27.3.1".into(),
        ..os.clone()
    };
    assert_eq!(base, fingerprint(&patch, "Apple M5", 32 << 30, &[], ""));
    let major = OsInfo {
        version: "28.0".into(),
        ..os.clone()
    };
    assert_ne!(base, fingerprint(&major, "Apple M5", 32 << 30, &[], ""));
    assert_ne!(base, fingerprint(&os, "Apple M5", 16 << 30, &[], ""));
    assert_ne!(base, fingerprint(&os, "Apple M5 Pro", 32 << 30, &[], ""));
    assert_ne!(base, fingerprint(&os, "Apple M5", 32 << 30, &[], "disk0"));
    let gpu = GpuDevice {
        name: "RTX".into(),
        unified: false,
        dedicated_bytes: Some(8 << 30),
    };
    assert_ne!(base, fingerprint(&os, "Apple M5", 32 << 30, &[gpu], ""));
}

#[test]
fn detection_is_deterministic_for_identity() {
    assert_eq!(detect().fingerprint, detect().fingerprint);
}

#[test]
fn profile_round_trips_through_json() {
    let profile = detect();
    let text = serde_json::to_string(&profile).unwrap();
    let back: HardwareProfile = serde_json::from_str(&text).unwrap();
    assert_eq!(profile.fingerprint, back.fingerprint);
    assert_eq!(profile.memory.total, back.memory.total);
}

#[test]
fn budget_ceiling_honours_the_container_limit() {
    let facts = MemoryFacts {
        total: 32 << 30,
        container_limit: Some(4 << 30),
        ..MemoryFacts::default()
    };
    assert_eq!(facts.budget_ceiling(), 4 << 30);
    let unlimited = MemoryFacts {
        total: 32 << 30,
        container_limit: None,
        ..MemoryFacts::default()
    };
    assert_eq!(unlimited.budget_ceiling(), 32 << 30);
}

#[test]
fn triad_reports_a_positive_bandwidth() {
    let measurement = measure_cpu_triad(1 << 20, Duration::from_millis(20), 2);
    assert!(measurement.gbps > 0.0);
    assert!(measurement.passes >= 2);
    assert_eq!(measurement.threads, 2);
}

#[test]
fn meminfo_parser_reads_total_available_and_zswap() {
    let info = parse::meminfo(
        "MemTotal:       16318412 kB\nMemFree:  100 kB\nMemAvailable:   8000000 kB\nZswap: 2048 kB\nbogus line\n",
    );
    assert_eq!(info.total, Some(16_318_412 * 1024));
    assert_eq!(info.available, Some(8_000_000 * 1024));
    assert_eq!(info.zswap, Some(2048 * 1024));
    assert_eq!(parse::meminfo(""), parse::MemInfo::default());
}

#[test]
fn cgroup_limit_ignores_max_and_garbage() {
    assert_eq!(parse::cgroup_limit("max\n"), None);
    assert_eq!(parse::cgroup_limit(""), None);
    assert_eq!(parse::cgroup_limit("0"), None);
    assert_eq!(parse::cgroup_limit("abc"), None);
    assert_eq!(parse::cgroup_limit("4294967296\n"), Some(4_294_967_296));
}

#[test]
fn cpu_lists_count_ranges_and_singletons() {
    assert_eq!(parse::cpu_list_len("0-15\n"), 16);
    assert_eq!(parse::cpu_list_len("0-3,8,10-11"), 7);
    assert_eq!(parse::cpu_list_len(""), 0);
    assert_eq!(parse::cpu_list_len("5-2,x"), 0);
}

#[test]
fn cpuinfo_counts_unique_physical_cores_and_reads_the_model() {
    let text = "processor : 0\nmodel name : Ryzen\nphysical id : 0\ncore id : 0\n\nprocessor : 1\nphysical id : 0\ncore id : 0\n\nprocessor : 2\nphysical id : 0\ncore id : 1\n";
    assert_eq!(parse::cpuinfo_physical_cores(text), 2);
    assert_eq!(parse::cpuinfo_model(text).as_deref(), Some("Ryzen"));
    assert_eq!(parse::cpuinfo_model("processor : 0\n"), None);
    assert_eq!(
        parse::cpuinfo_model("Model : Raspberry Pi 5\n").as_deref(),
        Some("Raspberry Pi 5")
    );
}

fn record(relationship: i32, efficiency: u8, size: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&relationship.to_ne_bytes());
    out.extend_from_slice(&size.to_ne_bytes());
    out.push(0);
    out.push(efficiency);
    out.resize(usize::try_from(size).unwrap(), 0);
    out
}

#[test]
fn processor_records_split_into_performance_and_efficiency() {
    let mut bytes = Vec::new();
    for _ in 0..6 {
        bytes.extend(record(0, 1, 48));
    }
    for _ in 0..8 {
        bytes.extend(record(0, 0, 48));
    }
    bytes.extend(record(2, 1, 48));
    let classes = parse::processor_efficiency_classes(&bytes);
    assert_eq!(classes.len(), 14);
    assert_eq!(parse::split_efficiency_classes(&classes), (6, 8));
    assert_eq!(parse::split_efficiency_classes(&[0, 0, 0]), (3, 0));
    assert_eq!(parse::split_efficiency_classes(&[]), (0, 0));
}

#[test]
fn processor_record_parser_refuses_truncated_or_bogus_sizes() {
    let mut bytes = record(0, 1, 48);
    bytes.truncate(30);
    assert!(parse::processor_efficiency_classes(&bytes).is_empty());
    assert!(parse::processor_efficiency_classes(&record(0, 1, 4)[..4]).is_empty());
    let mut zero = record(0, 1, 48);
    zero[4..8].copy_from_slice(&0u32.to_ne_bytes());
    assert!(parse::processor_efficiency_classes(&zero).is_empty());
}

#[test]
fn os_major_version_takes_the_first_component() {
    let os = OsInfo {
        family: "windows".into(),
        version: "26100 24H2".into(),
        arch: "x86_64".into(),
    };
    assert_eq!(os.major_version(), "26100");
    let empty = OsInfo {
        version: String::new(),
        ..os
    };
    assert_eq!(empty.major_version(), "");
}

#[test]
fn cpu_ticks_advance_and_yield_a_bounded_percentage() {
    let supported = cfg!(any(target_os = "macos", target_os = "linux", windows));
    let first = cpu_ticks();
    assert_eq!(first.is_some(), supported);
    let Some(first) = first else {
        return;
    };
    assert!(first.busy <= first.total);
    let mut spin = 0u64;
    let started = std::time::Instant::now();
    while started.elapsed() < Duration::from_millis(60) {
        spin = std::hint::black_box(spin.wrapping_add(1));
    }
    let second = cpu_ticks().unwrap();
    assert!(second.total >= first.total);
    if let Some(percent) = second.busy_percent_since(&first) {
        assert!((0.0..=100.0).contains(&percent));
    }
}

#[test]
fn cpu_ticks_advance_even_when_they_are_read_often() {
    if cpu_ticks().is_none() {
        return;
    }
    for _ in 0..8 {
        for _ in 0..39 {
            cpu_ticks().unwrap();
        }
        let before = cpu_ticks().unwrap();
        std::thread::sleep(Duration::from_millis(250));
        let after = cpu_ticks().unwrap();
        assert!(after.total > before.total, "{before:?} {after:?}");
    }
}

#[test]
fn busy_percentage_refuses_backwards_or_empty_intervals() {
    let earlier = CpuTicks {
        busy: 100,
        total: 1_000,
    };
    let later = CpuTicks {
        busy: 150,
        total: 1_200,
    };
    assert_eq!(later.busy_percent_since(&earlier), Some(25.0));
    assert_eq!(earlier.busy_percent_since(&later), None);
    assert_eq!(earlier.busy_percent_since(&earlier), None);
    let impossible = CpuTicks {
        busy: 400,
        total: 1_100,
    };
    assert_eq!(impossible.busy_percent_since(&earlier), None);
}

#[test]
fn proc_stat_ticks_count_idle_and_iowait_as_idle() {
    let text = "cpu  100 10 50 800 40 0 0 0 0 0\ncpu0 1 1 1 1 1 0 0 0 0 0\nintr 1\n";
    assert_eq!(
        parse::proc_stat_ticks(text),
        Some(CpuTicks {
            busy: 160,
            total: 1_000,
        })
    );
    assert_eq!(parse::proc_stat_ticks("cpu  1 2 3\n"), None);
    assert_eq!(parse::proc_stat_ticks("cpu  1 x 3 4\n"), None);
    assert_eq!(parse::proc_stat_ticks("intr 1\n"), None);
}

#[test]
fn used_percent_needs_an_available_figure() {
    let facts = MemoryFacts {
        total: 32 << 30,
        available: Some(8 << 30),
        ..MemoryFacts::default()
    };
    assert_eq!(facts.used_percent(), Some(75.0));
    assert_eq!(MemoryFacts::default().used_percent(), None);
    let unknown = MemoryFacts {
        total: 32 << 30,
        available: None,
        ..MemoryFacts::default()
    };
    assert_eq!(unknown.used_percent(), None);
}

#[test]
fn storage_identity_joins_the_fingerprint() {
    let here = std::env::temp_dir();
    let profile = detect_for(Some(&here));
    if cfg!(any(unix, windows)) {
        let device = profile.storage.device.clone().unwrap();
        assert_eq!(storage_id(&here), Some(device));
        assert_ne!(profile.fingerprint, detect().fingerprint);
    }
    assert_eq!(
        storage_id(std::path::Path::new("/definitely/not/here")).is_some(),
        cfg!(windows)
    );
    assert_eq!(detect().storage.device, None);
}

#[cfg(target_os = "macos")]
#[test]
fn apple_silicon_reports_the_metal_working_set() {
    let memory = memory();
    if memory.unified {
        let limit = memory.gpu_working_set_limit.unwrap();
        assert!(limit > 0 && limit <= memory.total);
    }
}

#[test]
fn power_source_names_map_to_ac_state() {
    assert!(crate::parse::is_ac_power_source("AC Power"));
    assert!(!crate::parse::is_ac_power_source("Battery Power"));
    assert!(!crate::parse::is_ac_power_source("UPS Power"));
}

#[test]
fn drm_cards_exclude_connectors_and_render_nodes() {
    assert!(crate::parse::is_drm_card("card0"));
    assert!(crate::parse::is_drm_card("card12"));
    assert!(!crate::parse::is_drm_card("card0-DP-1"));
    assert!(!crate::parse::is_drm_card("renderD128"));
    assert!(!crate::parse::is_drm_card("card"));
}

#[test]
fn gpu_identity_parsers_read_sysfs_and_driver_text() {
    assert_eq!(crate::parse::hex_id("0x10de\n"), Some(0x10de));
    assert_eq!(crate::parse::hex_id("1002"), Some(0x1002));
    assert_eq!(crate::parse::hex_id("zz"), None);
    assert_eq!(crate::parse::gpu_vendor(0x8086), "Intel");
    assert_eq!(crate::parse::gpu_vendor(0xffff), "GPU");
    let info = "Model: \t\t NVIDIA GeForce RTX 4090\nIRQ: 130\n";
    assert_eq!(
        crate::parse::nvidia_model(info).as_deref(),
        Some("NVIDIA GeForce RTX 4090")
    );
    assert_eq!(
        crate::parse::u64_text("25753026560\n"),
        Some(25_753_026_560)
    );
    assert_eq!(
        crate::parse::le_bytes_u64(&8_589_934_592u64.to_le_bytes()),
        Some(8_589_934_592)
    );
    assert_eq!(
        crate::parse::le_bytes_u64(&1_073_741_824u32.to_le_bytes()),
        Some(1_073_741_824)
    );
    assert_eq!(crate::parse::le_bytes_u64(&[1, 2, 3]), None);
}

#[test]
fn usable_gpus_drop_software_and_tiny_adapters_and_sort_by_memory() {
    let device = |name: &str, bytes: Option<u64>| GpuDevice {
        name: name.into(),
        unified: false,
        dedicated_bytes: bytes,
    };
    let kept = crate::parse::usable_gpus(vec![
        device("Intel(R) UHD Graphics", Some(128 << 20)),
        device("Microsoft Basic Display Adapter", None),
        device("AMD Radeon RX 7600", Some(8 << 30)),
        device("NVIDIA GeForce RTX 4090", Some(24 << 30)),
        device("NVIDIA GeForce RTX 4090", Some(24 << 30)),
        device("NVIDIA H100", None),
        device("  ", Some(16 << 30)),
    ]);
    let names: Vec<&str> = kept.iter().map(|gpu| gpu.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "NVIDIA GeForce RTX 4090",
            "AMD Radeon RX 7600",
            "NVIDIA H100"
        ]
    );
}

#[test]
fn uncached_reads_measure_sequential_and_block_throughput() {
    let dir = std::env::temp_dir().join(format!("lattice-sys-read-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("weights.bin");
    let chunk: Vec<u8> = (0..(1u32 << 20)).map(|value| (value % 253) as u8).collect();
    let mut bytes = Vec::with_capacity(chunk.len() * 16);
    for _ in 0..16 {
        bytes.extend_from_slice(&chunk);
    }
    std::fs::write(&path, &bytes).expect("write");
    let plan = crate::ReadPlan {
        sequential_bytes: 8 << 20,
        blocks: 8,
        block_bytes: 1 << 20,
        budget: std::time::Duration::from_secs(2),
    };
    let measured = crate::measure_uncached_read(&path, &plan).expect("measure");
    assert!(measured.seq_read_gbps.is_some_and(|gbps| gbps > 0.0));
    assert!(measured.block_read_gbps.is_some_and(|gbps| gbps > 0.0));
    assert!(measured.bytes_read >= 8 << 20);
    let tiny = dir.join("tiny.bin");
    std::fs::write(&tiny, [0u8; 4096]).expect("tiny");
    assert!(crate::measure_uncached_read(&tiny, &plan).is_err());
    std::fs::remove_dir_all(&dir).expect("cleanup");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_power_reading_never_panics() {
    let power = crate::detect().power;
    assert!(power.low_power_mode.is_some());
}

#[test]
fn a_thermal_zone_is_judged_by_its_own_limits() {
    let trips = |pairs: &[(&str, i64)]| -> Vec<(String, i64)> {
        pairs
            .iter()
            .map(|(kind, limit)| ((*kind).to_owned(), *limit))
            .collect()
    };
    let zone = trips(&[("passive", 85_000), ("critical", 100_000)]);
    let level = |temperature| parse::thermal_level(temperature, &zone);
    assert_eq!(level(45_000), Some(0));
    assert_eq!(level(81_000), Some(1));
    assert_eq!(level(85_000), Some(2));
    assert_eq!(level(97_500), Some(3));
    assert_eq!(level(0), None);
    assert_eq!(
        parse::thermal_level(60_000, &trips(&[("active", 50_000)])),
        None
    );
    assert_eq!(
        parse::thermal_level(60_000, &trips(&[("critical", 0)])),
        None
    );
}

#[test]
fn only_power_and_thermal_device_messages_count() {
    let message = |subsystem: &str| {
        format!("change@/devices/x\0ACTION=change\0SUBSYSTEM={subsystem}\0SEQNUM=4\0").into_bytes()
    };
    assert!(parse::is_power_uevent(&message("power_supply")));
    assert!(parse::is_power_uevent(&message("thermal")));
    assert!(!parse::is_power_uevent(&message("block")));
    assert!(!parse::is_power_uevent(b""));
}
