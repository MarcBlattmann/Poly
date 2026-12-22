//! The records of Poly's win32k system call `PolyUserCall` (ADR 0128):
//! `user32.dll` encodes a [`Request`], the NT personality decodes it, runs
//! it against the session's [`crate::wm::Wm`] and encodes the [`Reply`].
//! Window procedures never run in the kernel: what needs them (sending a
//! message, the creation sequence) is driven by `user32` with requests in
//! between ([`crate::user`]).
//!
//! Handles are the 32-bit values `user32` hands out (`HWND`s, lower 32
//! bits significant); pointers (window procedures, `HINSTANCE`s, brushes)
//! are opaque 64-bit values the kernel only stores and returns.

use crate::frame::Rect;
use crate::wire::{Reader, SmallBuf, Wire};
use alloc::vec::Vec;

impl Wire for Rect {
    #[inline]
    fn put(&self, out: &mut SmallBuf) {
        self.left.put(out);
        self.top.put(out);
        self.right.put(out);
        self.bottom.put(out);
    }
    fn get(r: &mut Reader<'_>) -> Option<Self> {
        Some(Rect { left: i32::get(r)?, top: i32::get(r)?, right: i32::get(r)?, bottom: i32::get(r)? })
    }
}

crate::wire_enum! {
    /// A window class named by its atom or its name.
    pub enum ClassRef {
        1 => Atom { atom: u16 },
        2 => Name { name: Vec<u16> },
    }
}

impl Default for ClassRef {
    fn default() -> Self {
        ClassRef::Atom { atom: 0 }
    }
}

crate::wire_struct! {
    /// What `RegisterClassExW` registers.
    pub struct ClassSpec {
        pub name: Vec<u16>,
        pub style: u32,
        pub wndproc: u64,
        pub cls_extra: i32,
        pub wnd_extra: i32,
        pub instance: u64,
        pub icon: u64,
        pub cursor: u64,
        pub brush: u64,
        pub menu_name: u64,
        pub icon_sm: u64,
        pub unicode: bool,
    }
}

crate::wire_struct! {
    /// A registered class as `GetClassInfoExW` reports it.
    pub struct ClassInfo {
        pub atom: u16,
        pub name: Vec<u16>,
        pub style: u32,
        pub wndproc: u64,
        pub cls_extra: i32,
        pub wnd_extra: i32,
        pub instance: u64,
        pub icon: u64,
        pub cursor: u64,
        pub brush: u64,
        pub menu_name: u64,
        pub icon_sm: u64,
    }
}

crate::wire_struct! {
    /// What `CreateWindowExW` asks for (sizes as given).
    pub struct CreateSpec {
        pub ex_style: u32,
        pub class: ClassRef,
        pub style: u32,
        pub x: i32,
        pub y: i32,
        pub cx: i32,
        pub cy: i32,
        pub parent: u64,
        pub menu: u64,
        pub instance: u64,
        /// An ANSI window although its class is one of the system's (`CreateWindowExA` of `Button`,
        /// an `A` dialog's controls): `IsWindowUnicode` says 0.
        pub ansi: bool,
    }
}

crate::wire_struct! {
    /// The window win32k made for a `CreateSpec`, before its creation
    /// messages.
    pub struct Created {
        pub hwnd: u32,
        pub wndproc: u64,
        pub unicode: bool,
        /// Send `WM_GETMINMAXINFO` first (a top-level window with a caption
        /// or thick frame).
        pub minmax: bool,
        /// `CW_USEDEFAULT` resolved; parent-client coordinates for a child.
        pub x: i32,
        pub y: i32,
        pub cx: i32,
        pub cy: i32,
        /// The extended style `CREATESTRUCT` shows.
        pub ex_style: u32,
        /// The class name (`CREATESTRUCT.lpszClass` points at a copy).
        pub class_name: Vec<u16>,
        /// The parent `CREATESTRUCT.hwndParent` shows.
        pub cs_parent: u64,
        /// The size was `CW_USEDEFAULT`: CREATESTRUCT shows -1 x -1
        /// (observed on the oracle).
        pub default_size: bool,
        /// The height asked, which CREATESTRUCT shows with a default width
        /// unless it is `CW_USEDEFAULT` too (-1 then; observed).
        pub asked_cy: i32,
    }
}

crate::wire_struct! {
    /// A window as win32k knows it.
    pub struct WinInfo {
        pub hwnd: u32,
        pub pid: u32,
        pub tid: u32,
        pub style: u32,
        pub ex_style: u32,
        /// Screen coordinates.
        pub window: Rect,
        pub client: Rect,
        /// Relative to the parent's client area (top-level: the screen).
        pub window_rel: Rect,
        pub client_rel: Rect,
        pub parent: u32,
        pub owner: u32,
        pub atom: u16,
        pub class_style: u32,
        pub class_brush: u64,
        pub wndproc: u64,
        pub unicode: bool,
        pub instance: u64,
        pub id: u64,
        pub text_len: u32,
        /// `WS_VISIBLE` on it and every ancestor.
        pub visible: bool,
        pub minimized: bool,
        pub maximized: bool,
        /// A minimized window that was maximized before: restoring it
        /// maximizes it again.
        pub restore_max: bool,
        /// `WINDOWPLACEMENT.ptMinPosition` as `GetWindowPlacement` reports
        /// it (workspace coordinates for a top-level window that is not a
        /// tool window; -1,-1 until something sets it).
        pub min_x: i32,
        pub min_y: i32,
        pub own_dc: u64,
        pub class_dc: u64,
        /// A hidden overlapped window whose `WM_SIZE`/`WM_MOVE` wait for
        /// its first showing.
        pub size_move_pending: bool,
        pub desktop: bool,
        pub message_only: bool,
        /// DPI awareness the window was created under (`guic::AWARE_*`).
        pub dpi: u8,
        /// Between `CreateWindow` and `FinishCreate`.
        pub creating: bool,
        /// The input-context association (`ime::Assoc::code`).
        pub ime: u32,
        /// Not a layered window, or one that has had its attributes (or
        /// `UpdateLayeredWindow`) set: it paints.
        pub lay_ready: bool,
        /// The height of the menu bar that is drawn above the client area
        /// (it is part of the window's surface; 0: none).
        pub menu_bar: i32,
        /// `GetDpiForWindow` (ADR 0231): 96 for an unaware window and the desktop, the system
        /// DPI for a system aware one, the monitor's for a per-monitor aware one.
        pub dpi_value: u32,
        /// The DPI its frame is measured at (its own units): its DPI, or the one before a scale
        /// change until `DefWindowProc` handles `WM_DPICHANGED`.
        pub frame_dpi: u32,
    }
}

crate::wire_struct! {
    /// A message as `MSG` carries it.
    pub struct Msg {
        pub hwnd: u32,
        pub msg: u32,
        pub w: u64,
        pub l: u64,
        pub time: u32,
        pub x: i32,
        pub y: i32,
        /// MSG's lPrivate: the UTF-16 unit of a VK_PACKET key message.
        pub private: u32,
    }
}

crate::wire_struct! {
    /// One SendInput event (winuser.h INPUT): `kind` INPUT_MOUSE (0) with
    /// dx, dy, mouseData, dwFlags; INPUT_KEYBOARD (1) with wVk (`a`),
    /// wScan (`b`), dwFlags.
    pub struct InputEvent {
        pub kind: u32,
        pub a: i32,
        pub b: i32,
        pub data: u32,
        pub flags: u32,
    }
}

crate::wire_struct! {
    /// A message another thread sent, to run here.
    pub struct Incoming {
        pub id: u64,
        pub hwnd: u32,
        pub msg: u32,
        pub w: u64,
        pub l: u64,
        pub wndproc: u64,
        /// `WM_COPYDATA`'s bytes, copied from the sender (`Request::SendCopy`): the receiver
        /// makes its own `COPYDATASTRUCT` of them, `l` being its `dwData`.
        pub data: Option<Vec<u8>>,
    }
}

crate::wire_enum! {
    /// `user32` → kernel.
    pub enum Request {
        1 => Desktop {},
        2 => RegisterEvent { handle: u64 },
        3 => RegisterClass { spec: ClassSpec },
        4 => UnregisterClass { class: ClassRef, instance: u64 },
        5 => ClassInfo { class: ClassRef, instance: u64 },
        6 => ClassLong { hwnd: u64, index: i32 },
        7 => CreateWindow { spec: CreateSpec },
        8 => SetRects { hwnd: u32, window_rel: Option<Rect>, client_rel: Option<Rect> },
        9 => FinishCreate { hwnd: u32 },
        10 => Free { hwnd: u32 },
        11 => Window { hwnd: u64 },
        12 => Relatives { hwnd: u32 },
        13 => GetLong { hwnd: u64, index: i32, size: u8 },
        14 => SetLong { hwnd: u64, index: i32, size: u8, value: u64 },
        15 => SetStyle { hwnd: u32, which: i32, value: u32 },
        16 => GetText { hwnd: u64 },
        17 => SetText { hwnd: u32, text: Vec<u16> },
        18 => ZOrder { hwnd: u32, after: u64, apply: bool },
        19 => SetParent { hwnd: u32, parent: u64 },
        20 => SetState { hwnd: u32, visible: Option<bool>, minimized: Option<bool>, maximized: Option<bool>, normal: Option<Rect>, size_move_pending: Option<bool> },
        21 => FindWindow { class: Option<ClassRef>, title: Option<Vec<u16>>, parent: u64, after: u64 },
        22 => GetWindow { hwnd: u64, cmd: u32 },
        23 => Ancestor { hwnd: u64, flags: u32 },
        24 => GetParent { hwnd: u64 },
        25 => SetDc { hwnd: u32, class: bool, dc: u64 },
        26 => Post { hwnd: u64, msg: u32, w: u64, l: u64 },
        27 => PostThread { tid: u32, msg: u32, w: u64, l: u64 },
        28 => PostQuit { code: u32 },
        29 => Peek { filter: u64, min: u32, max: u32, flags: u32 },
        30 => SendStart { hwnd: u64, msg: u32, w: u64, l: u64 },
        /// `SendStart` of `WM_COPYDATA` (Learn: the system copies the data to the receiving
        /// process): `dw_data` and the bytes of the sender's `COPYDATASTRUCT` (ADR 0234).
        123 => SendCopy { hwnd: u64, w: u64, dw_data: u64, data: Vec<u8> },
        /// `GetShellWindow`: a `Handle`, 0 when the session has no shell (`Wm::shell_window`).
        126 => ShellWindow {},
        /// The window-state page (ADR 0249): mapped read-only into the caller's process on its first
        /// ask; `Value` is its address (0: none). Its first eight bytes are a generation the kernel
        /// raises on every change of the window manager's state; a `Window` reply a thread got while
        /// the generation had a value stays its answer as long as the value is the same.
        127 => SharedPage {},
        /// A thread of the caller found its queue empty and blocks for messages (`blocking`), or
        /// only looked (an empty `PeekMessage`): `crate::idle` (ADR 0245). `Ok`.
        124 => InputIdle { blocking: bool },
        /// The `crate::idle` bits of process `pid`: a `Value`.
        125 => IdleState { pid: u32 },
        31 => SendWait { id: u64 },
        32 => SendDone { id: u64, result: u64 },
        33 => Reply { result: u64 },
        34 => InSend {},
        35 => QueueStatus { flags: u32, clear: bool },
        36 => SetTimer { hwnd: u64, id: u64, elapse: u32, timer_proc: u64 },
        37 => KillTimer { hwnd: u64, id: u64 },
        38 => TimerProc { hwnd: u64, id: u64, timer_proc: u64 },
        39 => ClassName { hwnd: u64 },
        40 => IsChild { parent: u64, child: u64 },
        41 => Queue {},
        /// `GetMessageTime` / `GetMessagePos` of the last message retrieved:
        /// a `Value` with the time in the low 32 bits, x and y above.
        42 => MessageInfo {},
        /// The desktop link's surface of a top-level window, for its DCs to
        /// draw into: a `Value` with the width in the low 32 bits and the
        /// height above; 0 when it has none (no compositor, hidden, a child
        /// window). Answered by the NT personality, which keeps the
        /// surfaces ([`crate::surfaces`]).
        43 => Surface { hwnd: u32 },
        /// RedrawWindow's region work (`RDW_*` flags; `rects` in client
        /// coordinates, `whole` for all of the client area). Also
        /// InvalidateRect/Rgn and ValidateRect/Rgn.
        44 => Redraw { hwnd: u32, rects: Vec<Rect>, whole: bool, flags: u32 },
        /// What is pending for painting: an `Update`.
        45 => Update { hwnd: u32 },
        /// What `user32` did (`wm::paint::PAINTED_*`); `ferase` 0 keeps the
        /// window's fErase state, 1 sets it, 2 clears it.
        46 => Painted { hwnd: u32, what: u32, ferase: u8 },
        /// The windows to paint in WM_PAINT order: of the calling thread,
        /// within `root` and its descendants (0: all). A `Windows`.
        47 => PaintOrder { root: u32 },
        /// The calling thread's input state: an `Input`.
        48 => InputState {},
        /// Set the calling thread's active / focus / capture window and the
        /// foreground (`wm::input::SET_*` bits in `which`).
        49 => SetInput { active: u32, focus: u32, capture: u32, which: u8 },
        /// Thread `tid`'s input state (0: the foreground thread's).
        50 => ThreadInput { tid: u32 },
        /// Window `hwnd`'s thread becomes the foreground thread with it
        /// active and focused (SetForegroundWindow of another thread's window).
        51 => GiveForeground { hwnd: u32 },
        /// AttachThreadInput of the calling thread to thread `tid`.
        52 => AttachInput { tid: u32, attach: bool },
        /// The cursor position (screen coordinates), moved first when `set`
        /// (clamped to the screen): a `Value`, x in the low 32 bits, y above.
        53 => Cursor { set: bool, x: i32, y: i32 },
        /// SendInput: a `Value`, the number of events inserted.
        54 => SendInput { events: Vec<InputEvent> },
        /// The calling thread's key state (GetKeyboardState): a `Keys`.
        55 => KeyboardState {},
        /// SetKeyboardState for the calling thread.
        56 => SetKeyboardState { keys: Vec<u8> },
        /// GetAsyncKeyState: a `Value`.
        57 => AsyncKeyState { vk: u32 },
        /// WindowFromPoint (screen coordinates): a `Handle`; `below`: only top-level windows below this one in z order (0: all).
        58 => WindowFromPoint { x: i32, y: i32, below: u32 },
        /// TrackMouseEvent: `flags` TME_* (TME_QUERY answers a `Value`:
        /// flags | hwnd << 32 ... see `wm::raw`), `hover` ms.
        59 => TrackMouse { hwnd: u32, flags: u32, hover: u32 },
        /// The windows that were the calling queue's active window, the
        /// latest first (destroyed ones too): a `Windows`.
        60 => ActivationHistory {},
        /// Whether the calling process takes the foreground when it shows
        /// or creates a window (`wm::input`): a `Bool`.
        61 => MayTakeForeground {},
        /// Who takes the activation when window `hwnd` of the calling
        /// thread is hidden (`cause` 0), destroyed (1) or minimized (2):
        /// a `Next` (`crate::zorder::successor`, ADR 0176).
        62 => NextActive { hwnd: u32, cause: u8 },
        /// The default IME window of thread `tid` (0: the calling one): a
        /// `Handle`, 0 when it has none.
        63 => DefaultIme { tid: u32 },
        /// The minimized position `GetWindowPlacement` reports (`WinInfo::min_x`, `min_y`).
        64 => SetMinPos { hwnd: u32, x: i32, y: i32 },
        /// The window a top-level window `hwnd` would lie directly after if it were put at `after` (a
        /// `Handle`, 0: the top): `WINDOWPOS.hwndInsertAfter` as the messages show it.
        66 => ZReport { hwnd: u32, after: u64 },
        /// Whether thread `tid` (of any process) owns a window: a `Bool` (GetKeyboardLayout of another thread).
        65 => ThreadHasWindows { tid: u32 },
        /// `RegisterWindowMessageW`: the message number (0xC000..=0xFFFF) of a
        /// name, the same for every caller of the session and the same
        /// number as a class of that name has as its atom; an `Atom`.
        70 => RegisterMessage { name: Vec<u16> },
        /// A clipboard operation (ADR 0172): a `Clip`.
        100 => Clip { op: crate::clip::ClipOp },
        /// A window station or desktop operation (ADR 0192): the NT personality answers it
        /// itself (it makes the handles), the window manager never sees it.
        120 => Winsta { op: crate::winsta::WinstaOp },
        /// DPI awareness (`awareness` is `guic::AWARE_*`): without `set` a
        /// `Value` with the calling thread's; with `set` for the process an
        /// `Ok` (once) or for the thread a `Value` with the previous one.
        101 => Dpi { set: bool, process: bool, awareness: u8 },
        /// Layered attributes: `op` 0 set (a `Value` for the first set, else `Ok`), 1 get
        /// (a `Value`: key, alpha << 32, flags << 40), 2 whether `UpdateLayeredWindow`
        /// may be used (not after a set), 3 an `UpdateLayeredWindow` succeeded: `key` is
        /// its colour key, `alpha` the blend's constant alpha, `flags` the `ULW_*` flags
        /// with 0x100 for `AC_SRC_ALPHA`.
        103 => Layered { hwnd: u32, op: u8, key: u32, alpha: u8, flags: u32 },
        /// An input-context operation (ADR 0172): an `Ime`.
        105 => Ime { op: crate::ime::ImeOp },
        /// Set a window's input-context association (`ime::Assoc::code`): a `Value` with the previous code.
        106 => ImeAssoc { hwnd: u32, code: u32 },
        /// The system cursor (`IDC_*`) to show over a top-level window's surface.
        107 => CursorShape { hwnd: u32, idc: u16 },
        /// What the screen shows at a point: a `Value`, the `COLORREF`.
        108 => ScreenPixel { x: i32, y: i32 },
        /// `SetWindowRgn`: the window's region as left, top, right, bottom
        /// quadruples in window coordinates (`set` false: none): an `Ok`.
        109 => WindowRgn { hwnd: u32, set: bool, rects: Vec<u32> },
        /// The content `UpdateLayeredWindow` gave a layered window: `width` x
        /// `height` pixels (`B, G, R, A`, top-down) from the window's top-left
        /// (`width` 0: none): an `Ok`.
        110 => LayeredContent { hwnd: u32, width: u32, height: u32, pixels: Vec<u8> },
        /// `DefWindowProc`'s `SC_MOVE` (`edges` 0) or `SC_SIZE` (`edges`: the
        /// `link::Edges` dragged) of a top-level window: the compositor runs
        /// the interactive move or resize of its surface (ADR 0128): an
        /// `Ok`, or an `Error` when the window has no surface.
        111 => MoveSize { hwnd: u32, edges: u8 },
        /// The calling process's executable declares Windows 8 or later
        /// in its manifest: it may create layered child windows (Learn,
        /// "Layered Windows"): an `Ok`.
        112 => LayeredChildren {},
        /// The height of the menu bar `user32` draws above the window's client
        /// area, inside its surface (0: none): an `Ok`.
        113 => MenuBar { hwnd: u32, height: i32 },
        /// A caret operation (`crate::caret::OP_*`): `hwnd` the window argument (0: none), `a` and `b`
        /// the size (`OP_CREATE`) or the position (`OP_SET_POS`), `tid` the thread asked about
        /// (`OP_QUERY`, 0: the calling one). A `Caret`.
        114 => Caret { op: u8, hwnd: u32, a: i32, b: i32, tid: u32 },
        /// The keyboard layout keys are read with (`kbd::Layout::id`, ADR 0209): a `Value`.
        115 => KeyboardLayout {},
        /// `SetClassLongPtrW(hwnd, index, value)`: the class value `index` (`GCL_*` or an extra byte offset) of the
        /// window's class set; the old value in a `Value`.
        116 => SetClassLong { hwnd: u64, index: i32, value: u64 },
        /// Open the file or folder of the caller's file `handle` with the desktop's program for
        /// it (`show` false), or show it selected in Poly's Files (`show` true): the NT
        /// personality finds its path and sends a `link::ToCompositor::Shell` (ADR 0223). An
        /// `Ok`, or an `Error`: 6 for a handle that is no file of a disk, 50 without a desktop.
        117 => ShellOpen { handle: u64, show: bool },
        /// What window `hwnd` shows comes with premultiplied alpha (a DirectComposition swap chain
        /// of `DXGI_ALPHA_MODE_PREMULTIPLIED` bound to it, ADR 0225) or not: its surface is
        /// composed with that alpha. An `Ok`, an `Error` for a window that does not exist.
        118 => SurfaceAlpha { hwnd: u32, premultiplied: bool },
        /// `DisplayConfigSetDeviceInfo`'s DPI-scale packet (ADR 0231): the monitor's scale
        /// becomes step `step` of `dpiscale::STEPS`; the windows get what a scale change brings
        /// them. An `Ok`, or an `Error` for a step the display does not offer.
        121 => SetScale { step: i32 },
        /// The frame of window `hwnd` is measured at its DPI again (`DefWindowProc`'s
        /// `WM_DPICHANGED`): an `Ok`.
        122 => DpiFrame { hwnd: u32 },
        /// `shell32::DragAcceptFiles(hwnd, accept)`: record whether `hwnd` accepts `WM_DROPFILES`
        /// drops from the desktop link (in addition to `WS_EX_ACCEPTFILES`).
        128 => AcceptFiles { hwnd: u32, accept: bool },
    }
}

crate::wire_enum! {
    /// kernel → `user32`.
    pub enum Reply {
        1 => Ok {},
        /// A Win32 error for the caller's last error.
        2 => Error { code: u32 },
        3 => Value { value: u64 },
        /// The desktop as the caller sees it: the screen and work area in its units, `dpi` its
        /// system DPI (`GetDpiForSystem`), `monitor_dpi` the monitor's effective DPI for it;
        /// `phys_*` the physical screen, `process_dpi` the session's system DPI
        /// (`GetSystemDpiForProcess`), `scale` the monitor's scale in percent (ADR 0231).
        4 => Desktop {
            desktop: u32,
            message: u32,
            width: i32,
            height: i32,
            work: Rect,
            interactive: bool,
            dpi: u32,
            monitor_dpi: u32,
            phys_width: i32,
            phys_height: i32,
            process_dpi: u32,
            scale: u32,
        },
        5 => Atom { atom: u16 },
        6 => Class { info: ClassInfo },
        7 => Created { created: Created },
        8 => Window { info: WinInfo },
        9 => Relatives { children: Vec<u32>, owned: Vec<u32> },
        10 => Text { text: Vec<u16> },
        11 => Handle { hwnd: u32 },
        12 => Message { msg: Msg },
        13 => Incoming { incoming: Incoming },
        /// Nothing to retrieve; the earliest timer falls due in this many
        /// milliseconds (`None`: no timer).
        14 => Empty { next_timer_ms: Option<u64> },
        15 => SameThread { wndproc: u64, unicode: bool, hwnd: u32 },
        16 => Started { id: u64 },
        17 => Pending {},
        18 => Done { result: u64 },
        /// Queue status; the earliest timer not yet seen due, in milliseconds.
        19 => Bits { now: u32, changed: u32, next_timer_ms: Option<u64> },
        20 => Bool { value: bool },
        21 => Update { rects: Vec<Rect>, erase: bool, frame: bool, frame_whole: bool, internal: bool, ferase: bool, visible: bool },
        22 => Windows { hwnds: Vec<u32> },
        23 => Input { active: u32, focus: u32, capture: u32, foreground: u32, fg_mine: bool },
        24 => Keys { keys: Vec<u8> },
        /// What becomes of the activation (`Request::NextActive`): `kind` 0
        /// nothing changes, 1 window `hwnd` of the thread takes it, 2 the
        /// thread loses it and `hwnd` gets the foreground (0: the window
        /// of another process that had it before).
        25 => Next { kind: u8, hwnd: u32 },
        /// What a caret call did (`Request::Caret`): `ok`; `code` the error when not (`caret::UNCHANGED`: leave the
        /// last error); the caret's window (0: none), its size, the position and whether it is shown.
        26 => Caret { ok: bool, code: u32, hwnd: u32, width: i32, height: i32, x: i32, y: i32, shown: bool },
        100 => Clip { res: crate::clip::ClipRes },
        /// The answer to `Request::Winsta`.
        120 => Winsta { res: crate::winsta::WinstaRes },
        105 => Ime { res: crate::ime::ImeRes },
    }
}

/// `HWND_MESSAGE` (`winuser.h`: `(HWND)-3`).
pub const HWND_MESSAGE: u64 = (-3i64) as u64;
/// `HWND_TOP`, `HWND_BOTTOM`, `HWND_TOPMOST`, `HWND_NOTOPMOST` (`winuser.h`).
pub const HWND_TOP: u64 = 0;
pub const HWND_BOTTOM: u64 = 1;
pub const HWND_TOPMOST: u64 = (-1i64) as u64;
pub const HWND_NOTOPMOST: u64 = (-2i64) as u64;

/// Normalize negative `HWND` sentinels widened from 32-bit Wow64 callers.
///
/// 32-bit `user32.dll` widens 32-bit `HWND` (`usize`) to `u64` by zero-extension,
/// turning `(HWND)-1`, `(HWND)-2`, and `(HWND)-3` into `0xFFFF_FFFF`, `0xFFFF_FFFE`,
/// and `0xFFFF_FFFD` instead of their sign-extended 64-bit forms.
#[inline]
pub const fn normalize_hwnd_sentinel(h: u64) -> u64 {
    match h {
        0xFFFF_FFFF => HWND_TOPMOST,
        0xFFFF_FFFE => HWND_NOTOPMOST,
        0xFFFF_FFFD => HWND_MESSAGE,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{decode, encode};
    use alloc::vec;

    #[test]
    fn requests_and_replies_round_trip() {
        let r = Request::CreateWindow {
            spec: CreateSpec {
                ex_style: 0x100,
                class: ClassRef::Name { name: vec![65, 66] },
                style: 0xcf0000,
                x: -5,
                y: 7,
                cx: 300,
                cy: 200,
                parent: 0,
                menu: 0,
                instance: 0x1_4000_0000,
                ansi: false,
            },
        };
        assert_eq!(decode::<Request>(&encode(&r)), Some(r));
        let p = Reply::Window { info: WinInfo { hwnd: 0x10010, window: Rect::new(1, 2, 3, 4), ..WinInfo::default() } };
        assert_eq!(decode::<Reply>(&encode(&p)), Some(p));
        for r in [
            Request::Ime { op: crate::ime::ImeOp::Create {} },
            Request::Clip { op: crate::clip::ClipOp::Set { format: 13, handle: 5, data: Some(vec![1, 2]) } },
            Request::Dpi { set: true, process: false, awareness: 2 },
            Request::Layered { hwnd: 1, op: 0, key: 2, alpha: 3, flags: 3 },
            Request::WindowRgn { hwnd: 1, set: true, rects: vec![1, 2, 3, 4] },
            Request::LayeredContent { hwnd: 1, width: 1, height: 1, pixels: vec![1, 2, 3, 4] },
            Request::SurfaceAlpha { hwnd: 0x10018, premultiplied: true },
            Request::AcceptFiles { hwnd: 0x10018, accept: true },
        ] {
            assert_eq!(decode::<Request>(&encode(&r)), Some(r));
        }
        let r = Reply::Ime { res: crate::ime::ImeRes::Val { value: 7 } };
        assert_eq!(decode::<Reply>(&encode(&r)), Some(r));
        let e = Reply::Empty { next_timer_ms: Some(5) };
        assert_eq!(decode::<Reply>(&encode(&e)), Some(e));
    }
}
