# VORTEX Memory Model

## Overview

VORTEX uses a carefully designed memory model to achieve zero-copy I/O with explicit ownership tracking. This document describes the buffer lifecycle, ownership semantics, and cache-aware design decisions.

## Buffer Pool Architecture

### Physical Layout

```
┌────────────────────────────────────────────────────────────────────┐
│                    Contiguous Memory Region                         │
│                    (mmap'd, NUMA-aware)                             │
├────────────────────────────────────────────────────────────────────┤
│ Buffer 0      │ Buffer 1      │ Buffer 2      │ ... │ Buffer N-1   │
│ [64B aligned] │ [64B aligned] │ [64B aligned] │     │ [64B aligned]│
│ 9216 bytes    │ 9216 bytes    │ 9216 bytes    │     │ 9216 bytes   │
└────────────────────────────────────────────────────────────────────┘
                              ↑
                    Registered with io_uring
                    via IORING_REGISTER_BUFFERS
```

### Why 64-Byte Alignment?

- x86-64 cache lines are 64 bytes
- Prevents false sharing between adjacent buffers
- Enables aligned SIMD loads if needed
- Matches common packet prefetch sizes

### Why 9216-Byte Buffers?

- Accommodates jumbo frames (9000 MTU + headers)
- Power of 2 not required for io_uring
- Leaves room for packet metadata
- Standard for 10GbE infrastructure

## Ownership State Machine

Each buffer has an atomic ownership state:

```
        ┌─────────────────────────────────────────────────────────┐
        │                                                          │
        ▼                                                          │
   ┌─────────┐      acquire_for_kernel()      ┌─────────┐         │
   │  FREE   │  ─────────────────────────────▶│ KERNEL  │         │
   │  (0)    │                                │  (1)    │         │
   └─────────┘                                └─────────┘         │
        ▲                                          │              │
        │                                          │              │
        │                              complete_to_userspace()    │
        │                                          │              │
        │      release()                           ▼              │
        │  ◀────────────────────────────────┌───────────┐         │
        │                                   │ USERSPACE │         │
        │                                   │    (2)    │         │
        │                                   └───────────┘         │
        │                                          │              │
        │                                          │              │
        │            force_free() (error path)     │              │
        └──────────────────────────────────────────┼──────────────┘
                                                   │
                                           force_free()
```

### State Transitions

| Transition | From | To | When |
|------------|------|-----|------|
| `acquire_for_kernel()` | Free | Kernel | Submit recv SQE |
| `complete_to_userspace()` | Kernel | Userspace | CQE with success |
| `release()` | Userspace | Free | Consumer done |
| `force_free()` | Any | Free | Error/cleanup |

### Memory Ordering

```rust
// acquire_for_kernel: needs to see previous release
compare_exchange(Free, Kernel, AcqRel, Acquire)

// complete_to_userspace: kernel finished writing
compare_exchange(Kernel, Userspace, AcqRel, Acquire)

// release: consumer finished reading
store(Free, Release)
```

**Justification:**
- AcqRel on CAS ensures both sides of transition are synchronized
- Release on final store ensures all buffer writes are visible before reuse

## Buffer Reference Types

### `BufferRef<'a>` - Kernel Ownership

```rust
pub struct BufferRef<'a> {
    pool: &'a BufferPool,
    index: usize,
    _marker: PhantomData<&'a mut [u8]>,
}
```

Represents a buffer submitted to the kernel:
- Created by `pool.try_alloc()`
- Dropped if I/O cancelled → returns to Free
- Call `.complete(len)` on success → returns `BufferSlice`

### `BufferSlice<'a>` - Userspace Ownership

```rust
pub struct BufferSlice<'a> {
    ptr: *const u8,
    len: usize,
    index: usize,
    pool: &'a BufferPool,
}
```

Represents received data:
- Created by `BufferRef::complete(len)`
- Provides `as_bytes()` for data access
- Dropped when consumer done → returns to Free

## Lock-Free Allocation

```rust
pub fn try_alloc(&self) -> Option<BufferRef<'_>> {
    let start = self.alloc_hint.load(Relaxed) % capacity;
    
    for offset in 0..capacity {
        let idx = (start + offset) % capacity;
        
        if self.ownership[idx].acquire_for_kernel() {
            self.alloc_hint.store((idx + 1) % capacity, Relaxed);
            return Some(BufferRef { pool: self, index: idx });
        }
    }
    
    None  // Pool exhausted
}
```

**Design notes:**
- `alloc_hint` spreads allocations across pool
- Linear scan with CAS avoids contention
- No lock needed - atomic ownership transitions

## NUMA Considerations

### Problem

On multi-socket systems, memory access latency varies:
- Local NUMA access: ~100ns
- Remote NUMA access: ~300ns

For 10M PPS, this 200ns difference is significant.

### Solution

```rust
let allocator = NumaAllocator::new(NumaNode::new(0));
let buffer_ptr = allocator.allocate(pool_size, 64)?;

// Uses mbind() to force pages onto specific NUMA node
unsafe {
    libc::syscall(
        libc::SYS_mbind,
        ptr, size,
        MPOL_BIND,
        &nodemask,
        64,
        MPOL_MF_MOVE | MPOL_MF_STRICT,
    );
}
```

### Best Practice

Pin I/O thread to CPU on node N, allocate buffers on node N:

```rust
let topo = NumaTopology::detect();
let node = topo.node_for_cpu(core_id);
let allocator = NumaAllocator::new(node);
```

## Cache-Line Padding

```rust
#[repr(C)]
pub struct SpscQueue<T> {
    // Producer cache line
    head: CachePadded<AtomicUsize>,  // 64 bytes
    
    // Consumer cache line  
    tail: CachePadded<AtomicUsize>,  // 64 bytes
    
    // Shared (read-mostly)
    buffer: Box<[UnsafeCell<T>]>,
    mask: usize,
}
```

**Without padding:**
```
[head][tail][...] - Same cache line
                    Producer write invalidates consumer's line
```

**With padding:**
```
[head][padding...] - Producer cache line
[tail][padding...] - Consumer cache line
                     No false sharing
```

## Unsafe Code Inventory

| Location | Unsafe Usage | Safety Invariant |
|----------|--------------|------------------|
| `BufferPool::new` | `alloc::alloc` | Layout is valid, dealloc in Drop |
| `BufferPool::get_slice` | Slice from raw ptr | Bounds checked, ownership verified |
| `BufferRef::complete` | `forget(self)` | Ownership transferred, not dropped |
| `SpscQueue::try_push` | Write to UnsafeCell | Producer has exclusive access |
| `SpscQueue::try_pop` | Read from UnsafeCell | Consumer has exclusive access |
| `pin_to_core` | `sched_setaffinity` | Valid core ID checked |

## Lifetime Diagram

```
Time →

Pool:      [create]──────────────────────────────────────[drop]
                    │
Buffer 0:          [Free]──[Kernel]──[Userspace]──[Free]──[...]
                           │         │            │
                           ▼         ▼            ▼
Operations:            submit     CQE          consumer
                       SQE      arrives       done
                           │         │            │
Kernel:              ......│▓▓▓▓▓▓▓▓▓│............│........
                           └─────────┘
                           DMA write

Userspace:           │.............│▓▓▓▓▓▓▓▓▓▓▓▓▓│........
                                    └─────────────┘
                                    Process packet
```

## Performance Implications

### Hot Path Memory Access

```
recv CQE → read from CQ (1 cache line)
        → lookup buffer index (1 word)
        → transition ownership (1 atomic CAS)
        → create BufferSlice (stack, no alloc)
        → push to SPSC queue (1-2 cache lines)
        → submit new SQE (1 cache line)
```

Total: ~5 cache line accesses per packet

### Cold Path

Pool creation, registration, teardown - not performance critical.
