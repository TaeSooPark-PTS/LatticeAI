mod cli;

fn main() -> std::process::ExitCode {
    let _ = lattice_sys::return_large_allocations();
    let plan = lattice_base::resource::CpuGovernor::process().plan();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(plan.interactive_workers.max(1))
        .max_blocking_threads(plan.blocking_io_max.max(1))
        .thread_name("lattice-io")
        .on_thread_start(|| {
            let _ = lattice_base::resource::CpuGovernor::apply_interactive_qos();
        })
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("lattice-host: failed to start runtime: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    runtime.block_on(cli::run(std::env::args().skip(1).collect()))
}
