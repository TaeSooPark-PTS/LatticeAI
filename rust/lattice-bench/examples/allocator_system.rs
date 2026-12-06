mod allocator;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    allocator::run("system")
}
