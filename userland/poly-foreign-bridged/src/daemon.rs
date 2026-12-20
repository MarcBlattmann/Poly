//! Host-testable daemon loop and event dispatcher for `poly-foreign-bridged`.
//!
//! Connects [`poly_foreign_bridge::WaylandBridge`],
//! [`poly_foreign_bridge::DbusBridge`], and
//! [`poly_foreign_bridge::launcher_sync`] with
//! [`poly_session::switch`] reconnect events:
//! - On startup, generates and writes XDG `.desktop` launchers for installed
//!   Windows and macOS apps, `poly-open.desktop`, and `mimeapps.list`.
//! - Across desktop switches (`SwitchRequest` or `SwitchStep`), routes live
//!   `detach_all` -> `reattach_all` preserving all windows and `wl_shm` pixel
//!   buffers, and re-registers exported tray items with the new desktop's
//!   `StatusNotifierWatcher`.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use poly_dbus::message::Message;
use poly_foreign_bridge::dbus_bridge::{DbusBridge, ForeignNotification, NotificationCallback, TrayEvent, TrayItem};
use poly_foreign_bridge::launcher_sync::{
    DEFAULT_INSTALLER_BIN, DesktopAppEntry, LauncherSyncPlan, sync_launcher_files,
};
use poly_foreign_bridge::wayland_bridge::{
    BridgeError, BridgeStats, CompositorKind, ForeignInputEvent, ForeignWindowId, Rect, ShmBuffer, WaylandBridge,
    WaylandCommand, WaylandEvent, WindowRole,
};
use poly_session::session::{GNOME_SESSION_ID, PLASMA_SESSION_ID, POLY_SESSION_ID};
use poly_session::switch::{SwitchRequest, SwitchStep};

/// Relative path under `$HOME` containing user `.desktop` files.
pub const APPLICATIONS_DIR_REL: &str = ".local/share/applications";
/// Relative path under `$HOME` for `mimeapps.list`.
pub const MIMEAPPS_REL: &str = ".config/mimeapps.list";

/// Map a `poly_session` desktop ID to its Wayland [`CompositorKind`].
pub fn compositor_for_desktop(desktop_id: &str) -> CompositorKind {
    match desktop_id {
        POLY_SESSION_ID => CompositorKind::PolyDesktop,
        GNOME_SESSION_ID => CompositorKind::GnomeMutter,
        PLASMA_SESSION_ID => CompositorKind::KdeKWin,
        _ => CompositorKind::GenericWayland,
    }
}

/// Convert a percentage display scale (e.g. `100`, `150`, `200`) into an
/// integer Wayland `wl_surface.set_buffer_scale` value (`>= 1`).
pub fn integer_buffer_scale(scale_percent: u32) -> u32 {
    scale_percent.saturating_add(50).saturating_div(100).max(1)
}

/// Configuration for [`BridgeDaemon`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BridgeDaemonConfig {
    pub home: String,
    pub installer_bin: String,
    pub initial_desktop: String,
    pub initial_scale_percent: u32,
    pub apps: Vec<DesktopAppEntry>,
}

impl BridgeDaemonConfig {
    pub fn new(home: impl Into<String>, initial_desktop: impl Into<String>) -> Self {
        Self {
            home: home.into(),
            installer_bin: String::from(DEFAULT_INSTALLER_BIN),
            initial_desktop: initial_desktop.into(),
            initial_scale_percent: 100,
            apps: Vec::new(),
        }
    }
}

/// Summary of one live desktop-switch reconnect cycle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwitchReconnectReport {
    pub from_desktop: String,
    pub to_desktop: String,
    pub from_compositor: CompositorKind,
    pub to_compositor: CompositorKind,
    pub preserved_windows: bool,
    pub scale: u32,
    pub detach_commands: usize,
    pub reattach_commands: usize,
    pub tray_items_reregistered: usize,
}

/// Events consumed by [`BridgeDaemon::dispatch`] and [`BridgeDaemon::run_loop`].
#[derive(Clone, Debug, PartialEq)]
pub enum DaemonEvent {
    /// Run initial `.desktop` + `mimeapps.list` synchronization.
    Startup,
    /// Re-sync XDG launchers with an updated list of Windows/macOS apps.
    SyncLaunchers { apps: Vec<DesktopAppEntry> },
    /// Perform a full live desktop switch driven by a [`poly_session::switch::SwitchRequest`].
    DesktopSwitch { request: SwitchRequest, scale_percent: u32 },
    /// Apply a sequence of [`poly_session::switch::SwitchStep`] emitted by `SwitchCoordinator`.
    SwitchSteps { steps: Vec<SwitchStep>, scale_percent: u32 },
    /// Suspend Wayland bindings ahead of a desktop teardown.
    SwitchDetaching { keep_windows: bool },
    /// Recreate Wayland bindings on the newly started desktop compositor.
    SwitchReattaching { target_desktop: String, scale_percent: u32 },
    /// Register a new Windows or macOS window.
    RegisterWindow { id: ForeignWindowId, role: WindowRole, geometry: Rect, visible: bool },
    /// Upload or replace a window's backing `wl_shm` pixel buffer.
    UpdateBuffer { id: ForeignWindowId, buffer: ShmBuffer, damage: Vec<Rect> },
    /// Destroy a bridged window and any child popups.
    DestroyWindow { id: ForeignWindowId },
    /// Process an inbound Wayland event from the foreign compositor.
    WaylandInbound(WaylandEvent),
    /// Submit a Windows toast or macOS notification over `org.freedesktop.Notifications`.
    SendNotification { notification: ForeignNotification, replace_bridge_id: Option<u64> },
    /// Handle an inbound D-Bus reply or notification signal.
    DbusInbound(Message),
    /// Export a Windows/macOS system tray icon as `org.kde.StatusNotifierItem`.
    RegisterTrayItem(TrayItem),
    /// Handle an inbound D-Bus call targeting an exported tray icon.
    TrayItemCall { id: String, call: Message },
    /// Stop the daemon loop cleanly.
    Shutdown,
}

/// Structured outcome produced for each dispatched [`DaemonEvent`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DaemonStepResult {
    pub sync_plan: Option<LauncherSyncPlan>,
    pub reconnect_report: Option<SwitchReconnectReport>,
    pub wayland_commands: Vec<WaylandCommand>,
    pub foreign_input: Option<ForeignInputEvent>,
    pub dbus_outbound: Vec<Message>,
    pub notification_callback: Option<NotificationCallback>,
    pub tray_event: Option<TrayEvent>,
    pub error: Option<BridgeError>,
}

/// Host I/O abstraction so [`BridgeDaemon`] runs cleanly on both Windows and Linux.
pub trait BridgeHost {
    /// List existing filenames inside `$HOME/.local/share/applications/`.
    fn list_desktop_files(&self, home: &str) -> Vec<String>;
    /// Read a file relative to `home` (e.g. `.config/mimeapps.list`).
    fn read_home_file(&self, home: &str, rel_path: &str) -> Option<String>;
    /// Write a file relative to `home`.
    fn write_home_file(&mut self, home: &str, rel_path: &str, contents: &str) -> Result<(), String>;
    /// Remove a stale `.desktop` file from `$HOME/.local/share/applications/<filename>`.
    fn remove_desktop_file(&mut self, home: &str, filename: &str) -> Result<(), String>;
    /// Forward outbound Wayland client commands to the active compositor connection.
    fn emit_wayland_commands(&mut self, cmds: &[WaylandCommand]);
    /// Forward outbound D-Bus messages onto the session bus.
    fn emit_dbus_messages(&mut self, msgs: &[Message]);
    /// Deliver translated input/window events back to `win32k` / `AppKit`.
    fn deliver_input_event(&mut self, event: &ForeignInputEvent);
    /// Deliver notification lifecycle callbacks back to Windows / macOS.
    fn deliver_notification_callback(&mut self, cb: &NotificationCallback);
    /// Deliver system tray click/scroll events back to Windows / macOS.
    fn deliver_tray_event(&mut self, event: &TrayEvent);
}

/// Core stateful foreign-desktop bridge daemon.
#[derive(Debug)]
pub struct BridgeDaemon {
    pub config: BridgeDaemonConfig,
    pub wayland: WaylandBridge,
    pub dbus: DbusBridge,
    tray_items: BTreeMap<String, TrayItem>,
    active_desktop: String,
    scale_percent: u32,
    running: bool,
    pending_detach_from: Option<(String, CompositorKind, usize)>,
    pub reconnect_history: Vec<SwitchReconnectReport>,
    pub last_sync_plan: Option<LauncherSyncPlan>,
}

impl BridgeDaemon {
    /// Construct a new bridge daemon connected to `config.initial_desktop`.
    pub fn new(config: BridgeDaemonConfig) -> Self {
        let compositor = compositor_for_desktop(&config.initial_desktop);
        let scale = integer_buffer_scale(config.initial_scale_percent);
        let active_desktop = config.initial_desktop.clone();
        let scale_percent = config.initial_scale_percent;
        Self {
            config,
            wayland: WaylandBridge::new(compositor, scale),
            dbus: DbusBridge::new(),
            tray_items: BTreeMap::new(),
            active_desktop,
            scale_percent,
            running: true,
            pending_detach_from: None,
            reconnect_history: Vec::new(),
            last_sync_plan: None,
        }
    }

    pub fn active_desktop(&self) -> &str {
        &self.active_desktop
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn stats(&self) -> BridgeStats {
        self.wayland.stats()
    }

    /// Run startup synchronization of Windows/macOS `.desktop` launchers and `mimeapps.list`.
    pub fn sync_launchers(&mut self, host: &mut dyn BridgeHost) -> LauncherSyncPlan {
        let existing_names = host.list_desktop_files(&self.config.home);
        let existing_refs: Vec<&str> = existing_names.iter().map(String::as_str).collect();
        let existing_mimeapps = host.read_home_file(&self.config.home, MIMEAPPS_REL).unwrap_or_default();

        let plan =
            sync_launcher_files(&self.config.apps, &existing_refs, &existing_mimeapps, &self.config.installer_bin);

        for write in &plan.writes {
            let _ = host.write_home_file(&self.config.home, &write.relative_path, &write.contents);
        }
        for stale in &plan.removals {
            let _ = host.remove_desktop_file(&self.config.home, stale);
        }
        self.last_sync_plan = Some(plan.clone());
        plan
    }

    /// Execute a full live `detach_all` -> `reattach_all` cycle across a desktop switch.
    pub fn handle_desktop_switch(
        &mut self,
        request: &SwitchRequest,
        scale_percent: u32,
        host: &mut dyn BridgeHost,
    ) -> (SwitchReconnectReport, Vec<WaylandCommand>, Vec<Message>) {
        let from_desktop = self.active_desktop.clone();
        let from_compositor = self.wayland.compositor();
        let to_compositor = compositor_for_desktop(&request.target_desktop);
        let new_scale = integer_buffer_scale(scale_percent);

        let detach_cmds = self.wayland.detach_all();
        let mut all_cmds = detach_cmds.clone();
        if !request.preserve_windows_apps {
            let existing_ids: Vec<ForeignWindowId> = self.wayland.windows().map(|w| w.id).collect();
            for id in existing_ids {
                if let Ok(destroy_cmds) = self.wayland.destroy_window(id) {
                    all_cmds.extend(destroy_cmds);
                }
            }
        }
        let reattach_cmds = self.wayland.reattach_all(to_compositor, new_scale);
        all_cmds.extend(reattach_cmds.clone());

        self.active_desktop = request.target_desktop.clone();
        self.scale_percent = scale_percent;
        self.pending_detach_from = None;

        // Re-register active Windows/macOS tray icons on the new desktop's watcher.
        let rereg_msgs = self.reregister_all_tray_items();
        let tray_items_reregistered = rereg_msgs.len();

        host.emit_wayland_commands(&all_cmds);
        if !rereg_msgs.is_empty() {
            host.emit_dbus_messages(&rereg_msgs);
        }

        let report = SwitchReconnectReport {
            from_desktop,
            to_desktop: request.target_desktop.clone(),
            from_compositor,
            to_compositor,
            preserved_windows: request.preserve_windows_apps,
            scale: new_scale,
            detach_commands: detach_cmds.len(),
            reattach_commands: reattach_cmds.len(),
            tray_items_reregistered,
        };
        self.reconnect_history.push(report.clone());
        (report, all_cmds, rereg_msgs)
    }

    /// Process a single [`DaemonEvent`] and forward all outbound commands/callbacks via `host`.
    pub fn dispatch(&mut self, event: DaemonEvent, host: &mut dyn BridgeHost) -> DaemonStepResult {
        let mut result = DaemonStepResult::default();
        match event {
            DaemonEvent::Startup => {
                result.sync_plan = Some(self.sync_launchers(host));
            }
            DaemonEvent::SyncLaunchers { apps } => {
                self.config.apps = apps;
                result.sync_plan = Some(self.sync_launchers(host));
            }
            DaemonEvent::DesktopSwitch { request, scale_percent } => {
                let (report, cmds, msgs) = self.handle_desktop_switch(&request, scale_percent, host);
                result.reconnect_report = Some(report);
                result.wayland_commands = cmds;
                result.dbus_outbound = msgs;
            }
            DaemonEvent::SwitchSteps { steps, scale_percent } => {
                for step in steps {
                    match step {
                        SwitchStep::DetachWin32kLink { keep_windows } => {
                            let sub = self.dispatch(DaemonEvent::SwitchDetaching { keep_windows }, host);
                            result.wayland_commands.extend(sub.wayland_commands);
                        }
                        SwitchStep::SpawnSession(spec) => {
                            let sub = self.dispatch(
                                DaemonEvent::SwitchReattaching { target_desktop: spec.desktop_id, scale_percent },
                                host,
                            );
                            result.wayland_commands.extend(sub.wayland_commands);
                            result.dbus_outbound.extend(sub.dbus_outbound);
                            if sub.reconnect_report.is_some() {
                                result.reconnect_report = sub.reconnect_report;
                            }
                        }
                        SwitchStep::SyncSharedPrefs { .. } => {
                            result.sync_plan = Some(self.sync_launchers(host));
                        }
                        SwitchStep::SaveRestoreManifest { .. }
                        | SwitchStep::RequestAppClose { .. }
                        | SwitchStep::WriteHandoffToken { .. }
                        | SwitchStep::ReleaseDrmMaster { .. }
                        | SwitchStep::RemoveHandoffToken { .. } => {}
                    }
                }
            }
            DaemonEvent::SwitchDetaching { keep_windows } => {
                let from_desktop = self.active_desktop.clone();
                let from_compositor = self.wayland.compositor();
                let mut cmds = self.wayland.detach_all();
                if !keep_windows {
                    let ids: Vec<ForeignWindowId> = self.wayland.windows().map(|w| w.id).collect();
                    for id in ids {
                        if let Ok(dcmds) = self.wayland.destroy_window(id) {
                            cmds.extend(dcmds);
                        }
                    }
                }
                self.pending_detach_from = Some((from_desktop, from_compositor, cmds.len()));
                host.emit_wayland_commands(&cmds);
                result.wayland_commands = cmds;
            }
            DaemonEvent::SwitchReattaching { target_desktop, scale_percent } => {
                let (from_desktop, from_compositor, detach_commands) = self
                    .pending_detach_from
                    .take()
                    .unwrap_or_else(|| (self.active_desktop.clone(), self.wayland.compositor(), 0));
                let to_compositor = compositor_for_desktop(&target_desktop);
                let new_scale = integer_buffer_scale(scale_percent);
                let reattach_cmds = self.wayland.reattach_all(to_compositor, new_scale);
                self.active_desktop = target_desktop.clone();
                self.scale_percent = scale_percent;

                let rereg_msgs = self.reregister_all_tray_items();
                host.emit_wayland_commands(&reattach_cmds);
                if !rereg_msgs.is_empty() {
                    host.emit_dbus_messages(&rereg_msgs);
                }

                let report = SwitchReconnectReport {
                    from_desktop,
                    to_desktop: target_desktop,
                    from_compositor,
                    to_compositor,
                    preserved_windows: true,
                    scale: new_scale,
                    detach_commands,
                    reattach_commands: reattach_cmds.len(),
                    tray_items_reregistered: rereg_msgs.len(),
                };
                self.reconnect_history.push(report.clone());
                result.reconnect_report = Some(report);
                result.wayland_commands = reattach_cmds;
                result.dbus_outbound = rereg_msgs;
            }
            DaemonEvent::RegisterWindow { id, role, geometry, visible } => {
                match self.wayland.register_window(id, role, geometry, visible) {
                    Ok(cmds) => {
                        host.emit_wayland_commands(&cmds);
                        result.wayland_commands = cmds;
                    }
                    Err(e) => result.error = Some(e),
                }
            }
            DaemonEvent::UpdateBuffer { id, buffer, damage } => match self.wayland.update_buffer(id, buffer, &damage) {
                Ok(cmds) => {
                    host.emit_wayland_commands(&cmds);
                    result.wayland_commands = cmds;
                }
                Err(e) => result.error = Some(e),
            },
            DaemonEvent::DestroyWindow { id } => match self.wayland.destroy_window(id) {
                Ok(cmds) => {
                    host.emit_wayland_commands(&cmds);
                    result.wayland_commands = cmds;
                }
                Err(e) => result.error = Some(e),
            },
            DaemonEvent::WaylandInbound(wl_ev) => {
                let (input, cmds) = self.wayland.handle_event(wl_ev);
                if !cmds.is_empty() {
                    host.emit_wayland_commands(&cmds);
                }
                if let Some(ref ev) = input {
                    host.deliver_input_event(ev);
                }
                result.foreign_input = input;
                result.wayland_commands = cmds;
            }
            DaemonEvent::SendNotification { notification, replace_bridge_id } => {
                let (_bid, msg) = self.dbus.send_notification(notification, replace_bridge_id);
                let msgs = alloc::vec![msg];
                host.emit_dbus_messages(&msgs);
                result.dbus_outbound = msgs;
            }
            DaemonEvent::DbusInbound(msg) => {
                let cb = self.dbus.notifications.handle_message(&msg);
                if let Some(ref c) = cb {
                    host.deliver_notification_callback(c);
                }
                result.notification_callback = cb;
            }
            DaemonEvent::RegisterTrayItem(item) => {
                self.tray_items.insert(item.id.clone(), item.clone());
                let msg = self.dbus.register_tray_item(item);
                let msgs = alloc::vec![msg];
                host.emit_dbus_messages(&msgs);
                result.dbus_outbound = msgs;
            }
            DaemonEvent::TrayItemCall { id, call } => {
                let (reply, tray_ev) = self.dbus.tray.handle_item_call(&id, &call);
                let msgs = alloc::vec![reply];
                host.emit_dbus_messages(&msgs);
                if let Some(ref ev) = tray_ev {
                    host.deliver_tray_event(ev);
                }
                result.dbus_outbound = msgs;
                result.tray_event = tray_ev;
            }
            DaemonEvent::Shutdown => {
                let cmds = self.wayland.detach_all();
                if !cmds.is_empty() {
                    host.emit_wayland_commands(&cmds);
                }
                self.running = false;
                result.wayland_commands = cmds;
            }
        }
        result
    }

    /// Run startup sync and drain `events` until [`DaemonEvent::Shutdown`] or exhaustion.
    /// Returns the total number of events processed (excluding the automatic startup sync).
    pub fn run_loop(&mut self, events: impl IntoIterator<Item = DaemonEvent>, host: &mut dyn BridgeHost) -> usize {
        self.dispatch(DaemonEvent::Startup, host);
        let mut processed = 0usize;
        for event in events {
            if !self.running {
                break;
            }
            self.dispatch(event, host);
            processed += 1;
        }
        processed
    }

    fn reregister_all_tray_items(&mut self) -> Vec<Message> {
        let items: Vec<TrayItem> = self.tray_items.values().cloned().collect();
        let mut msgs = Vec::with_capacity(items.len());
        for item in items {
            msgs.push(self.dbus.register_tray_item(item));
        }
        msgs
    }
}

/// In-memory [`BridgeHost`] for deterministic host unit tests.
#[derive(Debug, Default)]
pub struct MemoryBridgeHost {
    pub files: BTreeMap<String, String>,
    pub wayland_commands: Vec<WaylandCommand>,
    pub dbus_messages: Vec<Message>,
    pub input_events: Vec<ForeignInputEvent>,
    pub notification_callbacks: Vec<NotificationCallback>,
    pub tray_events: Vec<TrayEvent>,
    pub removed_desktops: Vec<String>,
}

impl MemoryBridgeHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_home_file(&mut self, home: &str, rel_path: &str, contents: impl Into<String>) {
        self.files.insert(join_home(home, rel_path), contents.into());
    }

    pub fn read_file(&self, home: &str, rel_path: &str) -> Option<&str> {
        self.files.get(&join_home(home, rel_path)).map(String::as_str)
    }
}

impl BridgeHost for MemoryBridgeHost {
    fn list_desktop_files(&self, home: &str) -> Vec<String> {
        let prefix = format!("{}/{APPLICATIONS_DIR_REL}/", home.trim_end_matches('/'));
        let mut names = Vec::new();
        for key in self.files.keys() {
            if let Some(rest) = key.strip_prefix(&prefix)
                && !rest.contains('/')
                && rest.ends_with(".desktop")
            {
                names.push(rest.to_string());
            }
        }
        names
    }

    fn read_home_file(&self, home: &str, rel_path: &str) -> Option<String> {
        self.files.get(&join_home(home, rel_path)).cloned()
    }

    fn write_home_file(&mut self, home: &str, rel_path: &str, contents: &str) -> Result<(), String> {
        self.files.insert(join_home(home, rel_path), contents.to_string());
        Ok(())
    }

    fn remove_desktop_file(&mut self, home: &str, filename: &str) -> Result<(), String> {
        let key = format!("{}/{APPLICATIONS_DIR_REL}/{filename}", home.trim_end_matches('/'));
        self.files.remove(&key);
        self.removed_desktops.push(filename.to_string());
        Ok(())
    }

    fn emit_wayland_commands(&mut self, cmds: &[WaylandCommand]) {
        self.wayland_commands.extend(cmds.iter().cloned());
    }

    fn emit_dbus_messages(&mut self, msgs: &[Message]) {
        self.dbus_messages.extend(msgs.iter().cloned());
    }

    fn deliver_input_event(&mut self, event: &ForeignInputEvent) {
        self.input_events.push(event.clone());
    }

    fn deliver_notification_callback(&mut self, cb: &NotificationCallback) {
        self.notification_callbacks.push(cb.clone());
    }

    fn deliver_tray_event(&mut self, event: &TrayEvent) {
        self.tray_events.push(event.clone());
    }
}

fn join_home(home: &str, rel_path: &str) -> String {
    format!("{}/{}", home.trim_end_matches('/'), rel_path.trim_start_matches('/'))
}
