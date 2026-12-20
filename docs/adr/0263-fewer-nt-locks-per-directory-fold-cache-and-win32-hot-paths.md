# 0263: Fewer NT locks, per-directory fold cache, and Win32 hot-path caches

**Status:** Accepted. Builds on [ADR 0247](0247-a-timeline-of-one-key-press-and-fewer-nt-lock-waits.md) (fewer NT lock waits),
[ADR 0249](0249-user32-keeps-window-records-while-the-window-state-is-unchanged.md) (window-state generation page),
[ADR 0254](0254-unmapping-does-not-wait-for-other-cpus.md) (deferred TLB shootdowns), and
[ADR 0262](0262-a-lock-per-nt-process-for-its-own-memory-calls.md) (per-process NT memory locks).

## Context

After ADR 0262 moved private `NtAllocateVirtualMemory`/`NtFreeVirtualMemory`/`NtProtectVirtualMemory`/`NtQueryVirtualMemory` off the global NT lock (`STATE`), profiling and code inspection across the NT kernel, VFS path lookup, GDI/win32k, and Win32 user-mode DLLs exposed four remaining classes of high-frequency overhead:

1. **Per-syscall `STATE` re-acquisitions and VM/shootdown churn:**
   - Every NT syscall exit ran up to six post-call hooks (`registry::finish`, `sched::drain_wakes`, `io::after_call`, `io::kill_pending`, `console::drive`, `link::after_call`), each locking `STATE` or the desktop-link spinlock even when nothing was pending.
   - `PolyUserCall` took `STATE` + `ProcCell` just to read `win32k_disabled`; `resolve_fault` took `STATE` even for routine per-process stack growth; `Memory::protect` issued one `tables.lock()` and one SMP TLB shootdown per page instead of batching ranges; and `ImageSection` kept a per-page `Vec<Protection>` (32k entries for a 128 MiB image) and scanned relocation blocks two VFS reads per 4 KiB page.
2. **Case-insensitive NT path lookup thrashing:**
   - `FoldCache` held only 8 directories and invalidated every entry on any global `Vfs::generation()` bump, so a temporary file write wiped `C:\Windows\System32`. Furthermore, `resolve()` ran an uncached `vfs.exists()` before consulting a warm `FoldCache`, causing linear directory scans on every case mismatch or negative DLL probe. `NtQueryAttributesFile` / `NtQueryFullAttributesFile` allocated a full `OpenFile`, handle table slot, and `reap()` just to read file metadata.
3. **Win32 GUI / GDI / `win32k` hot paths:**
   - `poly-gdi` bypassed `GlyphCache` for `DEFAULT_QUALITY` LCD text, `CLEARTYPE`, bilevel text, and synthetic bold/italic, re-rasterizing every glyph on every draw. 32-bpp `PatBlt` (`PATCOPY`/`BLACKNESS`/`WHITENESS`) and same-DC scrolling `BitBlt` fell through to per-pixel loops and temporary 16-byte/pixel `Cells` allocations.
   - The shared window-state page (ADR 0249) kept a single generation counter, so message-pump traffic (`Peek`, `Post`, `QueueStatus`) invalidated cached `WinInfo` and `Desktop` records; `win32k::call` ran `Surfaces::sync()` even on pure queue/timer calls; and `user32` queried `RegisterEvent { handle: 0 }` on every blocking message wait.
4. **Win32 user-mode allocation & lock bottlenecks (`kernelbase`, `poly-ldr`, `poly-rtl`):**
   - `MultiByteToWideChar` and `WideCharToMultiByte` heap-allocated a temporary `Vec` on the process heap (taking `HeapLock` twice) even for `dst_len == 0` size queries.
   - `FlsGetValue` / `FlsGetValue2` / `FlsSetValue` acquired a process-wide `CriticalSection` and searched a `BTreeMap` on every call.
   - `poly-ldr`'s `apiset::resolve` and `path::is_known`/`is_windows_known` allocated up to 25–33 temporary `Vec<u16>`s per lookup.
   - `poly-rtl`'s `Heap::free`/`size`/`reallocate` walked the entire `big` allocation linked list before checking segment-backed small blocks, and `CriticalSection`/`HeapLock` executed an unnecessary `LOCK XADD` on owner-only recursion counters on every leave.

## Decision

1. **Atomic post-call gating and batched kernel VM operations:**
   - Maintain a single `PENDING: AtomicU32` bitmask in `kernel/src/nt/mod.rs` refreshed while `STATE` is already held inside `run_noting_completions()`. Post-call hooks skip locking completely when their bit is clear (0 extra `STATE` locks on idle syscalls).
   - Mirror `win32k_disabled` in a lock-free atomic bitmap (`WIN32K_DISABLED`), skip `target_of` under `STATE` for `NtCurrentProcess()`, and handle stack-growth page faults via `proctable::own` alone.
   - Batch `AddressSpace::protect_pages` / `unmap_pages` / `take_pages` under one `tables.lock()` with at most one SMP TLB shootdown (zero shootdowns when permissions only widen), use `LazyBuddyFrames` so `FRAMES` is locked only when allocating a new page-table page, and guard `Memory::release` on non-empty removed lists.
   - Replace `ImageSection.pages: Vec<Protection>` with a run-length `PageMap`, buffer `Lazy::checked_blocks` in 64 KiB chunks with cached `FileIdentity`, cache parsed `ntdll` images in `NtSystem`, and track `VirtualMemory::private_committed_bytes()` in O(1) with a zero-alloc `find_free`.
2. **Per-directory VFS generations, cache-first `FoldCache`, and direct attribute queries:**
   - Track bounded per-directory mutation generations (`DirGens`) on `poly_vfs::Superblock` (`Vfs::dir_generation(dir)`), bumped only on the mutated directory(s).
   - Expand `FoldCache` to 128 directories keyed by per-directory generation, check warm `FoldCache` before `vfs.exists()`, reuse exact-lookup `NodeRef`s, compute `NodeKey::of(node)` lock-free from `(dev, ino)`, and serve `NtQueryAttributesFile`/`NtQueryFullAttributesFile` directly without creating handles or `OpenFile` records.
3. **Complete GDI glyph caching, 32-bpp blit fast paths, and split `winstate` generations:**
   - Extend `poly_font::GlyphKey` with a `style: u8` bitmask (`LCD`, `bilevel`, `bold`, `italic`) and `GlyphCache::get_or_render`, routing all unrotated non-anisotropic outline text through the cache.
   - Add direct 32-bpp `Bitmap::fill_rect32` (`PATCOPY`/`BLACKNESS`/`WHITENESS`) and `Bitmap::copy_self_row32` (same-target overlapping `BitBlt` scrolling without `Cells` allocation).
   - Split the shared window-state page (ADR 0249) into three `AtomicU64` slots: `GEN_WINDOW` (+0), `GEN_KEY` (+8), and `GEN_DESKTOP` (+16), expand `Wm::handle_read(&self)` to ~27 pure read requests, gate `Surfaces::sync()` via `request_needs_sync()`, and add stack request buffers plus a per-thread `QUEUE_EVENTS` cache in `user32`.
4. **Zero-alloc user-mode hot paths and lock-free FLS:**
   - Add slice-backed zero-alloc `decode_into`/`encode_into` in `poly-nls` and `multi_byte_to_wide_into`/`wide_to_multi_byte_into` in `poly-kernelbase` with fast ASCII paths, wiring `MultiByteToWideChar` and `WideCharToMultiByte` directly to caller buffers.
   - Store per-thread lock-free `FlsThreadData` (64 inline `AtomicUsize` slots + lazy 64-slot overflow chunks) in `TEB.FlsData` (`0x17C8`) with a process-wide `FlsBitmap`, making `FlsGetValue`, `FlsGetValue2`, and steady-state `FlsSetValue` lock-free while keeping `FlsFree` and `thread_detach` callback teardown synchronized under `SHARED.lock`.
   - Eliminate temporary `Vec<u16>` allocations in `poly_ldr::{apiset::resolve, path::{is_known, is_windows_known, with_extension, nt_path}}`.
   - Check `busy_block` before `big_of` in `poly_rtl::heap::Heap::{free, size, reallocate, validate}` and replace atomic `fetch_add`/`fetch_sub` on owner-only recursion counters in `CriticalSection` and `HeapLock` with plain `load`/`store`.

## Measured Impact (Release Host Microbenchmarks)

| Workload | Before | After | Speedup |
|---|---:|---:|---:|
| `ImageSection` map/unmap 128 MiB ×50 (`poly-personality-nt`) | 11.10 ms | 0.04–0.08 ms | **~140–277×** |
| `NtQueryAttributesFile` direct vs open/close/reap ×2,000 | 48.96 ms | 32.41 ms | **1.51×** (0 handles) |
| GDI `DEFAULT_QUALITY` LCD text 16k glyphs (`poly-gdi`) | 95.22 ms (0% cache hits) | 4.99–8.48 ms (99.95% hits) | **~11–19×** |
| GDI 32-bpp `PatBlt` 800×600 ×100 (`poly-gdi`) | ~1,000+ ms | 6.12 ms | **~160×** |
| GDI 32-bpp same-DC scroll `BitBlt` 800×580 ×50 (`poly-gdi`) | ~1,200+ ms | 3.53 ms | **~340×** |
| `poly-ldr` `apiset::resolve` + `is_known` + `is_windows_known` ×400k | 4,663.09 ms | 30.97 ms | **150.6×** (0 allocs) |
| `poly-rtl` `Heap::allocate`+`free` ×200k (200 live big blocks) | 237.38 ms | 10.18 ms | **23.3×** |
| `poly-kernelbase` two-pass `WideCharToMultiByte` ×300k | 190.58 ms | 15.45 ms | **12.3×** (0 allocs) |
| `poly-kernelbase` two-pass `MultiByteToWideChar` ×300k | 95.43 ms | 13.22 ms | **7.2×** (0 allocs) |
| `poly-rtl` `CriticalSection` uncontended enter/leave ×1M | 22.62 ms | 9.52 ms | **2.38×** |
| `poly-rtl` `HeapLock` uncontended enter/leave ×1M | 13.29 ms | 8.90 ms | **1.49×** |
| `poly-kernelbase` lock-free `FlsGetValue` path ×1M | CS + `BTreeMap` (>30 ms, serialized) | 1.36 ms (1.36 ns/op) | **>22×** (0 locks) |

## Consequences

- Every optimization lives in host-testable crates (`poly-vfs`, `poly-font`, `poly-gdi`, `poly-win32k`, `poly-nls`, `poly-kernelbase`, `poly-ldr`, `poly-rtl`, `poly-personality-nt`) with unit tests verifying pixel-exact/byte-exact equivalence and edge cases; `kernel/` remains thin.
- Lock ordering from ADR 0262 is preserved unchanged (`STATE` → `ProcCell`, never reverse); `FlsThreadData` teardown removes the thread under `SHARED.lock` before freeing so concurrent `FlsFree` cannot race with `thread_detach`.
- End-to-end QEMU Chrome/7-Zip/Git timeline runs remain to be captured on a host with QEMU installed.
