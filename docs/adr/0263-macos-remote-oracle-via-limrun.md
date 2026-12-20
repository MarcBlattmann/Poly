# 0263: Remote macOS test oracle via ephemeral Limrun cloud macOS VMs (`mac remote`)

**Status:** Accepted. Builds on [ADR 0182](0182-macos-test-oracle.md) (the macOS test oracle: C tests, `poly-macho` executable checks, `poly-macbuild/1`, `poly-macrun/1`, `macos.json`) and follows the remote-oracle pattern of [ADR 0097](0097-oracle-machine-over-ssh-and-wine-test-seeds.md) (`win remote`).

## Context

[ADR 0182](0182-macos-test-oracle.md) established the macOS test oracle (`mac build`, `mac run`, `mac show`), but running it required a local Apple silicon Mac with Xcode installed—and the owner's Mac did not have Rosetta 2 installed, leaving recorded `macos.json` files with `arm64` results only while Poly's XNU personality targets both `x86_64` and `arm64`.

Spec agents working on Windows and Linux hosts need a fast, unattended way to compile and execute macOS test batches on real licensed macOS for **both `x86_64` (via Rosetta 2) and `arm64`**, producing verified `poly-macrun/1` recordings without maintaining an always-on Mac or leaving cloud VMs idling.

## Decision

Add **`cargo xtask pipeline mac remote`** (`tools/pipeline/src/mac_remote.rs`) backed by ephemeral Limrun cloud macOS VMs:

```sh
cargo xtask pipeline mac remote [--limrun] [--snapshot poly-macos-oracle]
    [--jurisdiction us|eu] [--tests-dir DIR]... [--tests a,b]
    [--runs 3] [--timeout 10] [--record] [--keep-bin] [--out FILE]
```

### Ephemeral VM lifecycle and zero-leak cleanup

1. **Local packaging first**: before creating any VM, `mac remote` collects matching test sources (`mac::collect`), `tests/macos/include/*`, any fonts declared with `poly-mac: fonts`, and an embedded POSIX C runner (`runner.c`) into a single deterministic POSIX `ustar` archive (`bundle.tar`), normalizing CRLF to LF on `.c`/`.h` sources so Windows checkouts hash and build identically to Unix checkouts.
2. **Fast snapshot restore**: creates an ephemeral VM with:
   ```sh
   lim macos create --no-daemon --json --no-open \
     --inactivity-timeout 5m --hard-timeout 15m \
     --snapshot-restore-keys poly-macos-oracle \
     --display-name poly-macos-oracle
   ```
   - The pre-built `poly-macos-oracle` disk snapshot (`macOS 27.2.1`, build `26B131`, Apple clang `21.0.0`, `MacOSX27.2.sdk`) restores in ~11–15 seconds.
   - `--snapshot-key` is intentionally never passed on normal oracle runs so VM deletion does not spend time publishing a modified snapshot.
   - The exact instance ID is parsed from `--json` output and passed explicitly (`--id <id>`) to every subsequent command, so parallel runs in separate worktrees never collide.
3. **Windows and Linux CLI compatibility**: invokes `lim.cmd` on Windows and `lim` on Unix, always passes `--no-daemon` (avoiding background WebSocket daemon timeouts on Windows), and pushes a self-contained LF POSIX `/bin/sh` script (`run.sh`) via `lim macos push-file` invoked as `lim macos run --no-daemon --id <id> -- /bin/sh /tmp/poly-mac-<tag>/run.sh` (avoiding `.cmd` shell-quoting mangling).
4. **Remote build and execution**: inside the VM, `run.sh` compiles `runner.c` once with Apple clang, ensures Rosetta 2 is active (`arch -x86_64 /usr/bin/true || /usr/sbin/softwareupdate --install-rosetta --agree-to-license`, because Limrun disk snapshots do not persist `/Library/Apple/usr/libexec/oah`), compiles every test for both `x86_64` and `arm64` using the exact same `mac::CFLAGS` and `mac::compile_extra_flags` (`Imports` directives, framework/ObjC/ARC flags, `ZERO_AR_DATE=1`, `-ffile-prefix-map`) as local `mac build`, runs each executable `--runs` times in a fresh scratch directory (empty environment, `/dev/null` stdin, requested fonts copied in, monotonic timeout with process-group kill, `EBADARCH` detection, lossless raw stdout/stderr capture), and packs the built binaries, observations, and `sw_vers`/`uname`/clang/SDK metadata into a single `out.tar` (`COPYFILE_DISABLE=1 tar --format ustar`).
5. **Immediate verified deletion via Drop guard**: immediately after `lim macos pull` fetches `out.tar`, `InstanceGuard::delete_now` deletes the VM (`lim macos delete --no-daemon <id>`, retrying once on transient failure) before any local verification or file writing. If any step returns an error or panics, `InstanceGuard`'s `Drop` implementation deletes the VM automatically; `--inactivity-timeout 5m --hard-timeout 15m` provide a server-side backstop.
6. **Local verification and recording**: locally on the host, `mac remote` unpacks `out.tar`, verifies every `x86_64` and `arm64` Mach-O executable with `mac::check_executable` (`poly-macho`), writes `target/pipeline/macos/bin/<arch>/<test>` + `target/pipeline/macos/bin/manifest.json` (`poly-macbuild/1`), writes `target/pipeline/macos/results/macos-<stamp>.json` (`poly-macrun/1`), and with `--record` merges recordable results into each test directory's `macos.json` via `mac::merge_recording`.

### Clean-room guard

`mac remote` observes real macOS and refuses `POLY_ROLE=implementer` through `oracle_guard("mac remote")` before creating any VM or invoking `lim` (CLEAN_ROOM.md). Authentication uses `LIM_API_KEY` (or `lim login`), which is never printed or logged by the tool.

## Verification

First live end-to-end run from a Windows host (`cargo xtask pipeline mac remote --limrun --tests hello`, snapshot `poly-macos-oracle`, macOS `27.2.1` build `26B131`, Darwin `27.2.0`, Apple clang `21.0.0`, `macOS SDK 27.2`):
- VM ready in `11.2s`, deleted immediately after pulling `out.tar` (`lim macos list --no-daemon --json` returned `[]`).
- Both `arm64` and `x86_64` (via Rosetta 2) compiled reproducibly across separate ephemeral VMs (identical SHA-256 digests), passed local `poly-macho` verification (`mac::check_executable`), ran 3 times each with `exit 0` and `stable: true`, and matched the LF-normalized `source_sha256` recorded in `tests/macos/macos.json`.

## Consequences

- Spec agents on Windows and Linux hosts can compile, run (both `x86_64` via Rosetta 2 and `arm64`), verify, and record `macos.json` on real macOS with zero idle VM minutes.
- Local `mac build` and remote `mac remote` share `mac::CFLAGS`, `mac::compile_extra_flags`, `mac::check_executable`, `mac::summarize`, and `mac::merge_recording` as a single source of truth.
- New: `tools/pipeline/src/mac_remote.rs` (Limrun CLI client, `InstanceGuard`, pure-Rust POSIX `ustar` writer/reader, embedded `POLY_MAC_RUNNER_C`, bundle/script builders, output parser, and host unit tests).
