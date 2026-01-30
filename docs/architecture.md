# VORTEX Architecture

## Executive Summary

VORTEX is an ultra-low-latency, zero-copy, io_uring-based network ingestion engine designed for HFT infrastructure, real-time market data processing, and blockchain P2P clients.

## Core Design Principles

### 1. Completion-Based I/O (io_uring)

Traditional I/O models like epoll use a **readiness-based** approach:
1. Poll for readiness → syscall
2. Read/write data → syscall
3. Return to event loop

io_uring uses a **completion-based** approach:
1. Submit operations → no syscall (direct memory write)
2. Wait for completions → single syscall for multiple ops
3. Process completed operations

```
┌─────────────────────────────────────────────────────────────────┐
│                    epoll (readiness model)                       │
├─────────────────────────────────────────────────────────────────┤
│  User → epoll_wait() → Kernel → returns ready fds → User        │
│  User → read(fd) → Kernel → copy to buffer → User               │
│  Syscalls: 2 per I/O operation                                  │
└─────────────────────────────────────────────────────────────────┘

┌─────────────────────────────────────────────────────────────────┐
│                   io_uring (completion model)                    │
├─────────────────────────────────────────────────────────────────┤
│  User → write SQE to ring → (no syscall)                        │
│  User → io_uring_enter(batch) → Kernel processes all → User     │
│  Syscalls: 1 for N operations                                   │
└─────────────────────────────────────────────────────────────────┘
```

### 2. Thread-Per-Core Model

Each I/O thread is pinned to a dedicated CPU core:

```
┌────────────────────────────────────────────────────────────────┐
│                        Core 0                                   │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  I/O Thread 0                                             │  │
│  │  ┌─────────────┐  ┌─────────────┐  ┌─────────────────┐   │  │
│  │  │ io_uring    │  │ Buffer Pool │  │ Output Queue    │   │  │
│  │  │ instance    │  │ shard       │  │ (SPSC)          │   │  │
│  │  └─────────────┘  └─────────────┘  └─────────────────┘   │  │
│  └──────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────┘

┌────────────────────────────────────────────────────────────────┐
│                        Core 1                                   │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  I/O Thread 1                                             │  │
│  │  ┌─────────────┐  ┌─────────────┐  ┌─────────────────┐   │  │
│  │  │ io_uring    │  │ Buffer Pool │  │ Output Queue    │   │  │
│  │  │ instance    │  │ shard       │  │ (SPSC)          │   │  │
│  │  └─────────────┘  └─────────────┘  └─────────────────┘   │  │
│  └──────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────┘
```

**Benefits:**
- No cross-core synchronization in hot path
- Predictable cache behavior
- No context switching overhead
- Eliminates lock contention

### 3. Zero-Copy Buffer Management

Buffers are registered with io_uring and never copied:

```
┌─────────────────────────────────────────────────────────────────┐
│                       Buffer Pool                                │
├─────────────────────────────────────────────────────────────────┤
│  ┌─────────┐ ┌─────────┐ ┌─────────┐ ┌─────────┐               │
│  │Buffer 0 │ │Buffer 1 │ │Buffer 2 │ │Buffer N │               │
│  │ (Free)  │ │(Kernel) │ │ (User)  │ │ (Free)  │               │
│  └─────────┘ └─────────┘ └─────────┘ └─────────┘               │
│       ↑                       ↓                                  │
│       │     Registered with io_uring                            │
│       │                       ↓                                  │
│       └── Release ←── Process ←── Kernel writes directly        │
└─────────────────────────────────────────────────────────────────┘
```

## Component Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                          Application                             │
├─────────────────────────────────────────────────────────────────┤
│  ┌─────────────────────────────────────────────────────────┐    │
│  │                     vortex-cli                          │    │
│  │              Runtime stats & CLI interface               │    │
│  └─────────────────────────────────────────────────────────┘    │
│                              │                                   │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │                    vortex-runtime                        │    │
│  │         Thread-per-core executor, CPU pinning            │    │
│  └─────────────────────────────────────────────────────────┘    │
│                      ╱                 ╲                        │
│  ┌─────────────────────┐     ┌─────────────────────┐           │
│  │     vortex-core     │     │     vortex-net      │           │
│  │   io_uring engine   │     │    UDP sockets      │           │
│  └─────────────────────┘     └─────────────────────┘           │
│                      ╲                 ╱                        │
│  ┌─────────────────────────────────────────────────────────┐    │
│  │                    vortex-buffer                         │    │
│  │           Zero-copy buffer pool, NUMA allocator          │    │
│  └─────────────────────────────────────────────────────────┘    │
└─────────────────────────────────────────────────────────────────┘
```

## Data Flow

```
 NIC                                    Application
  │                                          ▲
  │ 1. Packet arrives                        │ 6. Process data
  ▼                                          │
┌─────┐                                 ┌─────────┐
│Kernel│ 2. DMA to registered buffer    │Consumer │
└─────┘                                 │ Thread  │
  │                                     └─────────┘
  │ 3. CQE posted to ring                    ▲
  ▼                                          │
┌─────────────────────────────────────┐      │
│           io_uring CQ               │      │ 5. SPSC queue
├─────────────────────────────────────┤      │
│ CQE: buffer_idx=42, len=1500        │      │
└─────────────────────────────────────┘      │
  │                                          │
  │ 4. I/O thread reaps completion          │
  ▼                                          │
┌─────────────────────────────────────┐      │
│         I/O Thread (pinned)         │──────┘
│    - Reap CQE                       │
│    - Timestamp with TSC             │
│    - Push to consumer queue         │
│    - Submit new recv SQE            │
└─────────────────────────────────────┘
```

## Syscall Reduction

| Operation | epoll | io_uring |
|-----------|-------|----------|
| Submit recv | 1 syscall | 0 (ring write) |
| Wait for events | 1 syscall | 1 (io_uring_enter) |
| Read data | 1 syscall per fd | 0 (already in buffer) |
| **Total for 100 packets** | **300 syscalls** | **1 syscall** |

## Memory Barriers

io_uring requires careful memory ordering:

```rust
// Producer (userspace writes to SQ)
write_sqe(&mut sqe);
sq.tail.store(new_tail, Ordering::Release);  // Make SQE visible

// Consumer (kernel reads from SQ)
// Implicit acquire when reading tail

// Producer (kernel writes to CQ)
// Implicit release when writing tail

// Consumer (userspace reads from CQ)
let tail = cq.tail.load(Ordering::Acquire);  // See kernel writes
let cqe = read_cqe(idx);
cq.head.store(new_head, Ordering::Release);  // Acknowledge read
```

## Performance Targets

| Metric | Target | Justification |
|--------|--------|---------------|
| p50 latency | < 500ns | Within L3 cache access time |
| p99 latency | < 1µs | Single io_uring_enter overhead |
| p99.9 latency | < 5µs | Allows for occasional kernel scheduling |
| Throughput | > 10M PPS | Saturate 10GbE with min-size packets |
| CPU efficiency | > 90% | Minimize syscall overhead |

## Kernel Requirements

| Feature | Minimum Kernel | Status |
|---------|---------------|--------|
| io_uring basic | 5.1 | Required |
| Registered buffers | 5.6 | Required |
| Buffer ring | 5.15 | Optional |
| RECV_MULTISHOT | 5.19 | Preferred |
| SINGLE_ISSUER | 5.19 | Preferred |
