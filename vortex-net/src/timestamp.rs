//! High-resolution timestamping using TSC (Time Stamp Counter).
//!
//! The TSC provides cycle-accurate timing with minimal overhead,
//! essential for sub-microsecond latency measurement.
//!
//! # Calibration
//!
//! The TSC runs at a fixed frequency (on modern CPUs with invariant TSC),
//! but this frequency must be calibrated to convert cycles to time units.
//!
//! # Usage
//!
//! ```ignore
//! let cal = TscCalibration::calibrate();
//! let start = rdtsc();
//! // ... work ...
//! let end = rdtsc();
//! let nanos = cal.cycles_to_nanos(end - start);
//! ```

use core::sync::atomic::{AtomicU64, Ordering};

/// Read the Time Stamp Counter.
///
/// Uses `lfence` before `rdtsc` to ensure all prior instructions have
/// completed before reading the timestamp. This provides a lower bound
/// on when an event occurred.
///
/// # Performance
///
/// ~20 cycles on modern CPUs.
#[inline(always)]
pub fn rdtsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        unsafe {
            core::arch::x86_64::_mm_lfence();
            core::arch::x86_64::_rdtsc()
        }
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        // Fallback for other architectures
        0
    }
}

/// Read the Time Stamp Counter with processor serialization.
///
/// Uses `rdtscp` which reads both the TSC and the processor ID.
/// This provides ordering guarantees without requiring separate
/// fence instructions.
///
/// Returns (tsc, processor_id).
///
/// # Performance
///
/// ~25 cycles on modern CPUs.
#[inline(always)]
pub fn rdtscp() -> (u64, u32) {
    #[cfg(target_arch = "x86_64")]
    {
        let mut aux: u32 = 0;
        let tsc = unsafe { core::arch::x86_64::__rdtscp(&mut aux) };
        (tsc, aux)
    }

    #[cfg(not(target_arch = "x86_64"))]
    {
        (0, 0)
    }
}

/// Reads the TSC frequency from the kernel.
///
/// This queries `/sys/devices/system/cpu/cpu0/cpufreq/base_frequency`
/// or uses calibration against `clock_gettime`.
pub fn tsc_frequency() -> Option<u64> {
    // Try to read from sysfs first (most accurate)
    // For now, use calibration
    TscCalibration::calibrate_quick().map(|c| (c.freq_ghz * 1_000_000_000.0) as u64)
}

/// TSC calibration data.
#[derive(Debug, Clone, Copy)]
pub struct TscCalibration {
    /// TSC frequency in GHz (cycles per nanosecond).
    pub freq_ghz: f64,
    /// Inverse frequency for multiplication instead of division.
    pub ns_per_cycle: f64,
}

impl TscCalibration {
    /// Creates a calibration with known frequency.
    pub fn with_frequency_ghz(freq_ghz: f64) -> Self {
        Self {
            freq_ghz,
            ns_per_cycle: 1.0 / freq_ghz,
        }
    }

    /// Performs quick calibration against clock_gettime.
    ///
    /// This calibrates over ~10ms for reasonable accuracy.
    pub fn calibrate_quick() -> Option<Self> {
        Self::calibrate_for_duration(10_000_000) // 10ms
    }

    /// Performs accurate calibration with longer measurement.
    ///
    /// This calibrates over ~100ms for high accuracy.
    pub fn calibrate() -> Option<Self> {
        Self::calibrate_for_duration(100_000_000) // 100ms
    }

    /// Calibrates for the specified duration in nanoseconds.
    fn calibrate_for_duration(target_ns: u64) -> Option<Self> {
        #[cfg(target_arch = "x86_64")]
        {
            let mut ts_start: libc::timespec = unsafe { core::mem::zeroed() };
            let mut ts_end: libc::timespec = unsafe { core::mem::zeroed() };

            // Read start time
            unsafe {
                libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut ts_start);
            }
            let tsc_start = rdtsc();

            // Spin for target duration
            loop {
                unsafe {
                    libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut ts_end);
                }
                let elapsed_ns = (ts_end.tv_sec - ts_start.tv_sec) as u64 * 1_000_000_000
                    + (ts_end.tv_nsec - ts_start.tv_nsec) as u64;
                if elapsed_ns >= target_ns {
                    break;
                }
                core::hint::spin_loop();
            }

            let tsc_end = rdtsc();

            let elapsed_ns = (ts_end.tv_sec - ts_start.tv_sec) as u64 * 1_000_000_000
                + (ts_end.tv_nsec - ts_start.tv_nsec) as u64;
            let tsc_diff = tsc_end.wrapping_sub(tsc_start);

            if elapsed_ns == 0 || tsc_diff == 0 {
                return None;
            }

            let freq_ghz = tsc_diff as f64 / elapsed_ns as f64;

            Some(Self {
                freq_ghz,
                ns_per_cycle: 1.0 / freq_ghz,
            })
        }

        #[cfg(not(target_arch = "x86_64"))]
        {
            None
        }
    }

    /// Converts TSC cycles to nanoseconds.
    #[inline]
    pub fn cycles_to_nanos(&self, cycles: u64) -> u64 {
        (cycles as f64 * self.ns_per_cycle) as u64
    }

    /// Converts nanoseconds to TSC cycles.
    #[inline]
    pub fn nanos_to_cycles(&self, nanos: u64) -> u64 {
        (nanos as f64 * self.freq_ghz) as u64
    }

    /// Returns the TSC frequency in Hz.
    #[inline]
    pub fn frequency_hz(&self) -> u64 {
        (self.freq_ghz * 1_000_000_000.0) as u64
    }
}

impl Default for TscCalibration {
    fn default() -> Self {
        // Default to 3.0 GHz if calibration not performed
        Self::with_frequency_ghz(3.0)
    }
}

/// A high-resolution timestamp combining TSC value and calibration.
#[derive(Debug, Clone, Copy)]
pub struct Timestamp {
    /// Raw TSC value.
    pub tsc: u64,
}

impl Timestamp {
    /// Creates a new timestamp with the current TSC value.
    #[inline]
    pub fn now() -> Self {
        Self { tsc: rdtsc() }
    }

    /// Creates a timestamp from a raw TSC value.
    #[inline]
    pub const fn from_tsc(tsc: u64) -> Self {
        Self { tsc }
    }

    /// Returns the raw TSC value.
    #[inline]
    pub const fn as_tsc(&self) -> u64 {
        self.tsc
    }

    /// Calculates the duration since another timestamp in cycles.
    #[inline]
    pub fn cycles_since(&self, earlier: Timestamp) -> u64 {
        self.tsc.wrapping_sub(earlier.tsc)
    }

    /// Calculates the duration since another timestamp in nanoseconds.
    #[inline]
    pub fn nanos_since(&self, earlier: Timestamp, cal: &TscCalibration) -> u64 {
        cal.cycles_to_nanos(self.cycles_since(earlier))
    }
}

/// Global TSC calibration for quick access.
static GLOBAL_CAL: AtomicU64 = AtomicU64::new(0);

/// Initializes the global TSC calibration.
///
/// Call this once at startup for best performance.
pub fn init_global_tsc() -> Option<TscCalibration> {
    let cal = TscCalibration::calibrate()?;
    // Store freq_ghz * 1000 as u64 for atomic access
    GLOBAL_CAL.store((cal.freq_ghz * 1000.0) as u64, Ordering::Release);
    Some(cal)
}

/// Gets the global TSC calibration.
///
/// Returns None if `init_global_tsc` hasn't been called.
pub fn global_tsc_cal() -> Option<TscCalibration> {
    let stored = GLOBAL_CAL.load(Ordering::Acquire);
    if stored == 0 {
        None
    } else {
        Some(TscCalibration::with_frequency_ghz(stored as f64 / 1000.0))
    }
}

/// Quick timestamp to nanoseconds using global calibration.
///
/// Panics if global calibration not initialized.
#[inline]
pub fn tsc_to_nanos(tsc: u64) -> u64 {
    let stored = GLOBAL_CAL.load(Ordering::Relaxed);
    if stored == 0 {
        panic!("global TSC calibration not initialized");
    }
    let ns_per_cycle = 1000.0 / stored as f64;
    (tsc as f64 * ns_per_cycle) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rdtsc_increases() {
        let t1 = rdtsc();
        let t2 = rdtsc();
        assert!(t2 > t1, "TSC should increase monotonically");
    }

    #[test]
    fn test_calibration() {
        if let Some(cal) = TscCalibration::calibrate_quick() {
            // Expect between 1 GHz and 6 GHz for modern CPUs
            assert!(cal.freq_ghz > 0.5 && cal.freq_ghz < 8.0,
                "unexpected TSC frequency: {} GHz", cal.freq_ghz);

            // Test roundtrip
            let cycles = 1_000_000_000u64; // 1 billion cycles
            let nanos = cal.cycles_to_nanos(cycles);
            let back = cal.nanos_to_cycles(nanos);

            // Should be within 1%
            let diff = (cycles as f64 - back as f64).abs() / cycles as f64;
            assert!(diff < 0.01, "roundtrip error too high: {}%", diff * 100.0);
        }
    }

    #[test]
    fn test_timestamp() {
        let t1 = Timestamp::now();
        // Small delay
        for _ in 0..1000 {
            core::hint::spin_loop();
        }
        let t2 = Timestamp::now();

        assert!(t2.cycles_since(t1) > 0);
    }
}
