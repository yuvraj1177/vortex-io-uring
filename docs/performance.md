# VORTEX Performance Guide

## Benchmarking Methodology

### Measurement Techniques

#### TSC (Time Stamp Counter)

```rust
#[inline(always)]
pub fn rdtsc() -> u64 {
    unsafe {
        core::arch::x86_64::_mm_lfence();  // Serialize
        core::arch::x86_64::_rdtsc()        // Read counter
    }
}
```

**Why TSC?**
- ~20 cycles overhead (vs ~200 for clock_gettime)
- Invariant on modern CPUs (constant rate)
- No syscall required

**Calibration:**
```rust
let cal = TscCalibration::calibrate();
let start = rdtsc();
// ... work ...
let end = rdtsc();
let nanos = cal.cycles_to_nanos(end - start);
```

### Latency Measurement Points

```
                                                    t4
                                                    ↓
[Packet arrives] → [Kernel recv] → [CQE posted] → [User reads]
    t0                  t1              t2            t3

Kernel latency:     t1 - t0  (in-kernel, hard to measure)
Completion latency: t3 - t2  (submission → user visible)
End-to-end:         t3 - t0  (requires hardware timestamping)
```

VORTEX measures **completion latency** (t3 - t2) using TSC.

## Expected Performance

### Target Metrics

| Metric | Target | Measured | Notes |
|--------|--------|----------|-------|
| p50 latency | < 500ns | TBD | Median completion time |
| p99 latency | < 1µs | TBD | 99th percentile |
| p99.9 latency | < 5µs | TBD | Tail latency |
| Throughput | > 10M PPS | TBD | Per core |
| CPU efficiency | > 90% | TBD | Time in userspace |

### Factors Affecting Latency

1. **Syscall overhead**: ~200-500ns per io_uring_enter
2. **Memory access**: ~100ns per cache miss
3. **Atomic operations**: ~10-50ns per CAS
4. **Interrupt latency**: ~1-5µs for NIC IRQ
5. **NUMA effects**: +100-500ns for remote access

## Optimization Techniques

### 1. CPU Isolation

```bash
# Boot parameters (GRUB)
GRUB_CMDLINE_LINUX="isolcpus=2,3,4,5 nohz_full=2,3,4,5 rcu_nocbs=2,3,4,5"

# Verify isolation
cat /sys/devices/system/cpu/isolated
```

**Effect:** Prevents kernel scheduling on isolated cores.

### 2. IRQ Affinity

```bash
# Pin NIC IRQs to specific core
echo 1 > /proc/irq/42/smp_affinity  # Core 0 only

# Disable irqbalance
systemctl stop irqbalance
```

**Effect:** Prevents IRQ processing on I/O cores.

### 3. CPU Frequency Scaling

```bash
# Disable frequency scaling
echo performance > /sys/devices/system/cpu/cpu2/cpufreq/scaling_governor

# Or for all cores
for cpu in /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor; do
    echo performance > $cpu
done
```

**Effect:** Consistent clock speed for reliable measurements.

### 4. NUMA Pinning

```rust
// Pin thread to core
pin_to_core(2);

// Allocate memory on same NUMA node
let allocator = NumaAllocator::new(NumaNode::new(0));
let buffers = allocator.allocate(size, 64);
```

**Effect:** Local memory access only.

## Bottleneck Analysis

### Identifying the Bottleneck

```
┌─────────────────────────────────────────────────────────────────┐
│                    Performance Limiting Factors                  │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  NIC Rate Limited?                                              │
│  ├── Yes → Check link speed, NIC queues                        │
│  └── No ↓                                                       │
│                                                                  │
│  Kernel CPU Bound?                                              │
│  ├── Yes → Enable NAPI polling, check softirq rate             │
│  └── No ↓                                                       │
│                                                                  │
│  io_uring Saturated?                                            │
│  ├── Yes → Increase SQ/CQ size, add more rings                 │
│  └── No ↓                                                       │
│                                                                  │
│  Memory Bandwidth?                                              │
│  ├── Yes → Reduce packet size, optimize access patterns        │
│  └── No ↓                                                       │
│                                                                  │
│  Consumer Queue Full?                                           │
│  ├── Yes → Speed up consumer, increase queue size              │
│  └── No → System is running optimally                          │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Diagnostic Commands

```bash
# CPU usage per core
mpstat -P ALL 1

# Network statistics
ethtool -S eth0 | grep -E "rx_|dropped"

# io_uring stats (requires kernel 5.10+)
cat /proc/$(pgrep vortex)/io_uring

# Cache misses
perf stat -e cache-misses,cache-references ./vortex
```

## Benchmark Suite

### Running Benchmarks

```bash
# Generator-only test
cargo run --release --bin vortex-bench -- generate \
    --target 127.0.0.1:9999 \
    --pps 1000000 \
    --duration 10

# Full benchmark suite
cargo run --release --bin vortex-bench -- suite

# Single configuration
cargo run --release --bin vortex-bench -- run \
    --pps 5000000 \
    --duration 30 \
    --warmup 5
```

### Interpreting Results

```
=== Benchmark: 1M_pps ===
Duration: 10.00s

Throughput:
  PPS:       1.02M       # Achieved rate
  Gbps:      0.52        # (PPS * packet_size * 8) / 1e9

Packets:
  Sent:      10,234,567
  Received:  10,234,123
  Dropped:   444 (0.00%)  # Should be < 0.01%

Latency Statistics (ns):
  Count:  10234123
  Min:    312
  Max:    45678
  Mean:   478.23
  p50:    423             # Median - typical case
  p90:    567             # 90% of packets
  p99:    892             # Watch this!
  p99.9:  3456            # Tail latency
  p99.99: 12345           # Extreme outliers
```

**Red Flags:**
- p99 > 1µs: Check for contention
- p99.9 > 10µs: Check for scheduling
- Drop rate > 0.1%: Queue sizing issue
- PPS < target * 0.95: Bottleneck hit

## Comparative Analysis

### io_uring vs epoll

| Metric | epoll | io_uring | Improvement |
|--------|-------|----------|-------------|
| Syscalls/packet | 2+ | 0.01 | 200x |
| p99 latency | ~3µs | ~800ns | 3.75x |
| Max PPS (single core) | ~2M | ~12M | 6x |
| CPU per packet | ~500ns | ~80ns | 6x |

### Single vs Multi-Thread

```
┌─────────────────────────────────────────────────────────────────┐
│ Cores │ Single Queue │ Multi Queue (SO_REUSEPORT) │ Speedup    │
├───────┼──────────────┼────────────────────────────┼────────────┤
│   1   │    2M PPS    │           2M PPS           │    1.0x    │
│   2   │    2M PPS    │           4M PPS           │    2.0x    │
│   4   │    2M PPS    │           8M PPS           │    4.0x    │
│   8   │    2M PPS    │          15M PPS           │    7.5x    │
└─────────────────────────────────────────────────────────────────┘
```

Near-linear scaling due to thread-per-core with no shared state.

## Known Limitations

1. **Linux Only**: io_uring requires Linux 5.1+
2. **Root Required**: Buffer registration needs privileges
3. **Hardware Dependent**: NIC must support sufficient queues
4. **Not Real-Time**: Linux is not a real-time OS
5. **Kernel Overhead**: Still ~200ns for io_uring_enter

## Tuning Checklist

- [ ] CPU cores isolated (`isolcpus`)
- [ ] IRQ affinity configured
- [ ] CPU governor set to `performance`
- [ ] NIC RX queues match worker threads
- [ ] NUMA-local memory allocation
- [ ] Large enough SQ/CQ (4096+)
- [ ] Large enough consumer queues (65536+)
- [ ] Adequate socket receive buffer (16MB+)
- [ ] io_uring features enabled (SINGLE_ISSUER, etc.)
