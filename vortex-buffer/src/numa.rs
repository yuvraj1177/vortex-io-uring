//! NUMA-aware memory allocation.
//!
//! This module provides utilities for allocating memory on specific NUMA nodes
//! to optimize memory access latency for thread-per-core architectures.
//!
//! # Overview
//!
//! On NUMA systems, memory access latency varies based on which CPU core
//! accesses which memory region:
//!
//! - Local access: Core accesses memory on its own NUMA node (~100ns)
//! - Remote access: Core accesses memory on another NUMA node (~300ns)
//!
//! By allocating buffers on the same NUMA node as the core that will use them,
//! we can significantly reduce memory latency in the hot path.

use alloc::vec::Vec;
use core::ptr::NonNull;

/// Represents a NUMA node in the system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NumaNode(pub u32);

impl NumaNode {
    /// The local NUMA node (node 0).
    pub const LOCAL: Self = Self(0);

    /// Creates a NUMA node from a node ID.
    #[inline]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Returns the node ID.
    #[inline]
    pub const fn id(self) -> u32 {
        self.0
    }
}

/// NUMA-aware memory allocator.
///
/// This allocator uses Linux-specific APIs to bind memory allocations
/// to specific NUMA nodes.
pub struct NumaAllocator {
    /// The target NUMA node for allocations.
    node: NumaNode,
}

impl NumaAllocator {
    /// Creates a new allocator targeting the specified NUMA node.
    pub fn new(node: NumaNode) -> Self {
        Self { node }
    }

    /// Creates an allocator targeting the NUMA node of the current CPU.
    pub fn local() -> Self {
        Self {
            node: Self::current_node().unwrap_or(NumaNode::LOCAL),
        }
    }

    /// Returns the NUMA node of the current CPU.
    pub fn current_node() -> Option<NumaNode> {
        // Use getcpu syscall to get current CPU and NUMA node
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
            Some(NumaNode(node))
        } else {
            None
        }
    }

    /// Returns the number of NUMA nodes in the system.
    pub fn num_nodes() -> usize {
        // Read from sysfs
        let path = "/sys/devices/system/node/online";
        // For simplicity, we'll use a reasonable default
        // In production, this would parse the sysfs file
        4 // Reasonable default for multi-socket systems
    }

    /// Returns which NUMA node a CPU belongs to.
    pub fn cpu_to_node(cpu: usize) -> Option<NumaNode> {
        // In production, this would query sysfs:
        // /sys/devices/system/cpu/cpu{N}/node{M}
        // For now, return a simple mapping based on typical 2-socket systems
        Some(NumaNode((cpu / Self::cpus_per_node()) as u32))
    }

    /// Returns the number of CPUs per NUMA node (approximate).
    fn cpus_per_node() -> usize {
        // Typically, CPUs are divided evenly across NUMA nodes
        let num_cpus = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) as usize };
        let num_nodes = Self::num_nodes();
        (num_cpus + num_nodes - 1) / num_nodes
    }

    /// Allocates memory on the target NUMA node.
    ///
    /// # Arguments
    ///
    /// * `size` - Size in bytes to allocate
    /// * `align` - Alignment requirement (must be a power of 2)
    ///
    /// # Returns
    ///
    /// A pointer to the allocated memory, or `None` if allocation failed.
    ///
    /// # Safety
    ///
    /// The caller is responsible for deallocating the memory using
    /// `deallocate` with the same size and alignment.
    pub fn allocate(&self, size: usize, align: usize) -> Option<NonNull<u8>> {
        // Round up size to alignment
        let aligned_size = (size + align - 1) & !(align - 1);

        // Use mbind with MPOL_BIND to force allocation on specific node
        // First, allocate with mmap
        let ptr = unsafe {
            libc::mmap(
                core::ptr::null_mut(),
                aligned_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_POPULATE,
                -1,
                0,
            )
        };

        if ptr == libc::MAP_FAILED {
            return None;
        }

        // Set NUMA policy for this memory region
        let nodemask: u64 = 1u64 << self.node.0;
        let ret = unsafe {
            libc::syscall(
                libc::SYS_mbind,
                ptr,
                aligned_size,
                libc::MPOL_BIND,
                &nodemask as *const u64,
                64u64, // maxnode
                libc::MPOL_MF_MOVE | libc::MPOL_MF_STRICT,
            )
        };

        if ret != 0 {
            // mbind failed, but memory is still usable (just not NUMA-optimized)
            // Log warning in debug builds
            #[cfg(debug_assertions)]
            eprintln!("NUMA mbind failed: {}", std::io::Error::last_os_error());
        }

        NonNull::new(ptr as *mut u8)
    }

    /// Deallocates memory previously allocated with `allocate`.
    ///
    /// # Safety
    ///
    /// * `ptr` must have been returned by a previous call to `allocate`
    /// * `size` must match the original allocation size
    /// * The memory must not be accessed after this call
    pub unsafe fn deallocate(&self, ptr: NonNull<u8>, size: usize, align: usize) {
        let aligned_size = (size + align - 1) & !(align - 1);
        unsafe {
            libc::munmap(ptr.as_ptr() as *mut libc::c_void, aligned_size);
        }
    }

    /// Gets NUMA memory statistics for a node.
    pub fn node_stats(node: NumaNode) -> Option<NumaNodeStats> {
        // In production, this would read from /sys/devices/system/node/node{N}/meminfo
        // For now, return placeholder
        Some(NumaNodeStats {
            total_bytes: 0,
            free_bytes: 0,
            node,
        })
    }

    /// Returns the target NUMA node.
    #[inline]
    pub fn node(&self) -> NumaNode {
        self.node
    }
}

/// Memory statistics for a NUMA node.
#[derive(Debug, Clone)]
pub struct NumaNodeStats {
    /// Total memory on the node in bytes.
    pub total_bytes: usize,
    /// Free memory on the node in bytes.
    pub free_bytes: usize,
    /// The NUMA node.
    pub node: NumaNode,
}

/// Utility to get NUMA topology information.
#[derive(Debug)]
pub struct NumaTopology {
    /// Mapping from CPU ID to NUMA node.
    pub cpu_to_node: Vec<NumaNode>,
    /// Number of NUMA nodes.
    pub num_nodes: usize,
}

impl NumaTopology {
    /// Queries the system for NUMA topology.
    pub fn detect() -> Self {
        let num_cpus = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) as usize };
        let num_nodes = NumaAllocator::num_nodes();

        let cpu_to_node: Vec<NumaNode> = (0..num_cpus)
            .map(|cpu| NumaAllocator::cpu_to_node(cpu).unwrap_or(NumaNode::LOCAL))
            .collect();

        Self {
            cpu_to_node,
            num_nodes,
        }
    }

    /// Returns the NUMA node for a given CPU.
    #[inline]
    pub fn node_for_cpu(&self, cpu: usize) -> NumaNode {
        self.cpu_to_node.get(cpu).copied().unwrap_or(NumaNode::LOCAL)
    }

    /// Returns CPUs belonging to a specific NUMA node.
    pub fn cpus_on_node(&self, node: NumaNode) -> Vec<usize> {
        self.cpu_to_node
            .iter()
            .enumerate()
            .filter(|(_, &n)| n == node)
            .map(|(cpu, _)| cpu)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_numa_node_creation() {
        let node = NumaNode::new(1);
        assert_eq!(node.id(), 1);
    }

    #[test]
    fn test_current_node() {
        // This should succeed on Linux
        let _node = NumaAllocator::current_node();
        // Not asserting specific value as it depends on system
    }

    #[test]
    fn test_topology_detect() {
        let topo = NumaTopology::detect();
        assert!(!topo.cpu_to_node.is_empty());
        assert!(topo.num_nodes > 0);
    }
}
