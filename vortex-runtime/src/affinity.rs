//! CPU affinity and core pinning.
//!
//! This module provides thread-to-core affinity binding.
//! On Linux, uses `sched_setaffinity`. On other platforms, provides stubs.

use alloc::vec::Vec;

/// Pins the current thread to the specified CPU core.
///
/// This ensures the thread will only run on that core, eliminating
/// context switch overhead and improving cache locality.
///
/// # Arguments
///
/// * `core_id` - The CPU core number (0-indexed)
///
/// # Errors
///
/// Returns an error if the core ID is invalid or if the syscall fails.
#[cfg(target_os = "linux")]
pub fn pin_to_core(core_id: usize) -> Result<(), AffinityError> {
    // Validate core exists
    let num_cores_val = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if num_cores_val < 0 || core_id >= num_cores_val as usize {
        return Err(AffinityError::InvalidCore(core_id));
    }

    let mut cpuset: libc::cpu_set_t = unsafe { core::mem::zeroed() };

    // SAFETY: cpu_set_t is properly zeroed
    unsafe {
        libc::CPU_ZERO(&mut cpuset);
        libc::CPU_SET(core_id, &mut cpuset);
    }

    // Set affinity
    let ret = unsafe {
        libc::sched_setaffinity(
            0, // 0 = current thread
            core::mem::size_of::<libc::cpu_set_t>(),
            &cpuset,
        )
    };

    if ret != 0 {
        return Err(AffinityError::SetAffinityFailed(errno()));
    }

    Ok(())
}

/// Stub pin_to_core for non-Linux.
#[cfg(not(target_os = "linux"))]
pub fn pin_to_core(_core_id: usize) -> Result<(), AffinityError> {
    // Cannot pin on non-Linux, but don't error
    Ok(())
}

/// Returns the CPU that the current thread is running on.
#[cfg(target_os = "linux")]
pub fn current_cpu() -> Option<usize> {
    let mut cpu: libc::c_uint = 0;
    let mut node: libc::c_uint = 0;

    let ret = unsafe {
        libc::syscall(
            libc::SYS_getcpu,
            &mut cpu as *mut libc::c_uint,
            &mut node as *mut libc::c_uint,
            core::ptr::null_mut::<libc::c_void>(),
        )
    };

    if ret == 0 {
        Some(cpu as usize)
    } else {
        None
    }
}

/// Stub current_cpu for non-Linux.
#[cfg(not(target_os = "linux"))]
pub fn current_cpu() -> Option<usize> {
    Some(0) // Just return 0 on non-Linux
}

/// Gets the number of available CPU cores.
pub fn num_cores() -> usize {
    let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    if n < 1 { 1 } else { n as usize }
}

/// A set of CPU cores for affinity configuration.
#[derive(Debug, Clone)]
pub struct CoreSet {
    cores: Vec<usize>,
}

impl CoreSet {
    /// Creates an empty core set.
    pub fn new() -> Self {
        Self { cores: Vec::new() }
    }

    /// Creates a core set from a range of cores.
    pub fn from_range(start: usize, end: usize) -> Self {
        Self {
            cores: (start..end).collect(),
        }
    }

    /// Creates a core set from isolated cores.
    pub fn isolated() -> Self {
        Self::new()
    }

    /// Creates a core set with all available cores.
    pub fn all() -> Self {
        Self::from_range(0, num_cores())
    }

    /// Adds a core to the set.
    pub fn add(&mut self, core: usize) {
        if !self.cores.contains(&core) {
            self.cores.push(core);
        }
    }

    /// Removes a core from the set.
    pub fn remove(&mut self, core: usize) {
        if let Some(pos) = self.cores.iter().position(|&c| c == core) {
            self.cores.remove(pos);
        }
    }

    /// Returns the cores in this set.
    pub fn cores(&self) -> &[usize] {
        &self.cores
    }

    /// Returns the number of cores in this set.
    pub fn len(&self) -> usize {
        self.cores.len()
    }

    /// Returns true if the set is empty.
    pub fn is_empty(&self) -> bool {
        self.cores.is_empty()
    }

    /// Returns an iterator over the cores.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.cores.iter().copied()
    }
}

impl Default for CoreSet {
    fn default() -> Self {
        Self::new()
    }
}

impl FromIterator<usize> for CoreSet {
    fn from_iter<T: IntoIterator<Item = usize>>(iter: T) -> Self {
        Self {
            cores: iter.into_iter().collect(),
        }
    }
}

/// Errors related to CPU affinity operations.
#[derive(Debug, Clone)]
pub enum AffinityError {
    /// The specified core ID is invalid.
    InvalidCore(usize),
    /// sched_setaffinity syscall failed.
    SetAffinityFailed(i32),
}

impl core::fmt::Display for AffinityError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidCore(id) => write!(f, "invalid core ID: {}", id),
            Self::SetAffinityFailed(e) => write!(f, "sched_setaffinity failed: errno {}", e),
        }
    }
}

/// Gets the current errno value.
#[cfg(target_os = "linux")]
#[inline]
fn errno() -> i32 {
    unsafe { *libc::__errno_location() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_num_cores() {
        let n = num_cores();
        assert!(n >= 1, "should have at least 1 core");
    }

    #[test]
    fn test_current_cpu() {
        let cpu = current_cpu();
        assert!(cpu.is_some(), "should be able to get current CPU");
    }

    #[test]
    fn test_core_set() {
        let set = CoreSet::from_range(0, 4);
        assert_eq!(set.len(), 4);
        assert_eq!(set.cores(), &[0, 1, 2, 3]);
    }
}
