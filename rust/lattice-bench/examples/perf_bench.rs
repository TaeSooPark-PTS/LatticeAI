use std::time::Duration;

use lattice_bench::perf::cli::{parse, Command, USAGE};

fn ballast(bytes: u64, seconds: Option<u64>) -> i32 {
    if std::env::var_os("LATTICE_PERF_BALLAST_PARENT_PIPE").is_some() {
        std::thread::spawn(|| {
            let mut byte = [0; 1];
            let _ = std::io::Read::read(&mut std::io::stdin().lock(), &mut byte);
            std::process::exit(0);
        });
    }
    let ready = |held: u64| {
        println!("ready {held}");
    };
    match lattice_bench::perf::ballast::hold(
        bytes,
        seconds.map(Duration::from_secs),
        Duration::from_secs(2),
        ready,
    ) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("ballast: {err}");
            1
        }
    }
}

#[tokio::main]
async fn main() {
    let cwd = std::env::current_dir().unwrap_or_default();
    let env = |name: &str| std::env::var(name).ok();
    let command = match parse(std::env::args().skip(1).collect(), &cwd, &env) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("perf_bench: {err}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let code = match command {
        Command::Schema => {
            print!("{}", include_str!("perf-report.schema.json"));
            0
        }
        Command::QualityFeed { model, sha256 } => {
            match lattice_bench::perf::quality_feed::run(
                &model,
                &sha256,
                std::io::stdin().lock(),
                std::io::stdout().lock(),
            ) {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("quality feed: {err}");
                    1
                }
            }
        }
        Command::Help => {
            println!("{USAGE}");
            0
        }
        Command::Ballast { bytes, seconds } => ballast(bytes, seconds),
        Command::Run(config) => {
            match lattice_bench::perf::runner::run(&config).await {
                Ok((report, path)) => {
                    for workload in &report.workloads {
                        let summary = &workload.summary;
                        let median = |stat: Option<lattice_bench::perf::stats::Stat>| {
                            stat.map_or("-".to_string(), |s| format!("{:.1}", s.median))
                        };
                        println!(
                        "{}: ttft_ms={} warm_ttft_ms={} prefill_tps={} decode_tps={} warm_reuse={}",
                        workload.name,
                        median(summary.ttft_ms),
                        median(summary.warm_ttft_ms),
                        median(summary.prefill_tps),
                        median(summary.decode_tps),
                        summary.warm_reuse_ratio.map_or("-".to_string(), |s| format!("{:.3}", s.median)),
                    );
                        for run in workload.runs.iter().filter(|run| run.error.is_some()) {
                            println!(
                                "  repetition {} failed: {}",
                                run.repetition,
                                run.error.as_deref().unwrap_or("")
                            );
                        }
                    }
                    println!("report: {}", path.display());
                    i32::from(
                        report
                            .workloads
                            .iter()
                            .any(|w| w.runs.iter().any(|r| r.error.is_some())),
                    )
                }
                Err(err) => {
                    eprintln!("perf_bench: {err}");
                    1
                }
            }
        }
    };
    std::process::exit(code);
}
