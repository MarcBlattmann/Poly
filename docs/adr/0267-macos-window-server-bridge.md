# 0267: macOS Window Server bridge connecting AppKit (`NSWindow`) to `poly-compositor`

**Status:** Accepted. Phase 10 Step 1 (groundwork for macOS GUI apps and windowed Chrome for macOS). Builds on [ADR 0106](0106-wayland-server-core-and-software-compositor.md) (one neutral server-side frame drawn by Poly for every app), [ADR 0107](0107-desktop-fbdev-input-routing-and-shell.md) (macOS menu bars drawn as a strip under Poly's neutral title bar; no global menu bar), [ADR 0126](0126-the-desktop-on-the-native-runtime.md) (native `poly-compositor`), and [ADR 0224](0224-nt-windows-hand-their-frames-to-the-compositor-as-sections.md) (foreign window sources submitting shared-memory buffers and damage rectangles to the compositor).

## Context

Poly now ships clean-room `AppKit.framework`, `QuartzCore.framework`, `CoreGraphics.framework`, and `IOSurface.framework` shims backed by `#![no_std]` host-testable crates (`poly-appkit`, `poly-cg`, `poly-iosurface`). However, `NSWindow` and `NSApplication` had no path to open surfaces, submit backing pixels, or receive keyboard, pointer, focus, resize, and close events from Poly's native compositor.

Linux clients connect over Wayland (`wayland-0`), X11 clients go through Xwayland, and Windows clients arrive from win32k over `/dev/win32k` (`win32::OWNER_TAG = 1 << 62`). On macOS, `AppKit` talks to a user-space window server rather than a kernel win32k subsystem, and `poly-compositor` already exposes `Server::adopt_internal_window` and `InternalEvent` for foreign window sources.

## Decision

### 1. Host-testable protocol and client in `crates/poly-appkit/src/window_server.rs`

Add a zero-dependency, `#![no_std]` + `alloc` module defining the macOS Window Server bridge protocol and client:

- **Wire format**: little-endian `kind: u16`, `length: u16` framing matching `poly-win32k::link`, with a streaming decoder (`Stream<R>`) that skips unknown record kinds for forward compatibility.
- **Default socket**: `$XDG_RUNTIME_DIR/poly-macos-ws` (or `$POLY_MACOS_WS`), mirroring `wayland-0`.
- **Client → Compositor (`ToCompositor`, `0x0001..`)**: `Hello`, `CreateSurface`, `SetGeometry`, `SetTitle`, `SetVisible`, `AttachBuffer` (paired with an out-of-band shared-memory offer), `CommitDamage`, `SetCursor`, `SetMenuBar` (per-window menu bar titles per ADR 0107), and `DestroySurface`.
- **Compositor → Client (`FromCompositor`, `0x8001..`)**: `Welcome`, `PointerMotion`, `PointerButton`, `PointerLeave`, `Scroll`, `Key`, `Focus`, `CloseRequested`, `Resize`, and `BufferReleased`.
- **Backing store & pixel conversion (`BackingStore`)**: top-down 32-bit `Bgrx8888` / `Bgra8888` buffers matching the compositor's native layout, with clamped partial-damage `blit_from` conversion from `CGBitmapContext` and `IOSurface` source layouts (`BGRA8888`, `RGBA8888`, `ARGB8888`, premultiplied or opaque).
- **Coordinate conversion**: converts between AppKit bottom-left screen/window coordinates in points and Poly top-left output/surface coordinates in logical pixels (`appkit_content_to_poly_geometry`, `poly_point_to_appkit_window`, `appkit_dirty_rect_to_backing`).
- **Frame policy (ADR 0106)**: titled windows without `NSWindowStyleMaskFullSizeContentView` request `framed: true` so Poly draws its neutral title bar above their content area; borderless and full-size-content-view windows request `framed: false`.
- **Input translation (`InputState`)**: translates evdev mouse buttons, pointer motion (emitting `*MouseDragged` while held), scroll wheel, leave, and keyboard events (including modifier tracking into `NSEventModifierFlags` / `FlagsChanged` and HIToolbox virtual key codes) into `NSEvent`s queued into `Application::post_event`.
- **Transport abstraction (`Transport`)**: decouples protocol logic from OS IPC (`NullTransport` for standalone/pre-socket execution; in-memory transports for full round-trip host unit tests).

### 2. Compositor hook in `userland/poly-compositor/src/macos.rs`

Add `MacOsSurfaces` (pure `#![no_std]`, host-tested) and `MacOsLink` (Unix-socket listener in `--desktop` mode):

- Uses `OWNER_TAG = 1 << 61`, completely disjoint from Wayland client IDs and Windows' `win32::OWNER_TAG` (`1 << 62`).
- Keys surfaces by `(client_id, surface_id)` so multiple macOS processes coexist without ID collisions, and disconnecting one client leaves all other clients' windows intact.
- Copies damaged rows into the scene's content buffer on `CommitDamage` (never reading client memory during scene composition, matching ADR 0106).
- Adopts newly visible macOS windows via `server.adopt_internal_window(w, "macos", true)`, tracks per-window menu bar titles (ADR 0107), forwards `InternalEvent`s belonging to macOS windows back to the owning client, and emits `Focus` and `Resize` updates.
- Leaves Wayland, XWayland, and Windows `win32k` routing unchanged: in the compositor's `d.foreign` loop, macOS consumes events for `macos::OWNER_TAG` windows and everything else continues to `winlink`.

### 3. Thin shim wiring in `personalities/xnu/appkit/src/lib.rs`

Store `WindowServerBridge`, per-window `BackingStore`, and `NSEvent` object mappings inside `AppKitState`, wiring existing and newly added Objective-C instance methods (`NSApplication`: `finishLaunching`, `currentEvent`, `postEvent:atStart:`, `sendEvent:`, `nextEventMatchingMask:untilDate:inMode:dequeue:`; `NSWindow`: `initWithContentRect:styleMask:backing:defer:`, `setContentSize:`, `setFrameOrigin:`, `setFrame:display:`, `flushWindow`, `displayIfNeeded`, `makeKeyAndOrderFront:`, `orderFront:`, `orderBack:`, `orderOut:`, `orderWindow:relativeTo:`, `close`; `NSView`: `displayIfNeeded`). No new linker symbols are added to `exports/AppKit.txt`.

## Consequences

- The entire `NSWindow` open → pixel draw → compositor commit → render → input injection → `NSEvent` delivery → resize → close round-trip is implemented and tested on the host without touching the kernel.
- **Not done yet (next slices):**
  - BSD Unix domain socket / `SCM_RIGHTS` syscalls (`socket`, `connect`, `sendmsg`, `recvmsg`) in `personalities/xnu/src/bsd.rs` and `personalities/xnu/libsystem` so `AppKit.framework` replaces `NullTransport` with a live socket transport inside XNU processes.
  - Rendering `SetMenuBar` titles as an in-window strip under Poly's neutral title bar (ADR 0107).
  - Real `IOSurface` / Core Animation layer composition directly onto compositor layers (ADR 0224 style zero-copy mapping).
  - Full macOS keyboard layout / dead-key translation via `poly-input::layout` instead of the initial US-ASCII table.
