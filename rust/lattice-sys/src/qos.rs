#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadQos {
    UserInteractive,
    UserInitiated,
    Utility,
    Background,
}

#[cfg(target_os = "macos")]
pub fn set_current_thread_qos(qos: ThreadQos) -> bool {
    let class = match qos {
        ThreadQos::UserInteractive => libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE,
        ThreadQos::UserInitiated => libc::qos_class_t::QOS_CLASS_USER_INITIATED,
        ThreadQos::Utility => libc::qos_class_t::QOS_CLASS_UTILITY,
        ThreadQos::Background => libc::qos_class_t::QOS_CLASS_BACKGROUND,
    };
    // SAFETY: `pthread_set_qos_class_self_np` only changes the calling thread's QoS class and takes plain values.
    unsafe { libc::pthread_set_qos_class_self_np(class, 0) == 0 }
}

#[cfg(not(target_os = "macos"))]
pub fn set_current_thread_qos(_qos: ThreadQos) -> bool {
    false
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn trim_allocator_memory() -> bool {
    extern "C" {
        fn malloc_trim(pad: libc::size_t) -> libc::c_int;
    }
    // SAFETY: `malloc_trim` is glibc's documented allocator hook; it takes a plain value and is safe to call at any time.
    unsafe { malloc_trim(0) == 1 }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn trim_allocator_memory() -> bool {
    false
}

/// Keeps glibc from holding on to the memory of work that has ended. Call it before any thread starts.
///
/// Left alone, glibc raises its limit for handing a block straight back each time a large block is
/// freed, up to 32 MiB, and gives eight pools to every core. Each pool then keeps the large buffers
/// of the last backup that ran on it, and `malloc_trim` cannot reach the end of a pool. Other
/// platforms return large blocks by themselves, so there this does nothing and answers `false`.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn return_large_allocations() -> bool {
    const LARGEST_POOLED_BYTES: libc::c_int = 1024 * 1024;
    const MOST_POOLS: libc::c_int = 4;
    // SAFETY: `mallopt` takes two plain values and only changes settings of the allocator.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, LARGEST_POOLED_BYTES) == 1
            && libc::mallopt(libc::M_ARENA_MAX, MOST_POOLS) == 1
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn return_large_allocations() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_qos_and_allocator_trim_are_callable() {
        let applied = set_current_thread_qos(ThreadQos::Utility);
        #[cfg(target_os = "macos")]
        assert!(applied);
        #[cfg(not(target_os = "macos"))]
        assert!(!applied);
        let _ = trim_allocator_memory();
    }
}
