//! eBPF map definitions. The exported names and sizes are part of the
//! published kernel/userspace contract consumed by Guard.
//!
//! | name | type | entries | meaning |
//! |---|---|---|---|
//! | `SCOPES` | `Array<[u64; 128]>` | 1 | flat scope table, 32 scopes x 4 words |
//! | `SCOPE_COUNT` | `Array<u32>` | 1 | number of valid scopes, 0..=32 |
//! | `EVENTS` | `RingBuf` | 16 MiB | capture records, 65 616 bytes each |
//! | `COUNTERS` | `PerCpuArray<u64>` | 10 | per-CPU counters, names in the ABI crate |
//! | `LITERAL` | `HashMap` | 1 | optional INLINE ingress mask table |
//! | `CONFIG` | `Array<u64>` | 1 | runtime capture configuration, slot 0 = capture length bytes |
//!
//! `SCOPES` is one map value rather than 32 entries so a packet performs one
//! table lookup; the match itself is a bounded scan of at most 32 scopes.
//! `COUNTERS` is append-only: slot 8 (`ambient_non_ip`) was added after the
//! eight ABI v1 slots, so an object built from older sources still satisfies
//! every slot a reader requires.

#![allow(unsafe_code)] // Aya map macros emit unsafe(link_section/export_name) attributes.

use aya_ebpf::{
    macros::map,
    maps::{Array, PerCpuArray, RingBuf},
};
use hydra_ebpf_common::{COUNTER_SLOTS, SCOPE_TABLE_WORDS};

/// Non-preallocated: old values remain valid for in-flight RCU readers.
#[map]
pub static LITERAL: aya_ebpf::maps::HashMap<[u64; 4], hydra_ebpf_common::literal::Masks> =
    aya_ebpf::maps::HashMap::with_max_entries(1, aya_ebpf::bindings::BPF_F_NO_PREALLOC);

/// Flat table of up to 32 service scopes, four `u64` words each.
#[map]
pub static SCOPES: Array<[u64; SCOPE_TABLE_WORDS]> = Array::with_max_entries(1, 0);

/// Number of valid scopes in [`SCOPES`].
#[map]
pub static SCOPE_COUNT: Array<u32> = Array::with_max_entries(1, 0);

/// Bounded capture ring: 16 MiB, exactly 65 616-byte records.
///
/// Sizing rationale (DECISIONS066, power of two as the kernel requires a
/// page-multiple power-of-two-sized ring):
///
/// * one ABI v3 record is 65 616 bytes, so 16 MiB holds **~255 whole
///   maximum-size packets** in flight (8 MiB would hold ~127, 4 MiB ~64);
/// * 16 MiB is 0.8 % of a 2 GiB VM's RAM and sits inside the Guard unit's
///   `MemoryMax=512M`;
/// * the deployed `deploy/systemd/hydra-guard.service` grants `CAP_BPF` and no
///   `LimitMEMLOCK`: on the pinned Linux 6.6+ kernels BPF map memory is
///   charged to the memcg (kernel 5.11+), not to the memlock rlimit, so no
///   unit change is required;
/// * userspace drains the ring continuously, so the ring is burst absorption,
///   not storage: ~255 records covers the widest observed scheduler gap at
///   CTF traffic rates with margin.
#[map]
pub static EVENTS: RingBuf = RingBuf::with_byte_size(16 << 20, 0);

/// Runtime capture configuration. Slot 0 holds the configured capture length
/// in bytes (`u64`); the kernel clamps it into
/// `MIN_CAPTURE_BYTES..=MAX_CAPTURE_BYTES` via
/// [`hydra_ebpf_common::clamp_capture_bytes`]. An absent or zeroed entry means
/// the default: the whole packet payload (ABI v3).
#[map]
pub static CONFIG: Array<u64> = Array::with_max_entries(1, 0);

/// Per-CPU counters; see the counter constants and names in `hydra-ebpf-common`.
#[map]
pub static COUNTERS: PerCpuArray<u64> = PerCpuArray::with_max_entries(COUNTER_SLOTS as u32, 0);
