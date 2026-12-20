# 0265: File-backed Mach-O segment mappings and streaming dyld

**Status:** Accepted. Builds on [ADR 0237](0237-mach-o-loading-and-polys-own-dyld.md) (Mach-O loading and Poly's own `dyld`), [ADR 0257](0257-arm64-mach-o-programs-run-in-a-translated-xnu-process.md) (arm64 Mach-O translator), and Poly's existing page-cache file-backed VM (`FileRef::window`, `FileSource`, `Memory::map_file`, [ADR 0036](0036-elf-exec-and-demand-paged-user-memory.md)).

## Context

In ADR 0237, Poly's XNU loader (`kernel/src/xnu.rs`) read every Mach-O executable and dylib whole into the kernel heap (`MAX_FILE = 64 MiB`) and copied every segment into anonymous memory. That sufficed for small test binaries, but blocks large macOS binaries such as `Google Chrome for Testing Framework` (261.86 MiB, chained fixups, 66 dependencies, 2,697 imports) and `libwidevinecdm.dylib` (classic opcodes):

1. `MAX_FILE = 64 MiB` rejects the framework outright before parsing.
2. Even without the cap, buffering 262 MiB on the kernel heap and copying all segments into anonymous frames consumes ~524 MiB up front before the first user instruction executes.
3. Repeatedly calling `MachO::parse` on every symbol lookup and walking every fixup twice (once for `S_MOD_INIT_FUNC_POINTERS`, once for `Program::fixups`) becomes O(imports × load commands) and multiplies disk/lock traffic across hundreds of thousands of fixups.

## Decision

1. **Prefix and windowed parsing in `crates/poly-macho` (zero allocations):**
   - `Fat::parse_prefix(prefix, file_len)` and `select_slice_range(prefix, file_len, cpu)` locate a universal file's CPU slice from at most `MAX_FAT_HEADER_SIZE` (2,056 bytes).
   - `MachO::parse_prefix(prefix, file_len)` validates headers, load commands, segments, sections, overlaps, and metadata ranges (`exports_range`, `chained_fixups_range`, `linkedit_range`) against `file_len` using only `32 + sizeofcmds` bytes.
   - `ChainedMetadata::parse(payload)` and `StartsInSegment::page_first_offset` / `page_fixups` walk chained fixups one page at a time from a single page buffer, skipping pages with `DYLD_CHAINED_PTR_START_NONE` without reading them.
   - `DyldInfoCommand::validate_ranges(file_len)` and `DyldInfo::from_streams(...)` decode classic rebase/bind/weak/lazy streams without holding the full file.

2. **Streaming `File` trait, cached metadata, and segment plans in `crates/poly-dyld`:**
   - Replace whole-file `FileSystem::read -> Option<Vec<u8>>` with `FileSystem::open -> Option<Self::File>` where `File` supports `len`, `read_at`, and optional `canonical_path` (resolving `.framework` and `bin/` bundle symlinks for `@executable_path`, `@loader_path`, and deduplication).
   - `Image<F>` retains only its `File` handle, header/load-command prefix (`headers`), export trie bytes, and `__LINKEDIT` fixup tables (`ChainedMetadata` payload or classic opcode streams). Symbol lookups (`find`) walk the export trie directly without re-parsing headers; `ImageIndex` (`BTreeMap`) makes library lookup O(log N); `check_overlaps` runs in O(S log S); classic binds and weak binds cache resolved symbols; `PageReader` caches 4 KiB pages for classic rebases.
   - `initializers_of` resolves `S_MOD_INIT_FUNC_POINTERS` by walking only the 1–2 chained-fixup pages overlapping the initializer section rather than the entire image.
   - `Segment::plan(page_size)` splits each segment into an optional file-backed `FileMapping` (with `limit = offset + file_size` so any partial last page is zero-padded) and an optional demand-zero `ZeroMapping` BSS tail, plus `load_prot` and `final_prot`. Read-only segments (`__TEXT`, `__LINKEDIT`) map directly with their final protection.
   - `Program::apply_fixups` patches each dirty chained-fixup page in a single reusable page buffer and emits at most one write per dirty 4 KiB chunk, cutting kernel `Memory` lock acquisitions by ~40× on fixup-dense segments while leaving untouched pages unmaterialized.

3. **File-backed demand-paged mappings in `kernel/src/xnu.rs` and `kernel/src/xnu/arm64.rs`:**
   - Remove `MAX_FILE = 64 MiB`. `VfsFiles::open` wraps the opened VFS file in `VfsFile` (`Arc<FileSource>` via `FileSource::of(&file).backed(false)` plus `vfs.file_path` as `canonical_path`).
   - `map_images` maps every segment via `Memory::map_file` (`FileRef::window`) and `Memory::map_anonymous` using `Segment::plan(poly_vm::PAGE_SIZE)`. `apply_fixups` materializes private copies only for pages actually modified by relocations/binds; `protect_images` transitions `SG_READ_ONLY` (`__DATA_CONST`) to read-only.
   - `arm64::is_arm64_only` probes at most 4 KiB via `poly_a64_xnu::runnable_cpu_prefix`, and `arm64::prepare` maps arm64 segments file-backed via `poly_a64_xnu::load::load_with` planned on 4 KiB kernel pages (so any 4 KiB sub-pages past EOF up to a 16 KiB guest page boundary are demand-zero anonymous memory).

## Memory footprint (262 MiB framework dylib)

| Metric | Before (ADR 0237) | After (ADR 0265) |
|---|---|---|
| Maximum file size | 64 MiB (`MAX_FILE`, rejects 262 MiB) | Uncapped |
| Kernel heap during `link` + `prepare` | 262 MiB (whole file copy) | < 2 MiB (headers + `__LINKEDIT` export/fixup metadata; freed on return) |
| `__TEXT` (~220+ MiB) RAM at exec | 220+ MiB eagerly copied into anonymous frames | 0 bytes (demand-paged from shared page cache on first fault) |
| `__DATA_CONST` / `__DATA` RAM at exec | 100% eagerly copied | Only pages containing fixups/TLVs materialized; untouched pages demand-paged, BSS demand-zero |
| Fixup lock acquisitions (`Memory::write`) | 1 per pointer (~200k+ locks) | 1 per dirty 4 KiB page (~4–8k locks) |

## Verification

- `crates/poly-macho/tests/streaming.rs`: 300 MiB prefix validation, 600 MiB 64-bit universal slice selection, page-by-page `ChainedMetadata` + `PageFixups` parity with full-file walks, and `DyldInfo::from_streams` parity.
- `crates/poly-dyld/tests/streaming.rs`: 283 MiB synthetic framework (`262 MiB` `__TEXT` forbidden to read past page 0, `< 32 KiB` metadata heap and `< 32 KiB` total bytes read across `link` + `apply_fixups`), `Segment::plan` edge cases (partial final pages, BSS tails, `SG_READ_ONLY`, `rwx`, arm64 16 KiB segments on 4 KiB pages), byte-for-byte parity between `apply_fixups` and `fixups` across all x86-64/arm64/classic/chained fixtures, and bundle symlink resolution/deduplication.
- Existing `poly-macho`, `poly-dyld`, `poly-objc`, `poly-a64-xnu` host test suites, bare-metal kernel build, `clippy -D warnings`, and `cargo fmt --check`.
