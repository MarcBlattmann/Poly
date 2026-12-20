//! AppleEvent descriptor (`AEDesc`) and event handler registry.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// `noErr` (0).
pub const NO_ERR: i16 = 0;
/// `paramErr` (-50).
pub const PARAM_ERR: i16 = -50;
/// `memFullErr` (-108).
pub const MEM_FULL_ERR: i16 = -108;
/// `errAEDescNotFound` (-1701).
pub const ERR_AE_DESC_NOT_FOUND: i16 = -1701;
/// `errAEEventNotHandled` (-1708).
pub const ERR_AE_EVENT_NOT_HANDLED: i16 = -1708;

/// `typeNull` (`'null'`).
pub const TYPE_NULL: u32 = u32::from_be_bytes(*b"null");
/// `typeAppleEvent` (`'aevt'`).
pub const TYPE_APPLE_EVENT: u32 = u32::from_be_bytes(*b"aevt");
/// `typeAERecord` (`'reco'`).
pub const TYPE_AE_RECORD: u32 = u32::from_be_bytes(*b"reco");
/// `typeAEList` (`'list'`).
pub const TYPE_AE_LIST: u32 = u32::from_be_bytes(*b"list");
/// `typeChar` (`'TEXT'`).
pub const TYPE_CHAR: u32 = u32::from_be_bytes(*b"TEXT");
/// `typeUTF8Text` (`'utf8'`).
pub const TYPE_UTF8_TEXT: u32 = u32::from_be_bytes(*b"utf8");
/// `typeUTF16ExternalRepresentation` (`'ut16'`).
pub const TYPE_UTF16_EXTERNAL: u32 = u32::from_be_bytes(*b"ut16");
/// `typeBoolean` (`'bool'`).
pub const TYPE_BOOLEAN: u32 = u32::from_be_bytes(*b"bool");
/// `typeSInt32` (`'long'`).
pub const TYPE_SINT32: u32 = u32::from_be_bytes(*b"long");
/// `typeSInt64` (`'comp'`).
pub const TYPE_SINT64: u32 = u32::from_be_bytes(*b"comp");
/// `typeWildCard` (`'****'`).
pub const TYPE_WILD_CARD: u32 = u32::from_be_bytes(*b"****");
/// `keyDirectObject` (`'----'`).
pub const KEY_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

/// Owned representation of an AppleEvent descriptor or event record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AeDesc {
    /// Four-character descriptor type (`DescType`).
    pub descriptor_type: u32,
    /// Raw payload bytes.
    pub data: Vec<u8>,
    /// Keyed parameters for `typeAERecord` / `typeAppleEvent` descriptors.
    pub params: BTreeMap<u32, AeDesc>,
    /// Event class when this descriptor is an AppleEvent.
    pub event_class: Option<u32>,
    /// Event ID when this descriptor is an AppleEvent.
    pub event_id: Option<u32>,
}

impl Default for AeDesc {
    fn default() -> Self {
        Self::null()
    }
}

impl AeDesc {
    /// Returns an empty `typeNull` descriptor.
    #[must_use]
    pub const fn null() -> Self {
        Self {
            descriptor_type: TYPE_NULL,
            data: Vec::new(),
            params: BTreeMap::new(),
            event_class: None,
            event_id: None,
        }
    }

    /// Creates a descriptor from a type code and raw byte slice (`AECreateDesc`).
    #[must_use]
    pub fn create(descriptor_type: u32, data: &[u8]) -> Self {
        Self { descriptor_type, data: data.to_vec(), params: BTreeMap::new(), event_class: None, event_id: None }
    }

    /// Creates an AppleEvent descriptor (`AECreateAppleEvent`).
    #[must_use]
    pub fn create_apple_event(event_class: u32, event_id: u32) -> Self {
        Self {
            descriptor_type: TYPE_APPLE_EVENT,
            data: Vec::new(),
            params: BTreeMap::new(),
            event_class: Some(event_class),
            event_id: Some(event_id),
        }
    }

    /// Stores a parameter descriptor under `keyword` (`AEPutParamDesc`).
    pub fn put_param(&mut self, keyword: u32, desc: AeDesc) -> i16 {
        self.params.insert(keyword, desc);
        NO_ERR
    }

    /// Retrieves a parameter descriptor by `keyword` (`AEGetParamDesc`).
    #[must_use]
    pub fn get_param(&self, keyword: u32) -> Option<&AeDesc> {
        self.params.get(&keyword)
    }

    /// Disposes the descriptor contents and resets it to `typeNull` (`AEDisposeDesc`).
    pub fn dispose(&mut self) {
        self.descriptor_type = TYPE_NULL;
        self.data.clear();
        self.params.clear();
        self.event_class = None;
        self.event_id = None;
    }

    /// Returns `true` if this descriptor is `typeNull`.
    #[must_use]
    pub const fn is_null(&self) -> bool {
        self.descriptor_type == TYPE_NULL
    }
}

/// Key identifying an installed AppleEvent handler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AeHandlerKey {
    pub event_class: u32,
    pub event_id: u32,
    pub is_sys_handler: bool,
}

/// Registered handler callback pointer and refcon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AeHandlerEntry {
    pub handler: usize,
    pub refcon: usize,
    pub is_sys_handler: bool,
}

/// Registry of installed AppleEvent handlers.
#[derive(Clone, Debug, Default)]
pub struct AeHandlerRegistry {
    handlers: BTreeMap<AeHandlerKey, AeHandlerEntry>,
}

impl AeHandlerRegistry {
    /// Creates an empty handler registry.
    #[must_use]
    pub const fn new() -> Self {
        Self { handlers: BTreeMap::new() }
    }

    /// Installs or replaces a handler (`AEInstallEventHandler`).
    pub fn install(
        &mut self,
        event_class: u32,
        event_id: u32,
        handler: usize,
        refcon: usize,
        is_sys_handler: bool,
    ) -> i16 {
        if handler == 0 {
            return PARAM_ERR;
        }
        let key = AeHandlerKey { event_class, event_id, is_sys_handler };
        self.handlers.insert(key, AeHandlerEntry { handler, refcon, is_sys_handler });
        NO_ERR
    }

    /// Removes a handler if it matches (`AERemoveEventHandler`).
    ///
    /// If `handler` is `0`, any handler registered for the key is removed.
    pub fn remove(&mut self, event_class: u32, event_id: u32, handler: usize, is_sys_handler: bool) -> i16 {
        let key = AeHandlerKey { event_class, event_id, is_sys_handler };
        match self.handlers.get(&key) {
            Some(entry) if handler == 0 || entry.handler == handler => {
                self.handlers.remove(&key);
                NO_ERR
            }
            _ => ERR_AE_EVENT_NOT_HANDLED,
        }
    }

    /// Looks up the best matching handler for `(event_class, event_id)`.
    ///
    /// Searches application handlers before system handlers, checking exact
    /// match, wildcard ID, wildcard class, then double wildcard.
    #[must_use]
    pub fn lookup(&self, event_class: u32, event_id: u32) -> Option<AeHandlerEntry> {
        let candidates = [
            (event_class, event_id),
            (event_class, TYPE_WILD_CARD),
            (TYPE_WILD_CARD, event_id),
            (TYPE_WILD_CARD, TYPE_WILD_CARD),
        ];
        for is_sys in [false, true] {
            for (c, id) in candidates {
                if let Some(entry) =
                    self.handlers.get(&AeHandlerKey { event_class: c, event_id: id, is_sys_handler: is_sys })
                {
                    return Some(*entry);
                }
            }
        }
        None
    }

    /// Dispatches an AppleEvent via `dispatch` if a matching handler exists.
    ///
    /// Returns `ERR_AE_EVENT_NOT_HANDLED` (`-1708`) when no handler is installed.
    pub fn send_message<F>(&self, event: &AeDesc, dispatch: F) -> i16
    where
        F: FnOnce(AeHandlerEntry) -> i16,
    {
        let (Some(class), Some(id)) = (event.event_class, event.event_id) else {
            return ERR_AE_EVENT_NOT_HANDLED;
        };
        match self.lookup(class, id) {
            Some(entry) => dispatch(entry),
            None => ERR_AE_EVENT_NOT_HANDLED,
        }
    }

    /// Number of installed handlers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.handlers.len()
    }

    /// Returns `true` if no handlers are installed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desc_create_put_get_dispose() {
        let mut evt = AeDesc::create_apple_event(u32::from_be_bytes(*b"GURL"), u32::from_be_bytes(*b"GURL"));
        assert_eq!(evt.descriptor_type, TYPE_APPLE_EVENT);
        assert_eq!(evt.event_class, Some(u32::from_be_bytes(*b"GURL")));
        assert_eq!(evt.event_id, Some(u32::from_be_bytes(*b"GURL")));

        let url = AeDesc::create(TYPE_UTF8_TEXT, b"https://example.com");
        assert_eq!(evt.put_param(KEY_DIRECT_OBJECT, url.clone()), NO_ERR);
        assert_eq!(evt.get_param(KEY_DIRECT_OBJECT), Some(&url));
        assert_eq!(evt.get_param(u32::from_be_bytes(*b"nope")), None);

        evt.dispose();
        assert!(evt.is_null());
        assert!(evt.params.is_empty());
        assert!(evt.data.is_empty());
    }

    #[test]
    fn handler_install_lookup_wildcard_and_remove() {
        let mut reg = AeHandlerRegistry::new();
        let gurl = u32::from_be_bytes(*b"GURL");
        let oapp = u32::from_be_bytes(*b"oapp");
        let aevt = u32::from_be_bytes(*b"aevt");

        assert_eq!(reg.install(gurl, gurl, 0, 0, false), PARAM_ERR);
        assert_eq!(reg.install(gurl, gurl, 0x1000, 42, false), NO_ERR);
        assert_eq!(reg.install(aevt, TYPE_WILD_CARD, 0x2000, 7, false), NO_ERR);
        assert_eq!(reg.install(TYPE_WILD_CARD, TYPE_WILD_CARD, 0x3000, 99, true), NO_ERR);

        let evt_gurl = AeDesc::create_apple_event(gurl, gurl);
        let status = reg.send_message(&evt_gurl, |entry| {
            assert_eq!(entry.handler, 0x1000);
            assert_eq!(entry.refcon, 42);
            NO_ERR
        });
        assert_eq!(status, NO_ERR);

        let evt_oapp = AeDesc::create_apple_event(aevt, oapp);
        assert_eq!(reg.lookup(aevt, oapp).map(|e| e.handler), Some(0x2000));
        assert_eq!(reg.send_message(&evt_oapp, |_| NO_ERR), NO_ERR);

        let evt_other = AeDesc::create_apple_event(0x1111, 0x2222);
        assert_eq!(reg.lookup(0x1111, 0x2222).map(|e| e.handler), Some(0x3000));

        assert_eq!(reg.remove(gurl, gurl, 0x9999, false), ERR_AE_EVENT_NOT_HANDLED);
        assert_eq!(reg.remove(gurl, gurl, 0x1000, false), NO_ERR);
        assert_eq!(reg.remove(TYPE_WILD_CARD, TYPE_WILD_CARD, 0, true), NO_ERR);
        assert_eq!(reg.send_message(&evt_other, |_| NO_ERR), ERR_AE_EVENT_NOT_HANDLED);
    }

    #[test]
    fn send_message_without_handler_returns_not_handled() {
        let reg = AeHandlerRegistry::new();
        let evt = AeDesc::create_apple_event(1, 2);
        assert_eq!(reg.send_message(&evt, |_| NO_ERR), ERR_AE_EVENT_NOT_HANDLED);
    }
}
