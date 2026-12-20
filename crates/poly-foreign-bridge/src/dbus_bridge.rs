//! FreeDesktop Notifications and StatusNotifierItem (tray) D-Bus bridge (Phase 12).
//!
//! Built directly on [`poly_dbus`] (`#![no_std]`, zero I/O) so callers pass
//! encoded D-Bus wire bytes or [`Message`] values across the foreign desktop's
//! session bus:
//!
//! - [`NotificationBridge`] implements the client side of
//!   `org.freedesktop.Notifications` (`Notify`, `CloseNotification`,
//!   `ActionInvoked`, `NotificationClosed`) so Windows toasts / tray balloons
//!   and macOS `UNUserNotificationCenter` notifications appear natively in
//!   GNOME and KDE Plasma.
//! - [`StatusNotifierWatcher`] and [`StatusNotifierBridge`] implement
//!   `org.kde.StatusNotifierWatcher` and `org.kde.StatusNotifierItem` (plus
//!   `org.freedesktop.DBus.Properties`) so Windows `Shell_NotifyIconW` tray
//!   icons and macOS `NSStatusItem` icons appear natively in foreign panels.
//! - [`DbusBridge`] bundles both bridges with a shared D-Bus serial allocator.
//!
//! Sources (public specifications only): Desktop Notifications Specification
//! 1.2, StatusNotifierItem / StatusNotifierWatcher D-Bus interface
//! documentation, and D-Bus Specification 0.43.

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use poly_dbus::bus::errors;
use poly_dbus::message::{Message, MessageType};
use poly_dbus::notifications::{self, Notify, Urgency};
use poly_dbus::wire::Value;

/// Well-known bus name of the StatusNotifierWatcher service.
pub const SNI_WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
/// Object path of the StatusNotifierWatcher service.
pub const SNI_WATCHER_PATH: &str = "/StatusNotifierWatcher";
/// D-Bus interface of the StatusNotifierWatcher service.
pub const SNI_WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";

/// Default object path exposed by a StatusNotifierItem.
pub const SNI_ITEM_PATH: &str = "/StatusNotifierItem";
/// D-Bus interface exposed by a StatusNotifierItem.
pub const SNI_ITEM_INTERFACE: &str = "org.kde.StatusNotifierItem";

/// Standard D-Bus properties interface.
pub const DBUS_PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";

/// D-Bus Specification error name for an unknown object path.
const ERR_UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";
/// D-Bus Specification error name for an unknown interface property.
const ERR_UNKNOWN_PROPERTY: &str = "org.freedesktop.DBus.Error.UnknownProperty";

/// StatusNotifier protocol version (`ProtocolVersion` property).
pub const SNI_PROTOCOL_VERSION: i32 = 0;

/// Origin API that produced a bridged desktop notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotificationSource {
    /// Windows toast notification (`ToastNotificationManager` / Action Center).
    WindowsToast,
    /// Windows legacy tray balloon (`Shell_NotifyIconW` with `NIF_INFO`).
    WindowsBalloon,
    /// macOS notification (`UNUserNotificationCenter` / `NSUserNotification`).
    MacUserNotification,
}

/// Platform-neutral notification waiting to be sent over `org.freedesktop.Notifications`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForeignNotification {
    pub source: NotificationSource,
    pub app_id: String,
    pub app_name: String,
    pub app_icon: String,
    pub title: String,
    pub body: String,
    /// `(action_key, display_label)` pairs.
    pub actions: Vec<(String, String)>,
    pub urgency: Urgency,
    pub category: Option<String>,
    pub transient: bool,
    pub resident: bool,
    /// Timeout in milliseconds (`-1` = server default, `0` = never expire).
    pub timeout_ms: i32,
}

impl ForeignNotification {
    pub fn windows_toast(app_name: impl Into<String>, title: impl Into<String>, body: impl Into<String>) -> Self {
        let name = app_name.into();
        Self {
            source: NotificationSource::WindowsToast,
            app_id: name.clone(),
            app_name: name,
            app_icon: String::new(),
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
            urgency: Urgency::Normal,
            category: None,
            transient: false,
            resident: false,
            timeout_ms: -1,
        }
    }

    pub fn mac_user_notification(
        app_name: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        let name = app_name.into();
        Self {
            source: NotificationSource::MacUserNotification,
            app_id: name.clone(),
            app_name: name,
            app_icon: String::new(),
            title: title.into(),
            body: body.into(),
            actions: Vec::new(),
            urgency: Urgency::Normal,
            category: None,
            transient: false,
            resident: false,
            timeout_ms: -1,
        }
    }

    /// Convert to `poly_dbus::notifications::Notify` with `replaces_id`.
    pub fn to_dbus_notify(&self, replaces_id: u32) -> Notify {
        Notify {
            app_name: self.app_name.clone(),
            replaces_id,
            app_icon: self.app_icon.clone(),
            summary: self.title.clone(),
            body: self.body.clone(),
            actions: self.actions.clone(),
            urgency: self.urgency,
            category: self.category.clone(),
            transient: self.transient,
            resident: self.resident,
            expire_timeout: self.timeout_ms,
        }
    }
}

/// Callback delivered back to Windows / macOS when the foreign notification daemon responds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationCallback {
    /// Server accepted `Notify` and assigned `server_id`.
    Shown { bridge_id: u64, server_id: u32 },
    /// User clicked an action button or notification body (`"default"`).
    ActionInvoked { bridge_id: u64, action_key: String },
    /// Notification closed with a freedesktop `NotificationClosed` reason code.
    Closed { bridge_id: u64, reason: u32 },
}

#[derive(Clone, Debug)]
struct NotificationRecord {
    server_id: Option<u32>,
    notification: ForeignNotification,
}

/// Client-side state machine for `org.freedesktop.Notifications`.
#[derive(Debug)]
pub struct NotificationBridge {
    next_bridge_id: u64,
    records: BTreeMap<u64, NotificationRecord>,
    serial_to_bridge: BTreeMap<u32, u64>,
    server_to_bridge: BTreeMap<u32, u64>,
}

impl Default for NotificationBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationBridge {
    pub fn new() -> Self {
        Self {
            next_bridge_id: 1,
            records: BTreeMap::new(),
            serial_to_bridge: BTreeMap::new(),
            server_to_bridge: BTreeMap::new(),
        }
    }

    pub fn active_count(&self) -> usize {
        self.server_to_bridge.len()
    }

    pub fn pending_count(&self) -> usize {
        self.serial_to_bridge.len()
    }

    pub fn server_id_for(&self, bridge_id: u64) -> Option<u32> {
        self.records.get(&bridge_id).and_then(|r| r.server_id)
    }

    /// Build a `Notify` D-Bus method call (with hints including `transient` and
    /// `resident` when set) and track its `serial -> bridge_id` mapping.
    pub fn submit(
        &mut self,
        serial: u32,
        notification: ForeignNotification,
        replace_bridge_id: Option<u64>,
    ) -> (u64, Message) {
        let (bridge_id, replaces_id) =
            match replace_bridge_id.and_then(|bid| self.records.get(&bid).map(|r| (bid, r.server_id))) {
                Some((bid, Some(sid))) => (bid, sid),
                Some((bid, None)) => (bid, 0),
                None => {
                    let bid = self.next_bridge_id;
                    self.next_bridge_id = self.next_bridge_id.saturating_add(1);
                    (bid, 0)
                }
            };

        let mut msg = notifications::notify_call(&notification.to_dbus_notify(replaces_id));
        // Append transient / resident hints if set (poly_dbus::notify_call omits them).
        if (notification.transient || notification.resident)
            && let Some(Value::Array(_, hints)) = msg.body.get_mut(6)
        {
            if notification.transient {
                hints.push(dict_variant("transient", Value::Bool(true)));
            }
            if notification.resident {
                hints.push(dict_variant("resident", Value::Bool(true)));
            }
        }
        msg.serial = serial;

        self.records.insert(
            bridge_id,
            NotificationRecord { server_id: if replaces_id != 0 { Some(replaces_id) } else { None }, notification },
        );
        self.serial_to_bridge.insert(serial, bridge_id);
        (bridge_id, msg)
    }

    /// Build a `CloseNotification(id)` call for an active notification.
    pub fn close(&self, serial: u32, bridge_id: u64) -> Option<Message> {
        let server_id = self.server_id_for(bridge_id)?;
        let mut msg = Message::method_call(
            Some(notifications::NAME),
            notifications::PATH,
            Some(notifications::INTERFACE),
            "CloseNotification",
            vec![Value::Uint32(server_id)],
        );
        msg.serial = serial;
        Some(msg)
    }

    /// Handle an inbound `MethodReturn`, `Error`, or `org.freedesktop.Notifications` signal.
    pub fn handle_message(&mut self, msg: &Message) -> Option<NotificationCallback> {
        match msg.kind {
            MessageType::MethodReturn => {
                let reply_serial = msg.reply_serial?;
                let bridge_id = self.serial_to_bridge.remove(&reply_serial)?;
                let server_id = msg.body.first().and_then(Value::as_u32)?;
                if let Some(rec) = self.records.get_mut(&bridge_id) {
                    if let Some(old_sid) = rec.server_id
                        && old_sid != server_id
                    {
                        self.server_to_bridge.remove(&old_sid);
                    }
                    rec.server_id = Some(server_id);
                }
                self.server_to_bridge.insert(server_id, bridge_id);
                Some(NotificationCallback::Shown { bridge_id, server_id })
            }
            MessageType::Error => {
                if let Some(reply_serial) = msg.reply_serial
                    && let Some(bridge_id) = self.serial_to_bridge.remove(&reply_serial)
                {
                    if let Some(rec) = self.records.remove(&bridge_id)
                        && let Some(sid) = rec.server_id
                    {
                        self.server_to_bridge.remove(&sid);
                    }
                    return Some(NotificationCallback::Closed { bridge_id, reason: notifications::reason::UNDEFINED });
                }
                None
            }
            MessageType::Signal => {
                if msg.interface.as_deref() != Some(notifications::INTERFACE) {
                    return None;
                }
                match msg.member.as_deref()? {
                    "ActionInvoked" => {
                        let server_id = msg.body.first().and_then(Value::as_u32)?;
                        let action_key = msg.body.get(1).and_then(Value::as_str)?.to_string();
                        let bridge_id = *self.server_to_bridge.get(&server_id)?;
                        Some(NotificationCallback::ActionInvoked { bridge_id, action_key })
                    }
                    "NotificationClosed" => {
                        let server_id = msg.body.first().and_then(Value::as_u32)?;
                        let reason =
                            msg.body.get(1).and_then(Value::as_u32).unwrap_or(notifications::reason::UNDEFINED);
                        let bridge_id = self.server_to_bridge.remove(&server_id)?;
                        let _ = self.records.remove(&bridge_id);
                        Some(NotificationCallback::Closed { bridge_id, reason })
                    }
                    _ => None,
                }
            }
            MessageType::MethodCall => None,
        }
    }

    /// Look up the original notification metadata for a `bridge_id`.
    pub fn notification(&self, bridge_id: u64) -> Option<&ForeignNotification> {
        self.records.get(&bridge_id).map(|r| &r.notification)
    }
}

/// Native API origin of a system tray icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TraySource {
    /// Windows `Shell_NotifyIconW` entry identified by `(hwnd, uID)`.
    WindowsShellNotifyIcon { hwnd: u64, uid: u32 },
    /// macOS `NSStatusBar` / `NSStatusItem` entry.
    MacStatusItem { item_id: u64 },
}

/// `org.kde.StatusNotifierItem.Category` values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrayCategory {
    #[default]
    ApplicationStatus,
    Communications,
    SystemServices,
    Hardware,
}

impl TrayCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ApplicationStatus => "ApplicationStatus",
            Self::Communications => "Communications",
            Self::SystemServices => "SystemServices",
            Self::Hardware => "Hardware",
        }
    }
}

/// `org.kde.StatusNotifierItem.Status` values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TrayStatus {
    Passive,
    #[default]
    Active,
    NeedsAttention,
}

impl TrayStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Passive => "Passive",
            Self::Active => "Active",
            Self::NeedsAttention => "NeedsAttention",
        }
    }
}

/// Icon bitmap encoded in SNI `IconPixmap` wire format: `(width, height, argb32 network byte order)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayIconPixmap {
    pub width: u32,
    pub height: u32,
    /// Big-endian `A, R, G, B` pixel bytes (`4 * width * height`).
    pub argb_network_order: Vec<u8>,
}

impl TrayIconPixmap {
    /// Build a `TrayIconPixmap` from `RGBA` bytes (`[r, g, b, a]`).
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        let expected = pixels.checked_mul(4)?;
        if rgba.len() != expected {
            return None;
        }
        let mut argb = Vec::with_capacity(expected);
        for chunk in rgba.chunks_exact(4) {
            argb.push(chunk[3]); // A
            argb.push(chunk[0]); // R
            argb.push(chunk[1]); // G
            argb.push(chunk[2]); // B
        }
        Some(Self { width, height, argb_network_order: argb })
    }

    fn to_dbus_value(&self) -> Value {
        let bytes = self.argb_network_order.iter().copied().map(Value::Byte).collect();
        Value::Array(
            "(iiay)".into(),
            vec![Value::Struct(vec![
                Value::Int32(self.width as i32),
                Value::Int32(self.height as i32),
                Value::Array("y".into(), bytes),
            ])],
        )
    }
}

/// One tray icon exported as an `org.kde.StatusNotifierItem`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayItem {
    /// Unique `StatusNotifierItem.Id`.
    pub id: String,
    /// Unique or well-known D-Bus name serving this item.
    pub service_name: String,
    /// D-Bus object path (typically `/StatusNotifierItem`).
    pub object_path: String,
    pub source: TraySource,
    pub category: TrayCategory,
    pub status: TrayStatus,
    pub title: String,
    pub icon_name: String,
    pub icon_pixmap: Option<TrayIconPixmap>,
    pub tooltip_title: String,
    pub tooltip_body: String,
    pub menu_path: Option<String>,
    pub item_is_menu: bool,
    pub registered: bool,
}

impl TrayItem {
    /// Construct a tray icon from a Windows `Shell_NotifyIconW` registration.
    pub fn from_windows(hwnd: u64, uid: u32, title: impl Into<String>, icon_name: impl Into<String>) -> Self {
        let id = format!("poly-win-{hwnd:x}-{uid}");
        let service_name = format!("org.kde.StatusNotifierItem-poly-win-{hwnd:x}-{uid}");
        Self {
            id,
            service_name,
            object_path: SNI_ITEM_PATH.to_string(),
            source: TraySource::WindowsShellNotifyIcon { hwnd, uid },
            category: TrayCategory::ApplicationStatus,
            status: TrayStatus::Active,
            title: title.into(),
            icon_name: icon_name.into(),
            icon_pixmap: None,
            tooltip_title: String::new(),
            tooltip_body: String::new(),
            menu_path: None,
            item_is_menu: false,
            registered: false,
        }
    }

    /// Construct a tray icon from a macOS `NSStatusItem` registration.
    pub fn from_macos(item_id: u64, title: impl Into<String>, icon_name: impl Into<String>) -> Self {
        let id = format!("poly-mac-{item_id:x}");
        let service_name = format!("org.kde.StatusNotifierItem-poly-mac-{item_id:x}");
        Self {
            id,
            service_name,
            object_path: SNI_ITEM_PATH.to_string(),
            source: TraySource::MacStatusItem { item_id },
            category: TrayCategory::ApplicationStatus,
            status: TrayStatus::Active,
            title: title.into(),
            icon_name: icon_name.into(),
            icon_pixmap: None,
            tooltip_title: String::new(),
            tooltip_body: String::new(),
            menu_path: None,
            item_is_menu: false,
            registered: false,
        }
    }

    fn tooltip_value(&self) -> Value {
        let pixmaps = Value::Array("(iiay)".into(), Vec::new());
        Value::Struct(vec![
            Value::str(&self.icon_name),
            pixmaps,
            Value::str(&self.tooltip_title),
            Value::str(&self.tooltip_body),
        ])
    }

    fn property_value(&self, name: &str) -> Option<Value> {
        match name {
            "Category" => Some(Value::str(self.category.as_str())),
            "Id" => Some(Value::str(&self.id)),
            "Title" => Some(Value::str(&self.title)),
            "Status" => Some(Value::str(self.status.as_str())),
            "IconName" => Some(Value::str(&self.icon_name)),
            "IconPixmap" => Some(
                self.icon_pixmap
                    .as_ref()
                    .map(TrayIconPixmap::to_dbus_value)
                    .unwrap_or_else(|| Value::Array("(iiay)".into(), Vec::new())),
            ),
            "ToolTip" => Some(self.tooltip_value()),
            "ItemIsMenu" => Some(Value::Bool(self.item_is_menu)),
            "Menu" => Some(Value::Path(self.menu_path.clone().unwrap_or_else(|| "/NO_DBUSMENU".to_string()))),
            _ => None,
        }
    }

    fn all_properties(&self) -> Value {
        let mut entries = Vec::new();
        for key in ["Category", "Id", "Title", "Status", "IconName", "IconPixmap", "ToolTip", "ItemIsMenu", "Menu"] {
            if let Some(val) = self.property_value(key) {
                entries.push(dict_variant(key, val));
            }
        }
        Value::Array("{sv}".into(), entries)
    }
}

/// User interaction delivered from the foreign panel back to a bridged tray icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Activated { id: String, source: TraySource, x: i32, y: i32 },
    SecondaryActivated { id: String, source: TraySource, x: i32, y: i32 },
    ContextMenu { id: String, source: TraySource, x: i32, y: i32 },
    Scrolled { id: String, source: TraySource, delta: i32, horizontal: bool },
}

/// Clean-room state machine for `org.kde.StatusNotifierWatcher`.
#[derive(Debug, Default)]
pub struct StatusNotifierWatcher {
    items: BTreeSet<String>,
    hosts: BTreeSet<String>,
}

impl StatusNotifierWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn registered_items(&self) -> impl Iterator<Item = &str> {
        self.items.iter().map(String::as_str)
    }

    pub fn registered_hosts(&self) -> impl Iterator<Item = &str> {
        self.hosts.iter().map(String::as_str)
    }

    pub fn is_host_registered(&self) -> bool {
        !self.hosts.is_empty()
    }

    /// Handle a D-Bus method call addressed to `/StatusNotifierWatcher`.
    /// Returns `(reply, signals_to_emit)`.
    pub fn handle_call(&mut self, call: &Message) -> (Message, Vec<Message>) {
        let iface = call.interface.as_deref().unwrap_or(SNI_WATCHER_INTERFACE);
        let member = call.member.as_deref().unwrap_or("");
        match (iface, member) {
            (SNI_WATCHER_INTERFACE, "RegisterStatusNotifierItem") => {
                let Some(raw) = call.body.first().and_then(Value::as_str) else {
                    return (
                        Message::error(call, errors::INVALID_ARGS, "RegisterStatusNotifierItem takes (s)"),
                        Vec::new(),
                    );
                };
                let service = if raw.starts_with('/') {
                    match &call.sender {
                        Some(sender) => format!("{sender}{raw}"),
                        None => raw.to_string(),
                    }
                } else {
                    raw.to_string()
                };
                let inserted = self.items.insert(service.clone());
                let signals = if inserted {
                    vec![Message::signal(
                        SNI_WATCHER_PATH,
                        SNI_WATCHER_INTERFACE,
                        "StatusNotifierItemRegistered",
                        vec![Value::str(&service)],
                    )]
                } else {
                    Vec::new()
                };
                (Message::method_return(call, Vec::new()), signals)
            }
            (SNI_WATCHER_INTERFACE, "RegisterStatusNotifierHost") => {
                let Some(host) = call.body.first().and_then(Value::as_str) else {
                    return (
                        Message::error(call, errors::INVALID_ARGS, "RegisterStatusNotifierHost takes (s)"),
                        Vec::new(),
                    );
                };
                let inserted = self.hosts.insert(host.to_string());
                let signals = if inserted {
                    vec![Message::signal(
                        SNI_WATCHER_PATH,
                        SNI_WATCHER_INTERFACE,
                        "StatusNotifierHostRegistered",
                        Vec::new(),
                    )]
                } else {
                    Vec::new()
                };
                (Message::method_return(call, Vec::new()), signals)
            }
            (DBUS_PROPERTIES_INTERFACE, "Get") => {
                let prop = call.body.get(1).and_then(Value::as_str).unwrap_or("");
                let Some(val) = self.property_value(prop) else {
                    return (Message::error(call, ERR_UNKNOWN_PROPERTY, "unknown watcher property"), Vec::new());
                };
                (Message::method_return(call, vec![Value::Variant(Box::new(val))]), Vec::new())
            }
            (DBUS_PROPERTIES_INTERFACE, "GetAll") => {
                let entries = vec![
                    dict_variant("RegisteredStatusNotifierItems", self.items_value()),
                    dict_variant("IsStatusNotifierHostRegistered", Value::Bool(self.is_host_registered())),
                    dict_variant("ProtocolVersion", Value::Int32(SNI_PROTOCOL_VERSION)),
                ];
                (Message::method_return(call, vec![Value::Array("{sv}".into(), entries)]), Vec::new())
            }
            _ => (Message::error(call, errors::UNKNOWN_METHOD, "not a method of StatusNotifierWatcher"), Vec::new()),
        }
    }

    /// Unregister an item service when its owner disconnects or removes the tray icon.
    pub fn unregister_item(&mut self, service_name: &str) -> Option<Message> {
        if self.items.remove(service_name) {
            Some(Message::signal(
                SNI_WATCHER_PATH,
                SNI_WATCHER_INTERFACE,
                "StatusNotifierItemUnregistered",
                vec![Value::str(service_name)],
            ))
        } else {
            None
        }
    }

    fn items_value(&self) -> Value {
        Value::Array("s".into(), self.items.iter().map(|s| Value::str(s)).collect())
    }

    fn property_value(&self, name: &str) -> Option<Value> {
        match name {
            "RegisteredStatusNotifierItems" => Some(self.items_value()),
            "IsStatusNotifierHostRegistered" => Some(Value::Bool(self.is_host_registered())),
            "ProtocolVersion" => Some(Value::Int32(SNI_PROTOCOL_VERSION)),
            _ => None,
        }
    }
}

/// Manages exported Windows/macOS tray items as `org.kde.StatusNotifierItem` D-Bus services.
#[derive(Debug, Default)]
pub struct StatusNotifierBridge {
    items: BTreeMap<String, TrayItem>,
}

impl StatusNotifierBridge {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn item(&self, id: &str) -> Option<&TrayItem> {
        self.items.get(id)
    }

    /// Add or replace a tray item and return the `RegisterStatusNotifierItem` call
    /// to send to `org.kde.StatusNotifierWatcher`.
    pub fn register(&mut self, serial: u32, mut item: TrayItem) -> Message {
        let mut msg = Message::method_call(
            Some(SNI_WATCHER_NAME),
            SNI_WATCHER_PATH,
            Some(SNI_WATCHER_INTERFACE),
            "RegisterStatusNotifierItem",
            vec![Value::str(&item.service_name)],
        );
        msg.serial = serial;
        item.registered = true;
        self.items.insert(item.id.clone(), item);
        msg
    }

    /// Remove a tray item from the bridge, returning its former `service_name`.
    pub fn unregister(&mut self, id: &str) -> Option<TrayItem> {
        self.items.remove(id)
    }

    /// Update a tray item's title and emit `NewTitle`.
    pub fn update_title(&mut self, id: &str, title: impl Into<String>) -> Option<Message> {
        let item = self.items.get_mut(id)?;
        item.title = title.into();
        Some(item_signal(&item.object_path, "NewTitle", Vec::new()))
    }

    /// Update a tray item's icon name/pixmap and emit `NewIcon`.
    pub fn update_icon(
        &mut self,
        id: &str,
        icon_name: impl Into<String>,
        pixmap: Option<TrayIconPixmap>,
    ) -> Option<Message> {
        let item = self.items.get_mut(id)?;
        item.icon_name = icon_name.into();
        item.icon_pixmap = pixmap;
        Some(item_signal(&item.object_path, "NewIcon", Vec::new()))
    }

    /// Update a tray item's tooltip and emit `NewToolTip`.
    pub fn update_tooltip(&mut self, id: &str, title: impl Into<String>, body: impl Into<String>) -> Option<Message> {
        let item = self.items.get_mut(id)?;
        item.tooltip_title = title.into();
        item.tooltip_body = body.into();
        Some(item_signal(&item.object_path, "NewToolTip", Vec::new()))
    }

    /// Update a tray item's status and emit `NewStatus(s)`.
    pub fn update_status(&mut self, id: &str, status: TrayStatus) -> Option<Message> {
        let item = self.items.get_mut(id)?;
        item.status = status;
        Some(item_signal(&item.object_path, "NewStatus", vec![Value::str(status.as_str())]))
    }

    /// Handle an inbound method call targeting an exported `StatusNotifierItem`.
    /// Returns `(reply, optional_tray_event)`.
    pub fn handle_item_call(&self, id: &str, call: &Message) -> (Message, Option<TrayEvent>) {
        let Some(item) = self.items.get(id) else {
            return (Message::error(call, ERR_UNKNOWN_OBJECT, "unknown StatusNotifierItem"), None);
        };
        let iface = call.interface.as_deref().unwrap_or(SNI_ITEM_INTERFACE);
        let member = call.member.as_deref().unwrap_or("");
        match (iface, member) {
            (SNI_ITEM_INTERFACE, "Activate") => {
                let (x, y) = xy_args(call);
                (
                    Message::method_return(call, Vec::new()),
                    Some(TrayEvent::Activated { id: item.id.clone(), source: item.source, x, y }),
                )
            }
            (SNI_ITEM_INTERFACE, "SecondaryActivate") => {
                let (x, y) = xy_args(call);
                (
                    Message::method_return(call, Vec::new()),
                    Some(TrayEvent::SecondaryActivated { id: item.id.clone(), source: item.source, x, y }),
                )
            }
            (SNI_ITEM_INTERFACE, "ContextMenu") => {
                let (x, y) = xy_args(call);
                (
                    Message::method_return(call, Vec::new()),
                    Some(TrayEvent::ContextMenu { id: item.id.clone(), source: item.source, x, y }),
                )
            }
            (SNI_ITEM_INTERFACE, "Scroll") => {
                let Some(delta) = call.body.first().and_then(Value::as_i32) else {
                    return (Message::error(call, errors::INVALID_ARGS, "Scroll takes (is)"), None);
                };
                let orientation = call.body.get(1).and_then(Value::as_str).unwrap_or("vertical");
                let horizontal = orientation.eq_ignore_ascii_case("horizontal");
                (
                    Message::method_return(call, Vec::new()),
                    Some(TrayEvent::Scrolled { id: item.id.clone(), source: item.source, delta, horizontal }),
                )
            }
            (DBUS_PROPERTIES_INTERFACE, "Get") => {
                let prop = call.body.get(1).and_then(Value::as_str).unwrap_or("");
                let Some(val) = item.property_value(prop) else {
                    return (Message::error(call, ERR_UNKNOWN_PROPERTY, "unknown StatusNotifierItem property"), None);
                };
                (Message::method_return(call, vec![Value::Variant(Box::new(val))]), None)
            }
            (DBUS_PROPERTIES_INTERFACE, "GetAll") => (Message::method_return(call, vec![item.all_properties()]), None),
            _ => (Message::error(call, errors::UNKNOWN_METHOD, "not a method of StatusNotifierItem"), None),
        }
    }
}

/// Combined façade owning both [`NotificationBridge`] and [`StatusNotifierBridge`]
/// with a single monotonically increasing D-Bus message serial allocator.
#[derive(Debug)]
pub struct DbusBridge {
    next_serial: u32,
    pub notifications: NotificationBridge,
    pub tray: StatusNotifierBridge,
}

impl Default for DbusBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl DbusBridge {
    pub fn new() -> Self {
        Self { next_serial: 1, notifications: NotificationBridge::new(), tray: StatusNotifierBridge::new() }
    }

    pub fn alloc_serial(&mut self) -> u32 {
        let s = self.next_serial;
        self.next_serial = self.next_serial.saturating_add(1);
        s
    }

    pub fn send_notification(
        &mut self,
        notification: ForeignNotification,
        replace_bridge_id: Option<u64>,
    ) -> (u64, Message) {
        let serial = self.alloc_serial();
        self.notifications.submit(serial, notification, replace_bridge_id)
    }

    pub fn close_notification(&mut self, bridge_id: u64) -> Option<Message> {
        let serial = self.alloc_serial();
        self.notifications.close(serial, bridge_id)
    }

    pub fn register_tray_item(&mut self, item: TrayItem) -> Message {
        let serial = self.alloc_serial();
        self.tray.register(serial, item)
    }
}

fn dict_variant(key: &str, value: Value) -> Value {
    Value::DictEntry(Box::new(Value::str(key)), Box::new(Value::Variant(Box::new(value))))
}

fn item_signal(path: &str, member: &str, body: Vec<Value>) -> Message {
    Message::signal(path, SNI_ITEM_INTERFACE, member, body)
}

fn xy_args(call: &Message) -> (i32, i32) {
    let x = call.body.first().and_then(Value::as_i32).unwrap_or(0);
    let y = call.body.get(1).and_then(Value::as_i32).unwrap_or(0);
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_full_lifecycle_and_wire_roundtrip() {
        let mut bridge = DbusBridge::new();
        let mut n = ForeignNotification::windows_toast("Outlook", "New Email", "Meeting at 15:00");
        n.actions = vec![("default".into(), "Open".into()), ("snooze".into(), "Snooze".into())];
        n.urgency = Urgency::Critical;
        n.category = Some("email.arrived".into());
        n.transient = true;
        n.timeout_ms = 8000;

        let (bid, call) = bridge.send_notification(n, None);
        let decoded = Message::decode(&call.encode(call.serial)).unwrap();
        assert_eq!(decoded.signature(), "susssasa{sv}i");
        match notifications::parse(&decoded).unwrap() {
            notifications::Request::Notify(parsed) => {
                assert_eq!(parsed.app_name, "Outlook");
                assert_eq!(parsed.summary, "New Email");
                assert_eq!(parsed.urgency, Urgency::Critical);
                assert!(parsed.transient);
                assert_eq!(parsed.actions.len(), 2);
            }
            other => panic!("unexpected request: {other:?}"),
        }

        // Server returns notification ID 42.
        let reply = notifications::notify_reply(&decoded, 42);
        let cb = bridge.notifications.handle_message(&reply);
        assert_eq!(cb, Some(NotificationCallback::Shown { bridge_id: bid, server_id: 42 }));
        assert_eq!(bridge.notifications.active_count(), 1);
        assert_eq!(bridge.notifications.pending_count(), 0);

        // User clicks "Open" action.
        let action_sig = notifications::action_signal(42, "default");
        assert_eq!(
            bridge.notifications.handle_message(&action_sig),
            Some(NotificationCallback::ActionInvoked { bridge_id: bid, action_key: "default".into() })
        );

        // Replacement reuses bridge_id and passes replaces_id = 42.
        let updated = ForeignNotification::mac_user_notification("Mail", "2 New Emails", "Updated body");
        let (bid2, replace_call) = bridge.send_notification(updated, Some(bid));
        assert_eq!(bid2, bid);
        assert_eq!(replace_call.body[1], Value::Uint32(42));
        let replace_reply = notifications::notify_reply(&replace_call, 43);
        assert_eq!(
            bridge.notifications.handle_message(&replace_reply),
            Some(NotificationCallback::Shown { bridge_id: bid, server_id: 43 })
        );
        assert_eq!(bridge.notifications.active_count(), 1);

        // CloseNotification encodes the active server ID 43.
        let close_call = bridge.close_notification(bid).unwrap();
        assert_eq!(close_call.member.as_deref(), Some("CloseNotification"));
        assert_eq!(close_call.body, vec![Value::Uint32(43)]);

        // NotificationClosed clears state.
        let closed_sig = notifications::closed_signal(43, notifications::reason::CLOSED);
        assert_eq!(
            bridge.notifications.handle_message(&closed_sig),
            Some(NotificationCallback::Closed { bridge_id: bid, reason: notifications::reason::CLOSED })
        );
        assert_eq!(bridge.notifications.active_count(), 0);
        assert!(bridge.notifications.notification(bid).is_none());
    }

    #[test]
    fn status_notifier_watcher_and_item_lifecycle() {
        let mut bridge = DbusBridge::new();
        let mut watcher = StatusNotifierWatcher::new();

        // Register a host (KDE Plasma panel / GNOME AppIndicator extension).
        let host_call = Message::method_call(
            Some(SNI_WATCHER_NAME),
            SNI_WATCHER_PATH,
            Some(SNI_WATCHER_INTERFACE),
            "RegisterStatusNotifierHost",
            vec![Value::str("org.kde.StatusNotifierHost-1")],
        );
        let (_, host_sigs) = watcher.handle_call(&host_call);
        assert_eq!(host_sigs.len(), 1);
        assert_eq!(host_sigs[0].member.as_deref(), Some("StatusNotifierHostRegistered"));
        assert!(watcher.is_host_registered());

        // Export a Windows Shell_NotifyIconW item with RGBA -> ARGB network-order pixmap.
        let mut win_item = TrayItem::from_windows(0x1234, 7, "Poly Sync", "folder-sync");
        win_item.icon_pixmap = TrayIconPixmap::from_rgba(1, 1, &[0x11, 0x22, 0x33, 0xFF]);
        assert_eq!(win_item.icon_pixmap.as_ref().unwrap().argb_network_order, vec![0xFF, 0x11, 0x22, 0x33]);
        let item_id = win_item.id.clone();
        let service_name = win_item.service_name.clone();

        let reg_call = bridge.register_tray_item(win_item);
        let (_, reg_sigs) = watcher.handle_call(&reg_call);
        assert_eq!(reg_sigs.len(), 1);
        assert_eq!(reg_sigs[0].member.as_deref(), Some("StatusNotifierItemRegistered"));
        assert_eq!(watcher.registered_items().collect::<Vec<_>>(), vec![service_name.as_str()]);

        // Watcher GetAll properties round-trip.
        let get_all = Message::method_call(
            Some(SNI_WATCHER_NAME),
            SNI_WATCHER_PATH,
            Some(DBUS_PROPERTIES_INTERFACE),
            "GetAll",
            vec![Value::str(SNI_WATCHER_INTERFACE)],
        );
        let (reply, _) = watcher.handle_call(&get_all);
        let decoded_reply = Message::decode(&reply.encode(9)).unwrap();
        assert_eq!(decoded_reply.signature(), "a{sv}");

        // Status updates emit the right SNI signals.
        assert_eq!(bridge.tray.update_title(&item_id, "Syncing...").unwrap().member.as_deref(), Some("NewTitle"));
        assert_eq!(
            bridge.tray.update_icon(&item_id, "emblem-synchronizing", None).unwrap().member.as_deref(),
            Some("NewIcon")
        );
        assert_eq!(
            bridge.tray.update_tooltip(&item_id, "Poly Sync", "3 files left").unwrap().member.as_deref(),
            Some("NewToolTip")
        );
        let status_sig = bridge.tray.update_status(&item_id, TrayStatus::NeedsAttention).unwrap();
        assert_eq!(status_sig.member.as_deref(), Some("NewStatus"));
        assert_eq!(status_sig.body, vec![Value::str("NeedsAttention")]);

        // Item GetAll properties exposes updated values.
        let item_get_all = Message::method_call(
            Some(&service_name),
            SNI_ITEM_PATH,
            Some(DBUS_PROPERTIES_INTERFACE),
            "GetAll",
            vec![Value::str(SNI_ITEM_INTERFACE)],
        );
        let (item_props, _) = bridge.tray.handle_item_call(&item_id, &item_get_all);
        assert_eq!(item_props.signature(), "a{sv}");

        // Activate / SecondaryActivate / ContextMenu / Scroll dispatch back as TrayEvent.
        let activate = Message::method_call(
            Some(&service_name),
            SNI_ITEM_PATH,
            Some(SNI_ITEM_INTERFACE),
            "Activate",
            vec![Value::Int32(120), Value::Int32(24)],
        );
        let (_, ev) = bridge.tray.handle_item_call(&item_id, &activate);
        assert_eq!(
            ev,
            Some(TrayEvent::Activated {
                id: item_id.clone(),
                source: TraySource::WindowsShellNotifyIcon { hwnd: 0x1234, uid: 7 },
                x: 120,
                y: 24,
            })
        );

        let scroll = Message::method_call(
            Some(&service_name),
            SNI_ITEM_PATH,
            Some(SNI_ITEM_INTERFACE),
            "Scroll",
            vec![Value::Int32(-1), Value::str("horizontal")],
        );
        let (_, sev) = bridge.tray.handle_item_call(&item_id, &scroll);
        assert_eq!(
            sev,
            Some(TrayEvent::Scrolled {
                id: item_id.clone(),
                source: TraySource::WindowsShellNotifyIcon { hwnd: 0x1234, uid: 7 },
                delta: -1,
                horizontal: true,
            })
        );

        // Unregister removes item from both bridge and watcher.
        let removed = bridge.tray.unregister(&item_id).unwrap();
        let unreg_sig = watcher.unregister_item(&removed.service_name).unwrap();
        assert_eq!(unreg_sig.member.as_deref(), Some("StatusNotifierItemUnregistered"));
        assert_eq!(watcher.registered_items().count(), 0);
        assert!(bridge.tray.is_empty());
    }

    #[test]
    fn notification_error_cleans_up_pending_and_macos_tray_context_menu() {
        let mut bridge = DbusBridge::new();
        let (bid, call) =
            bridge.send_notification(ForeignNotification::mac_user_notification("Finder", "Done", "Copied"), None);
        let err_reply = Message::error(&call, errors::SERVICE_UNKNOWN, "no daemon");
        assert_eq!(
            bridge.notifications.handle_message(&err_reply),
            Some(NotificationCallback::Closed { bridge_id: bid, reason: notifications::reason::UNDEFINED })
        );
        assert_eq!(bridge.notifications.pending_count(), 0);
        assert_eq!(bridge.notifications.active_count(), 0);

        let mac_item = TrayItem::from_macos(0xABCD, "MenuBarApp", "star");
        let mac_id = mac_item.id.clone();
        let service = mac_item.service_name.clone();
        let _ = bridge.register_tray_item(mac_item);

        let ctx_call = Message::method_call(
            Some(&service),
            SNI_ITEM_PATH,
            Some(SNI_ITEM_INTERFACE),
            "ContextMenu",
            vec![Value::Int32(10), Value::Int32(20)],
        );
        let (_, ev) = bridge.tray.handle_item_call(&mac_id, &ctx_call);
        assert_eq!(
            ev,
            Some(TrayEvent::ContextMenu {
                id: mac_id.clone(),
                source: TraySource::MacStatusItem { item_id: 0xABCD },
                x: 10,
                y: 20,
            })
        );

        let sec_call = Message::method_call(
            Some(&service),
            SNI_ITEM_PATH,
            Some(SNI_ITEM_INTERFACE),
            "SecondaryActivate",
            vec![Value::Int32(12), Value::Int32(22)],
        );
        let (_, ev) = bridge.tray.handle_item_call(&mac_id, &sec_call);
        assert_eq!(
            ev,
            Some(TrayEvent::SecondaryActivated {
                id: mac_id.clone(),
                source: TraySource::MacStatusItem { item_id: 0xABCD },
                x: 12,
                y: 22,
            })
        );

        let bad_prop = Message::method_call(
            Some(&service),
            SNI_ITEM_PATH,
            Some(DBUS_PROPERTIES_INTERFACE),
            "Get",
            vec![Value::str(SNI_ITEM_INTERFACE), Value::str("DoesNotExist")],
        );
        let (reply, _) = bridge.tray.handle_item_call(&mac_id, &bad_prop);
        assert_eq!(reply.error_name.as_deref(), Some(ERR_UNKNOWN_PROPERTY));
    }
}
