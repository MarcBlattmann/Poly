# Roadmap

Everything Poly needs, in the order it has to be built. Each milestone only
depends on milestones above it. Tick a box (`- [x]`) when the milestone is
merged with tests; `cargo xtask coverage readme` turns this file into the
progress chart in the README (regenerated on `main` after every merge, ADR 0213:
do not commit its output in a pull request).

**Rules for this file**
- One line per milestone, written so a reviewer can say "done" or "not done".
- Phases are `## Phase N: Title`; milestones are `- [ ]` / `- [x]` lines.
- Add milestones where they belong in the order, not at the end.
- ⚖️ marks a decision the project owner must make before that milestone starts.

---

## Phase 0: Foundation

- [x] Repository layout, pinned toolchain, `cargo xtask` build/run/test driver
- [x] Kernel boots in QEMU via PVH, enters 64-bit long mode, higher-half kernel
- [x] Serial console logging, panic handler, QEMU exit codes for automated tests
- [x] GDT, TSS (double-fault stack), IDT with handlers for all CPU exceptions
- [x] Boot info parsing and normalised physical memory map, early frame allocator
- [x] Binary format detection (ELF / PE / Mach-O) and personality tag per process
- [x] System call routing to Linux / NT / XNU personalities (native error conventions)
- [x] Boot self-test on every boot, plus negative test (page fault is reported)
- [x] Coverage map seeded from Wine `.spec`, Linux syscall table, XNU syscall/trap tables
- [x] macOS framework API mapped from the SDK `.tbd` files (owner runs `tools/scripts/import-macos-sdk.sh` on a Mac)
- [x] Clean-room rules, architecture docs, ADRs, spec sheet template, CI

## Phase 1: Kernel core

The machinery every personality needs. Single CPU, kernel threads only.

- [x] Physical frame allocator for all RAM (buddy allocator), host-tested
- [x] Kernel page tables: direct map of all physical memory, drop the boot identity map
- [x] W^X for the kernel: text read-only + executable, data non-executable, guard pages
- [x] Kernel heap (slab + large allocations) so the kernel can use `alloc` (`Box`, `Vec`)
- [x] In-kernel test harness: unit tests that run inside QEMU and report per test
- [x] Symbolised kernel backtraces on panic; documented GDB workflow (`qemu -s`)
- [x] ACPI table parsing (RSDP, MADT, HPET, FADT); no AML interpreter yet
- [x] Interrupt controllers: local APIC + I/O APIC, legacy PIC masked
- [x] Time: TSC calibrated against HPET, monotonic clock, APIC timer interrupts
- [x] Kernel threads, context switching, preemptive round-robin scheduler
- [x] Synchronisation: interrupt-safe spinlocks, mutexes, wait queues, sleep/wakeup
- [x] PCI/PCIe enumeration (ECAM), MSI/MSI-X interrupts
- [x] virtio core (virtqueues) and virtio-blk driver: first real disk I/O
- [x] Block layer with request queue and buffer cache

## Phase 2: Kernel terminal

A terminal built into the kernel: a debug console on screen until user-mode
programs (and later the real desktop) exist. The drivers stay for good.

- [x] Display: QEMU standard VGA (Bochs VBE) linear framebuffer driver and mode setting
- [x] Drawing library: pixels, rectangles, a permissively licensed bitmap font, scrolling text grid
- [x] Keyboard: PS/2 (i8042) driver on interrupts, scancode decoding, US and Swiss German layouts
- [x] Kernel shell: line editor with history and completion, commands (help, mem, ps, lspci, disks, uptime, test, clear, reboot)
- [x] **Milestone:** the kernel boots into a full-screen terminal with a status bar, usable with the keyboard

## Phase 3: User space and the first Linux program

- [x] Per-process address spaces, switching on context switch (PCID where available)
- [x] User mode (ring 3) and the `syscall`/`sysret` entry path with per-CPU kernel stacks
- [x] Safe user-memory access (`copy_from_user` / `copy_to_user` with fault recovery)
- [x] Virtual memory areas, demand paging, page-fault handler for user space
- [x] VFS core: inodes, dentries, mounts, file descriptor tables, path lookup
- [x] Initial RAM disk (cpio) mounted as the root file system; tmpfs
- [x] ELF loader for static binaries: segments, initial stack, auxiliary vector
- [x] First Linux syscalls: `write`, `exit_group`, `brk`, `mmap`, `munmap`, `arch_prctl`
- [x] **Milestone:** a static Linux "hello world" runs and exits cleanly
- [x] Agent pipeline v0: Linux syscall tracer on a real Linux VM, spec agent, implementer agent (first unattended loop PR: `open`, MarcBlattmann/Poly#28)
- [x] Diff runner v0: same tests on real Linux and on Poly, results compared per test
- [x] Held-out test store outside this repo; hand-off logging in `specs/HANDOFF_LOG.md`

## Phase 4: Linux userland

- [x] Processes and threads: `clone`, `fork` (copy-on-write), `execve`, `exit`, `wait4`
- [x] Thread-local storage, `futex`, robust futex lists, `set_tid_address`
- [x] Signals: delivery, handlers, `sigaltstack`, `rt_sigreturn`, process groups
- [x] Pipes, `poll` / `select`, `epoll`, `eventfd`, `timerfd`, `signalfd`
- [x] Time syscalls and a vDSO (`clock_gettime` without a syscall)
- [x] Dynamic linking: glibc's own `ld.so` loads shared libraries unchanged
- [x] `/dev` (null, zero, random, urandom, tty, console), `/proc` (self, maps, status, cpuinfo), minimal `/sys`
- [x] TTY layer: line discipline, pseudo-terminals, job control
- [x] Users, groups, credentials, file permissions, `umask`
- [x] Persistent file system on virtio-blk (ext2), page cache and writeback
- [x] ext4 on the persistent disk (extents, journal)
- [x] **Milestone:** BusyBox shell boots as init and runs interactively
- [x] SMP: start all CPUs, per-CPU data, TLB shootdown, multi-core scheduler
- [x] Networking: virtio-net driver, own TCP/IP stack (IPv4, IPv6, TCP, UDP, ICMP)
- [x] Sockets: `AF_INET`, `AF_INET6`, `AF_UNIX` (incl. fd passing), `AF_NETLINK` basics
- [x] Linux namespaces / seccomp basics (needed by browsers' sandboxes)
- [x] **Milestone (proof of concept a):** a recorded trace of a simple Linux CLI app passes
- [x] bash, coreutils, Python and a C compiler run from the persistent disk

## Phase 5: NT personality and Windows console apps

- [x] Decided (ADR 0055): run apps' own copies of MSVC / DirectX redistributables; reimplement the most-needed ones later if needed
- [x] Windows test oracle VM, Windows API tracer, Wine conformance tests imported as spec seeds (oracle: a dedicated machine over SSH, ADR 0097; tracer: ADR 0090; Wine seeds: ADR 0097)
- [x] NT object manager: handles, object namespace (`\??`, `\Device`, `\BaseNamedObjects`), reference counts
- [x] NT memory services: sections, `NtAllocateVirtualMemory`, `NtMapViewOfSection`, protections
- [x] NT processes and threads, TEB/PEB, thread contexts, APCs (ADR 0065)
- [x] NT synchronisation: events, mutants, semaphores, timers, `NtWaitForMultipleObjects` (ADR 0065)
- [x] NT file I/O: case-insensitive lookup, drive letters, share modes, byte-range locks, IRP-style async I/O (ADR 0067)
- [x] Structured exception handling: kernel-to-user exception dispatch, unwinding (ADR 0068)
- [x] Registry: hive storage, `NtOpenKey` family, default system hives
- [x] Our `ntdll`: PE loader (imports, relocations, TLS, delay-load), heap, `Rtl*`, loader lock (ADR 0071)
- [x] Our `kernelbase` / `kernel32`: files, processes, threads, memory, synchronisation, errors (ADR 0079: two slices, processes, TLS/FLS, code pages, file mappings, condition variables; ADR 0089: handle inheritance, `STARTUPINFO` and its standard handles, `CREATE_SUSPENDED` in `CreateProcessW`)
- [x] C runtime: `ucrtbase` + `api-ms-win-crt-*` and `msvcrt` (versioned runtimes come with the apps, ADR 0055) (first slice ADR 0084; math, `setjmp`/`longjmp` and positional `printf` ADR 0092; files, processes, pipes, wildcard `argv` and console I/O ADR 0093; locales and multibyte code pages ADR 0094; C++ exceptions in `msvcrt` ADR 0099)
- [x] `advapi32` basics: registry API, security descriptors, tokens (single user) (ADR 0083)
- [x] Console: our console host, `AllocConsole`, `ReadConsole` / `WriteConsole`, standard handles (ADR 0080)
- [x] Windows file system layout: `C:\Windows`, `System32`, `Program Files`, user profile (ADR 0073)
- [x] **Milestone (proof of concept b):** 7-Zip command line (`7z.exe`) passes its full recorded trace (ADR 0087: the x64 `7za.exe` binds every import and runs usage, `i`, `a`, `t` and `x` on Poly; ADR 0088/0101: all 16 steps of the scenario recorded on Windows match, exit codes, output and files, a required check; ADR 0110: the scenario's API trace recorded on Windows and committed, compared per step by the `wintrace` boot group; ADR 0114: all 15 steps without a divergence, `TRACE_REQUIRED`, a required check)
- [x] Winsock (`ws2_32`) on our sockets; `winhttp` / `wininet` basics (ADR 0095)
- [x] Cryptography: `bcrypt`, `crypt32` certificate stores (needed by almost every networked app) (ADR 0096)
- [x] Git for Windows: its `sh` and `git` (`--version`, `init`, `config`, `add`, `commit`, `log --stat`) run on the MSYS2 runtime (ADR 0194, boot group `git-win`)
- [x] Our own `vcruntime140` and `vcruntime140_1` (ADR 0199, taking up ADR 0055's fallback; FH4, RTTI and `type_info::name` from spec-vcrt-1)
- [x] Our own `msvcp140` and siblings, in the order of the names apps import (ADR 0199; threads, time, throw helpers, `_Lockit`, error categories, `locale` / `_Locinfo`, `ctype` / `num_get` / `num_put`, `ios_base` / `basic_streambuf` / `basic_ios` / `basic_istream` / `basic_ostream` / `basic_iostream` / `cin` / `cout` / `cerr` / `clog`, and `msvcp140_1` `std::pmr` default resources)

## Phase 6: Graphics, input, audio and the desktop

- [x] ⚖️ Decided (owner): per-window menus for every app; Mac apps' menu bars are drawn under Poly's neutral title bar, the top ridge stays a status strip (ADR 0107)
- [x] ⚖️ Decided (owner, ADR 0106): one neutral frame drawn by Poly for every app (server-side decorations), not native frames per app; apps that ask to draw their own (Chromium) get none (ADR 0144)
- [x] virtio-gpu driver: modesetting and 2D framebuffer
- [x] Input: virtio-input / PS/2 keyboard and mouse, input event layer, keymaps
- [x] Kernel GPU interface compatible with Linux DRM/KMS so Mesa runs unchanged (ADR 0108, ADR 0115: kmscube renders with Mesa's kms_swrast on `/dev/dri/card0`, boot group `mesa`)
- [x] 3D acceleration: virtio-gpu with Venus (Vulkan) / virgl (OpenGL) through Mesa (ADR 0119: unmodified Mesa's virgl renders `eglinfo`, `gl-readback` and `kmscube` on QEMU's `virtio-gpu-gl-pci`; Venus runs `vulkaninfo` and `vk-clear` on QEMU 9.2's `venus=on`; boot group `virgl`, skipped where the host has no render node)
- [x] Audio: virtio-sound (then Intel HDA) driver, audio server, ALSA-compatible interface
- [x] Compositor: Wayland server, surface composition, HiDPI scaling, vsync (ADR 0106, 0107, 0116)
- [x] Shell: launcher, window management, notifications, settings (own non-glass design) (ADR 0107, ADR 0117)
- [x] Compositor exposes the content behind each window (needed later for Liquid Glass) (ADR 0116)
- [x] XWayland for X11 apps (ADR 0118)
- [x] Fonts: font store, rasterisation, fontconfig-compatible discovery
- [x] ⚖️ Decided (owner, ADR 0124): the desktop becomes native Poly user space, looks 1:1 like Alpine Shell (its assets reused), and everything that ships builds on Windows and Linux hosts
- [x] Native user space: Poly's own system call interface and a Rust runtime; a native program, linked by `rust-lld`, builds on Windows and Linux and runs on Poly (boot test) (ADR 0125: ELF programs with Poly's ABI note run in the native personality; handles are the kernel's shared open files; `poly-rt` with `poly-heap` as its allocator; `/bin/native-hello` prints, allocates, keeps time, uses files and spawns native and Linux children; boot group `native`, passing on Windows and Linux hosts)
- [x] The desktop (compositor, shell, notifications, settings) runs as native Poly processes; Linux apps' Wayland and X11 windows still reach it (the desktop and toolkits boot groups pass) (ADR 0126: ABI version 2 with sockets, handle passing, mappings, memory objects, process handles; `poly-compositor` and `notify-send` are native programs, Linux programs may `execve` them; boot groups `wayland`, `wayland-kms`, `desktop`, `desktop-shell`, `xwayland` and `toolkits` pass)
- [x] The shell looks 1:1 like Alpine Shell: ridge with panels extending from it, centred launcher, notifications at the top right, settings window, its fonts, icons, colours, soft shadows and blur (screenshots match Alpine Shell's references) (ADR 0127: surfaces hanging from the ridge, Alpine's fonts, Lucide icons and tokens, light and dark themes, the settings app in its current layout; compared with the live Alpine Shell and its screenshots, only intended differences left)
- [x] `cargo xtask desktop` builds and boots the desktop on a Windows host as well as on Linux (ADR 0126: the glibc build is gone, the C test clients are optional in its image)
- [x] **Milestone:** GTK and Qt apps run; VLC plays a video with sound (ADR 0120, 0123: GTK 3, GTK 4 and Qt 6 apps from the launcher, clicked and typed into; `cvlc` plays the test video with its sound through ALSA; VLC's Qt interface through Xwayland shows it; boot group `toolkits`)
- [x] Files: Poly's own file explorer (native, Alpine look; its browsing core later the shared file picker) (owner request, 2026-11-02) (ADR 0134: `/bin/poly-files` over `poly-files`, the UI-free browsing core with places, MIME, open-with, file operations and the freedesktop trash; boot group `desktop-apps`)
- [x] Terminal: Poly's own terminal emulator (native, Alpine look) (owner request, 2026-11-02) (ADR 0134: `/bin/poly-terminal` on a Linux-personality pty with the user's shell and job control, `poly-vt`'s VT/xterm emulation in Geist Mono; boot group `desktop-apps`)
- [ ] **Milestone:** Chromium (the Linux build) runs on the desktop with its sandbox enabled: opens pages, renders, takes input (owner request, 2026-11-02)

## Phase 7: Windows GUI apps

- [ ] win32k services: windows, message queues, input routing, hooks, timers
- [ ] `user32`: window classes, messages, dialogs, menus, clipboard, DPI awareness
- [ ] `gdi32`: device contexts, bitmaps, regions, text output; surfaces handed to the compositor
- [ ] Native look: `uxtheme` visual styles, `comctl32` common controls matching real Windows
- [ ] Text: DirectWrite, GDI font mapping, Uniscribe / complex scripts
- [ ] COM runtime: `combase` / `ole32`, apartments, marshalling, RPC, `oleaut32` automation
- [ ] Shell: `shell32` / `shlwapi`, known folders, file open/save dialogs
- [ ] Graphics: DXGI, Direct3D 11 on Vulkan, Direct2D; then Direct3D 12
- [ ] Audio: MMDevice / WASAPI and `winmm` on our audio server
- [ ] Security model: tokens, ACLs, integrity levels, job objects, restricted tokens (Chrome sandbox)
- [ ] Services: service control manager, scheduled tasks, Windows event log
- [ ] **Milestone:** Notepad++ and the 7-Zip GUI run with native-looking controls
- [ ] **Milestone:** Paint.NET (.NET desktop) and VS Code (Electron) run
- [x] Chrome for Windows runs headless with its sandbox and GPU off: the unmodified browser loads a page and prints it (stage 1 of the ladder; boot group `chrome-win`, a required check) (ADR 0155, 0169, 0189)
- [x] Chrome for Windows in its own window with its sandbox and GPU off: it paints its page, survives its component updater and loads an address typed into its address bar (stage 3; the window check of boot group `chrome-win`); run by hand it browses http and https sites over the network (stage 4) (ADR 0190, 0195, 0207, 0209)
- [ ] Chrome for Windows with its GPU on: a software Direct3D 11 device, so the GPU process settles on its first start (stage 5; specs from PR #270)
- [ ] **Milestone:** Chrome runs with its sandbox enabled

## Phase 8: Integration bridges

- [x] Shared clipboard across Linux, Windows and macOS formats (`poly-bridge`, wired into `poly-compositor`, `poly-appkit`, and the Windows/macOS window bridges with unit tests)
- [x] Drag and drop between app worlds (`poly-bridge`, wired into `poly-compositor`, `poly-appkit`, and the Windows/macOS window bridges with unit tests)
- [ ] One file picker for every app world, mapped to each OS's path conventions
- [ ] Unified notifications, app launcher entries and file associations
- [ ] A preinstalled browser (Chromium) downloads and installs Linux and Windows apps, which then appear in the launcher
- [ ] What Linux package formats need from the kernel: squashfs, loop devices, `/dev/fuse`, overlayfs, user/mount/PID/network namespaces with `pivot_root` and `setns`, seccomp filters (ADR 0132)
- [ ] One installer for every Linux package format, as on macOS or Windows: opening a downloaded package shows what it is and installs it with one click; it appears in the launcher, updates through its own channel and uninstalls from the launcher or Settings (ADR 0132)
- [x] ⚖️ Decided (owner, 2026-11-15): no FUSE-free path for AppImages; they install and run through FUSE as on Linux (PR #221, ADR 0132)
- [x] An installed Linux app uninstalls from Files' Applications (a confirmation window, Debian's own `apt-get remove` and `autoremove`; Poly's own apps and the base root stay) and an AppImage installs from a double click (run or install, read without running it, in the launcher and Applications, uninstalled again), started the runtime's normal way from its FUSE mount (extracting only where there is no FUSE) (ADR 0180)
- [x] ⚖️ Decided (owner, ADR 0132): `.deb` installs go into Debian stable or Ubuntu LTS bases (chosen from the package's dependencies), `.rpm` into a Fedora base
- [x] `.deb` packages install with their dependencies and maintainer scripts (the distribution's own `apt` and `dpkg` in a shared base root) (ADR 0132; ADR 0173: the Debian base, which is the desktop's root disk; a downloaded package opened from Chromium or Files, Poly's installer, the app in the launcher)
- [ ] An Ubuntu LTS base for `.deb` packages built for Ubuntu, chosen from the package's dependencies (ADR 0132)
- [ ] `.rpm` packages install with their dependencies (`dnf` and `rpm` in a shared base root) (ADR 0132)
- [ ] Flatpak: Flathub apps install and run sandboxed (`flatpak` and `bubblewrap` unchanged; the desktop portals answered by Poly's shell) (ADR 0132)
- [x] ⚖️ Decided (owner, ADR 0132): no Snap support; apps shipped as snaps are installed from Flathub or their `.deb`/`.rpm` instead
- [x] Windows installers (`.exe`, `.msi`), and later macOS `.dmg` and `.pkg`, go through the same installer (ADR 0132; ADR 0230: `.exe` shown from PE resources and run with launcher/uninstall integration; `.msi` Feature/Registry/UninstallEntry tables and shared install/uninstall engine in `poly-pkg`; pure-Rust `.pkg` XAR/PBZX and `.dmg` UDIF/HFS+ engine in `poly-mac-pkg`, all wired into `poly-installer-app` with unit tests)
- [ ] Shared fonts, HiDPI settings, keyboard layouts and input methods (IME)
- [ ] One user home visible as `~`, `C:\Users\<name>` and `/Users/<name>`

## Phase 9: XNU personality and macOS foundations

- [x] ⚖️ Decided (owner, ADR 0151): both: an arm64 → x86-64 translator first (arm64-only Mac apps on x86 PCs), and an aarch64 kernel port as groundwork
- [x] arm64 translator: A64 decoder and reference interpreter (integer, branches, loads and stores, flags, a SIMD/FP subset), checked against `qemu-aarch64` as a black box (ADR 0152)
- [x] Mach-O reader: fat and thin files, load commands, symbols, dylib dependencies, chained fixups, classic rebase and bind, robust against corrupt files (ADR 0153)
- [x] aarch64 port groundwork: a boot stub on QEMU `virt` (PL011 serial, self-test) built and booted in CI (ADR 0154)
- [ ] aarch64 port groundwork: the kernel's x86-64 code behind `crate::arch`, so a second architecture plugs in (ADR 0151)
- [x] macOS test oracle (licensed Mac); extend the framework map with Objective-C methods and Swift API (ADR 0182, ADR 0187)
- [x] Mach-O loading and our own `dyld` (shared cache optional, chained fixups) (ADR 0237)
- [ ] Mach core: tasks, threads, ports, port rights, messages, Mach VM
- [ ] BSD layer: XNU syscalls, `kqueue`, `posix_spawn`, signals with Darwin semantics
- [x] arm64 translator: block JIT to x86-64 on the shared decoder, the arm64 system call convention in the XNU personality, 16 KiB pages, `MAP_JIT` and code cache invalidation; arm64-only command-line programs run on x86 PCs (ADR 0151, ADR 0239; ADR 0257: a translated XNU process, static and dynamically linked arm64 programs on our stand-in libSystem)
- [ ] File system semantics: case-insensitive APFS behaviour, extended attributes, resource forks
- [ ] `libSystem`: libc, `libpthread` (incl. workqueues), `libdispatch` (GCD), `libxpc`
- [ ] Objective-C runtime (`libobjc`) and Swift runtime
- [ ] System daemons: `launchd`, XPC services, preferences (`cfprefsd`), `notifyd`
- [ ] CoreFoundation, Foundation, Security framework, keychain
- [ ] Networking: CFNetwork, Network.framework on our sockets
- [ ] **Milestone:** macOS command-line tools run (Swift and Objective-C)

## Phase 10: macOS GUI apps and Liquid Glass

- [ ] Window server: Quartz / CoreGraphics windows composited by our compositor, menu bars drawn in-window (owner decision, ADR 0107)
- [ ] Core Text and font rendering matching macOS
- [ ] Core Animation: layer tree, implicit animations, timing curves
- [ ] Metal on Vulkan; Core Image
- [ ] AppKit: windows, views, controls, menus, event handling, accessibility
- [ ] SwiftUI on our AppKit / Core Animation
- [ ] Liquid Glass: materials, blur, refraction, sampling the content behind the window
- [ ] Visual fidelity runner: noise-floor calibration, exact layout checks, perceptual checks
- [ ] Audio: Core Audio / AVFoundation on our audio server
- [ ] **Milestone:** a native AppKit app and a SwiftUI app match the real Mac within the noise floor

## Phase 11: Real hardware

- [ ] UEFI boot (own loader or Limine) producing the same `BootInfo` as PVH
- [ ] ACPI AML interpreter, power buttons, battery, thermal, suspend/resume
- [ ] NVMe storage, xHCI USB with HID (keyboard, mouse, touchpad)
- [ ] GPU driver for the chosen laptop (Intel or AMD), display output and 3D
- [ ] Wi-Fi, Bluetooth, laptop audio codec, backlight, webcam
- [ ] Installer, disk encryption, updates
- [ ] **Milestone:** Poly runs as the only OS on one real laptop for a full workday

## Phase 12: Desktop choice and the lean OS installer

Planned, not current (owner request, 2026-11-20). The user picks Poly's own desktop (the default),
GNOME or KDE Plasma at install time and at login. The detailed plan and the survey behind these items
are in `docs/desktop-sessions-plan.md`. The survey found that Debian's Mutter already runs as a window
on Poly's desktop, and that weston on Poly's DRM/KMS gets as far as input.

- [ ] udev for foreign desktops: the kernel's uevent netlink socket, `/sys/class/input` and its attributes, Debian's `systemd-udevd` filling the udev database (weston on DRM with keyboard and mouse, boot test)
- [ ] Seat and VT semantics: `/dev/tty0` and more VTs, VT switching ioctls, DRM master handed over and taken back on a switch, the DRM cursor (weston and sway on stock seatd)
- [ ] Login plumbing in the Debian base: the system D-Bus, a logind (elogind or systemd-logind), cgroup v2, PAM sessions and polkit (KWin and Mutter start on DRM from a logind session)
- [ ] A minimal KDE Plasma session starts on Poly (with PipeWire, the XDG desktop portals and a NetworkManager stand-in where it needs them)
- [ ] A minimal GNOME session starts on Poly (with `systemd --user` or its replacement, and the same services)
- [x] Session choice: Poly's own login screen lists the users and the installed sessions (Poly is the default, GNOME, KDE Plasma); desktops are added and removed from Settings (`poly-greeter`, `poly-session`, `poly-shell` Settings → Desktop, with `session_flow_e2e` and `session_handoff_e2e` tests)
- [x] ⚖️ Decided (owner, 2026-11-20): the desktop is quickly swappable later, never by reinstalling: the chosen desktops stay installed side by side
- [x] Quick switch: Settings → Desktop → Switch now logs out and straight back into the other desktop within seconds, without asking for the password again; each desktop keeps its own settings, while keyboard, language, time zone and scale follow the user (`poly-session`, `prefs_sync.rs`, `poly-greeter`, `poly-shell`, with host and E2E tests)
- [ ] Session restore across a switch: the apps that were open come back where they support it (Poly's list of open apps, the desktops' own restore, `RegisterApplicationRestart` for Windows apps)
- [ ] Live switch for Poly's own apps: Windows (and later macOS) apps keep running through a switch and their windows move to the new desktop, like a remote-desktop reconnect (Linux apps cannot be carried over; they restart through session restore)
- [ ] Windows (and later macOS) apps under a foreign desktop: a bridge shows each window as a Wayland window of GNOME's or Plasma's compositor, with input, focus, popups and its frame
- [ ] Poly's features under a foreign desktop: launcher entries for Windows apps, Poly's installer opens `.deb`/`.rpm`/AppImage/`.exe`/`.msi` from the foreign file manager, notifications and tray icons through D-Bus
- [ ] Real user accounts: the user made at install logs in, the desktop and apps run as that user (not root), and the Windows side's profile follows the name
- [ ] One language and keyboard setting for everything: locale, the shell, the console, X11 and foreign desktops, the Windows side
- [ ] Desktops and browsers install into a root from pinned package sets, offline from the install medium or downloaded (Chromium is preinstalled; Firefox and Google Chrome on request); Settings → Desktop and Default apps use the same path
- [x] ⚖️ Decided (owner, 2026-11-20): the OS installer works like Windows' setup but asks only six things (language and keyboard, disk, user and password, desktop with Poly as the default, default browser, finish); no telemetry, account or ad pages; everything else has defaults that Settings changes later
- [ ] The lean OS installer in those six steps, on Phase 11's disk and UEFI boot: GPT, EFI partition and ext4 root, the chosen desktop and browser installed, the first boot logs the new user straight into the chosen desktop
- [ ] **Milestone:** the same Poly install logs into Poly's desktop, GNOME and KDE Plasma in turn, and Windows and Linux apps run in each

## Ongoing (every phase)

- Security hardening and fuzzing of every parser and syscall
- Performance work guided by real app traces
- New app traces turn into work items at the top of the queue
- Keeping up with new Windows and macOS releases (the coverage map is a treadmill)
