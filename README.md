<p align="center">
  <img src="https://img.shields.io/badge/VORTEX-Zero--Copy%20io__uring-blueviolet?style=for-the-badge" alt="VORTEX"/>
</p>

<h1 align="center">⚡ VORTEX</h1>

<p align="center">
  <strong>Completion-Based Zero-Copy Network Ingestion Engine</strong>
</p>

<p align="center">
  <a href="#correctness"><img src="https://img.shields.io/badge/verification-documented-success?style=flat-square" alt="Verified"/></a>
  <a href="#requirements"><img src="https://img.shields.io/badge/linux-5.6+-orange?style=flat-square" alt="Linux 5.6+"/></a>
  <a href="#requirements"><img src="https://img.shields.io/badge/rust-1.75+-red?style=flat-square" alt="Rust 1.75+"/></a>
  <a href="#license"><img src="https://img.shields.io/badge/license-MIT%2FApache--2.0-lightgrey?style=flat-square" alt="License"/></a>
</p>

<p align="center">
  <a href="#problem-statement">Problem</a> •
  <a href="#design-rationale">Why io_uring</a> •
  <a href="#architecture">Architecture</a> •
  <a href="#correctness">Correctness</a> •
  <a href="#benchmarks">Benchmarks</a>
</p>

---

## Problem Statement

Traditional network ingestion on Linux suffers from:

| Problem | Impact |
|---------|--------|
| **Syscall overhead** | 2+ syscalls per packet (recvmsg, return to userspace) |
| **Memory copies** | Kernel → userspace copy on every recv() |
| **Context switches** | epoll_wait blocks, requiring scheduler involvement |
| **Cache pollution** | Per-packet allocations thrash L1/L2 |

These costs accumulate to **2-10µs per packet** on commodity hardware—unacceptable for HFT, real-time telemetry, or high-volume blockchain nodes.

VORTEX eliminates these costs through **completion-based I/O** with **zero-copy buffers**.

---

## Design Rationale

### Why io_uring Over epoll

| Aspect | epoll | io_uring |
|--------|-------|----------|
| **I/O Model** | Readiness (poll then read) | Completion (read completes async) |
| **Syscalls** | 2 per packet | 0.01 per packet (batched) |
| **Zero-copy** | Not possible | Native with registered buffers |
| **Kernel version** | 2.6+ | 5.1+ (5.19+ for full features) |

io_uring changes the fundamental I/O model from "tell me when ready" to "notify me when done." This eliminates:
- Wakeup latency from epoll_wait
- The recv() syscall entirely
- Kernel-to-user memory copies

### Why Not DPDK/XDP?

| Approach | Trade-off |
|----------|-----------|
| **DPDK** | Requires kernel bypass, dedicated NICs, complex deployment |
| **XDP** | eBPF complexity, limited to simple packet processing |
| **io_uring** | Standard sockets, works on any NIC, production-ready |

VORTEX targets the **practical optimum**: maximum performance achievable with standard Linux sockets.

---

## Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                        Application                               │
├─────────────────────────────────────────────────────────────────┤
│   vortex-cli          │           vortex-bench                  │
│   Receiver/stats      │      Packet generator                   │
├─────────────────────────────────────────────────────────────────┤
│                       vortex-runtime                             │
│        Thread-per-core executor  •  SPSC fan-out                │
├───────────────────────────┬─────────────────────────────────────┤
│       vortex-core         │          vortex-net                 │
│   io_uring (no liburing)  │       UDP + SO_REUSEPORT            │
├───────────────────────────┴─────────────────────────────────────┤
│                       vortex-buffer                              │
│     Fixed buffer pool  •  Kernel-registered  •  64B aligned    │
└─────────────────────────────────────────────────────────────────┘
```

### Crate Responsibilities

| Crate | Responsibility |
|-------|----------------|
| `vortex-buffer` | Pre-allocated, cache-aligned buffer pool with io_uring registration |
| `vortex-core` | Raw io_uring syscalls, SQ/CQ management, no liburing dependency |
| `vortex-net` | UDP socket setup, SO_REUSEPORT, TSC timestamping |
| `vortex-runtime` | Thread-per-core executor, CPU pinning, lock-free queues |
| `vortex-bench` | Packet generator, HDR histograms, benchmarking harness |
| `vortex-cli` | Command-line interface and runtime monitoring |

---

## Hot Path Walkthrough

```
1. [Startup] io_uring_setup() allocates SQ/CQ rings
2. [Startup] io_uring_register() pins buffer pool in kernel
3. [Startup] Submit RECV_MULTISHOT for each socket
4. [Hot Path] Kernel DMA writes packet → registered buffer (no copy)
5. [Hot Path] CQE appears in completion ring
6. [Hot Path] Executor reads CQE, pushes buffer index to SPSC queue
7. [Hot Path] Consumer processes packet, releases buffer back to pool
```

**Critical insight**: Steps 4-7 involve **zero syscalls** and **zero memory allocation**.

---

## Memory & Safety Model

### Buffer Lifecycle

```
┌──────┐    try_alloc()    ┌──────────┐
│ FREE │ ─────────────────►│ ACQUIRED │
└──────┘                   └──────────┘
    ▲                           │
    │                     submit_recv()
    │                           │
    │                           ▼
    │   release()         ┌──────────┐
    └─────────────────────│  KERNEL  │
                          └──────────┘
                                │
                          completion
                                │
                                ▼
                          ┌──────────┐
                          │COMPLETED │ → Consumer
                          └──────────┘
```

### Safety Guarantees

| Guarantee | Mechanism |
|-----------|-----------|
| No use-after-free | Ownership state machine prevents double-use |
| No data races | SPSC queues, no shared mutable state in hot path |
| No undefined behavior | Miri-tested core data structures |
| Cache coherency | 64-byte alignment prevents false sharing |

### What Requires `unsafe`

| Usage | Justification |
|-------|---------------|
| io_uring syscalls | Kernel interface requires raw pointers |
| Buffer pool indexing | Bounds checked at allocation time |
| TSC intrinsics | Hardware instruction access |
| CPU affinity | Syscall wrappers |

All unsafe code is confined to clearly documented modules with safety invariants specified.

---

## Concurrency Model

### Thread-Per-Core Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│ Core 2                    Core 3                    Core 4      │
├─────────────────────────────────────────────────────────────────┤
│ ┌─────────────────┐      ┌─────────────────┐      ┌──────────┐ │
│ │ io_uring inst   │      │ io_uring inst   │      │ Consumer │ │
│ │ Buffer shard    │      │ Buffer shard    │      │          │ │
│ │ SPSC → Core 4   │      │ SPSC → Core 4   │      │ MPSC ←   │ │
│ └─────────────────┘      └─────────────────┘      └──────────┘ │
│        │                        │                       │       │
│        └────────────────────────┴───────────────────────┘       │
│                       No locks in hot path                      │
└─────────────────────────────────────────────────────────────────┘
```

### Why Thread-Per-Core

1. **No work-stealing** → No atomic operations on queue heads
2. **CPU pinning** → Zero context switches
3. **Per-core io_uring** → No ring contention
4. **SPSC queues** → Single-writer, single-reader, no CAS

---

## Correctness & Verification

### What VORTEX Claims

| Claim | Type | Verification |
|-------|------|--------------|
| Uses io_uring exclusively | Architecture | `strace` syscall trace |
| Zero per-packet allocation | Architecture | Heap profiling |
| No memcpy in hot path | Architecture | Instrumentation |
| Thread isolation maintained | Architecture | `taskset` + `perf sched` |
| Latency improves vs epoll | Relative behavior | A/B comparison |

### What VORTEX Does NOT Claim

- Specific absolute latency numbers (hardware-dependent)
- Specific throughput numbers (NIC/CPU-dependent)
- Compatibility with non-Linux systems

### Local Verification

```bash
# Verify io_uring usage
strace -e io_uring_setup,io_uring_enter ./target/release/vortex run

# Verify no epoll fallback
strace -e epoll_create,epoll_wait ./target/release/vortex run 2>&1 | grep -c epoll
# Expected: 0

# Verify thread pinning
taskset -cp $(pgrep -f "vortex run")
```

See [docs/CORRECTNESS.md](docs/CORRECTNESS.md) for the complete verification guide.

---

## Benchmark Methodology

### Principles

1. **Relative comparisons only** — Absolute numbers are environment-specific
2. **Controlled variables** — Same hardware, same load, same duration
3. **Statistical rigor** — Multiple runs, report variance
4. **Reproducible** — Fixed packet sequences, documented configuration

### Running Benchmarks

```bash
# Standard test suite
./target/release/vortex-bench suite

# Custom benchmark
./target/release/vortex-bench run --pps 1000000 --duration 30

# Generate traffic only
./target/release/vortex-bench generate --target 127.0.0.1:9999 --pps 500000
```

### What to Measure

| Metric | Tool | Interpretation |
|--------|------|----------------|
| p50/p99/p99.9 latency | HDR histogram | Tail latency matters most |
| Packets per second | Counter | Throughput capacity |
| Syscalls per packet | strace | Should approach 0 |
| Cache miss rate | perf stat | < 1% target |

---

## Reproducibility Notes

### Environment Requirements

- **OS**: Linux 5.6+ (5.19+ recommended)
- **CPU**: x86_64 with invariant TSC
- **Isolated cores**: `isolcpus` kernel parameter recommended
- **IRQ affinity**: Pin NIC IRQs away from I/O cores

### Reproducing Results

```bash
# System preparation
echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor
sudo sysctl -w net.core.rmem_max=67108864

# Run with isolated cores
./target/release/vortex run --cores 2,3 --port 9999
```

### Expected Variance

| Metric | Acceptable CV |
|--------|---------------|
| p50 latency | < 10% |
| p99 latency | < 15% |
| Throughput | < 5% |

---

## Design Trade-offs

| Trade-off | Choice | Rationale |
|-----------|--------|-----------|
| Linux-only | Accepted | io_uring doesn't exist elsewhere |
| No TCP | Accepted | UDP-only maximizes simplicity |
| Fixed buffer sizes | Accepted | Simplifies pool management |
| No work-stealing | Accepted | Eliminates atomic contention |
| Root for buffer reg | Accepted | Required for zero-copy |

---

## Known Limitations

1. **Linux-only**: io_uring is a Linux kernel feature
2. **Kernel 5.6+ required**: Older kernels lack buffer registration
3. **UDP only**: TCP support not implemented
4. **x86_64 only**: TSC timestamping uses x86 intrinsics
5. **Root privileges**: Required for io_uring buffer registration

---

## Requirements

| Component | Requirement |
|-----------|-------------|
| OS | Linux 5.6+ (5.19+ for RECV_MULTISHOT) |
| Rust | 1.75+ |
| Privileges | Root (CAP_SYS_ADMIN for buffer registration) |
| Architecture | x86_64 |

### Quick Check

```bash
./target/release/vortex info
```

---

## Installation

```bash
git clone https://github.com/yourusername/vortex
cd vortex
cargo build --release

# Verify build
./target/release/vortex info
```

---

## Usage

```bash
# Start receiver
./target/release/vortex run --port 9999 --cores 2,3

# Generate test traffic
./target/release/vortex-bench generate --target 127.0.0.1:9999 --pps 1000000

# Run loopback test
./target/release/vortex test --port 9999 --duration 10
```

---

## Documentation

| Document | Description |
|----------|-------------|
| [Architecture](docs/architecture.md) | System design and data flow |
| [Memory Model](docs/memory-model.md) | Buffer lifecycle and ownership |
| [Performance Guide](docs/performance.md) | Tuning and optimization |
| [Correctness](docs/CORRECTNESS.md) | Verification methodology |
| [epoll vs io_uring](docs/epoll-vs-io_uring.md) | Comparative analysis |

---

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option.

---

<p align="center">
  <sub>Designed for systems that cannot afford to wait.</sub>
</p>
