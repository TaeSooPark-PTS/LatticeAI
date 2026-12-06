#[cfg(any(target_os = "linux", target_os = "macos"))]
mod allocator;

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    allocator::run("jemalloc")
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "jemalloc comparison requires Linux or macOS",
    ))
}
