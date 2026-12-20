//! Clean-room in-memory Keychain Services store (`SecItem*` and
//! `SecKeychain*` generic password helpers).

use crate::error::{ERR_SEC_DUPLICATE_ITEM, ERR_SEC_ITEM_NOT_FOUND, ERR_SEC_PARAM};
use alloc::string::String;
use alloc::vec::Vec;

/// Keychain item class (`kSecClass`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemClass {
    /// `kSecClassGenericPassword`.
    GenericPassword,
    /// `kSecClassCertificate`.
    Certificate,
    /// `kSecClassIdentity`.
    Identity,
    /// `kSecClassKey`.
    Key,
}

/// Attributes stored on a keychain item.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attributes {
    pub account: Option<String>,
    pub service: Option<String>,
    pub label: Option<String>,
    pub application_label: Option<Vec<u8>>,
    pub application_tag: Option<Vec<u8>>,
    pub access_group: Option<String>,
    pub synchronizable: Option<bool>,
    pub accessible: Option<String>,
    pub key_type: Option<String>,
    pub key_size_in_bits: Option<u32>,
    pub can_sign: Option<bool>,
    pub is_permanent: Option<bool>,
    pub creation_date: Option<f64>,
    pub modification_date: Option<f64>,
    pub token_id: Option<String>,
    pub attr_type: Option<u32>,
    pub value_data: Option<Vec<u8>>,
    pub value_ref_id: Option<u64>,
}

/// A stored keychain item.
#[derive(Clone, Debug, PartialEq)]
pub struct KeychainItem {
    pub id: u64,
    pub class: ItemClass,
    pub attrs: Attributes,
}

/// `kSecMatchLimit` options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchLimit {
    /// `kSecMatchLimitOne`.
    One,
    /// `kSecMatchLimitAll`.
    All,
}

/// Query filter for `SecItemCopyMatching`, `SecItemUpdate`, and `SecItemDelete`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub class: Option<ItemClass>,
    pub account: Option<String>,
    pub service: Option<String>,
    pub label: Option<String>,
    pub application_label: Option<Vec<u8>>,
    pub application_tag: Option<Vec<u8>>,
    pub access_group: Option<String>,
    pub token_id: Option<String>,
    pub value_ref_id: Option<u64>,
    pub key_type: Option<String>,
    pub limit: Option<MatchLimit>,
}

impl Query {
    fn matches(&self, item: &KeychainItem) -> bool {
        if let Some(class) = self.class
            && item.class != class
        {
            return false;
        }
        if let Some(ref account) = self.account
            && item.attrs.account.as_deref() != Some(account.as_str())
        {
            return false;
        }
        if let Some(ref service) = self.service
            && item.attrs.service.as_deref() != Some(service.as_str())
        {
            return false;
        }
        if let Some(ref label) = self.label
            && item.attrs.label.as_deref() != Some(label.as_str())
        {
            return false;
        }
        if let Some(ref app_label) = self.application_label
            && item.attrs.application_label.as_deref() != Some(app_label.as_slice())
        {
            return false;
        }
        if let Some(ref app_tag) = self.application_tag
            && item.attrs.application_tag.as_deref() != Some(app_tag.as_slice())
        {
            return false;
        }
        if let Some(ref group) = self.access_group
            && item.attrs.access_group.as_deref() != Some(group.as_str())
        {
            return false;
        }
        if let Some(ref token_id) = self.token_id
            && item.attrs.token_id.as_deref() != Some(token_id.as_str())
        {
            return false;
        }
        if let Some(ref_id) = self.value_ref_id
            && item.attrs.value_ref_id != Some(ref_id)
        {
            return false;
        }
        if let Some(ref key_type) = self.key_type
            && item.attrs.key_type.as_deref() != Some(key_type.as_str())
        {
            return false;
        }
        true
    }
}

/// Apply non-`None` fields from `update` onto `target`.
fn merge_attrs(target: &mut Attributes, update: &Attributes) {
    if let Some(ref v) = update.account {
        target.account = Some(v.clone());
    }
    if let Some(ref v) = update.service {
        target.service = Some(v.clone());
    }
    if let Some(ref v) = update.label {
        target.label = Some(v.clone());
    }
    if let Some(ref v) = update.application_label {
        target.application_label = Some(v.clone());
    }
    if let Some(ref v) = update.application_tag {
        target.application_tag = Some(v.clone());
    }
    if let Some(ref v) = update.access_group {
        target.access_group = Some(v.clone());
    }
    if let Some(v) = update.synchronizable {
        target.synchronizable = Some(v);
    }
    if let Some(ref v) = update.accessible {
        target.accessible = Some(v.clone());
    }
    if let Some(ref v) = update.key_type {
        target.key_type = Some(v.clone());
    }
    if let Some(v) = update.key_size_in_bits {
        target.key_size_in_bits = Some(v);
    }
    if let Some(v) = update.can_sign {
        target.can_sign = Some(v);
    }
    if let Some(v) = update.is_permanent {
        target.is_permanent = Some(v);
    }
    if let Some(v) = update.creation_date {
        target.creation_date = Some(v);
    }
    if let Some(v) = update.modification_date {
        target.modification_date = Some(v);
    }
    if let Some(ref v) = update.token_id {
        target.token_id = Some(v.clone());
    }
    if let Some(v) = update.attr_type {
        target.attr_type = Some(v);
    }
    if let Some(ref v) = update.value_data {
        target.value_data = Some(v.clone());
    }
    if let Some(v) = update.value_ref_id {
        target.value_ref_id = Some(v);
    }
}

/// Check whether two items collide on their class's unique key tuple.
fn unique_key_collides(class: ItemClass, a: &Attributes, b: &Attributes) -> bool {
    match class {
        ItemClass::GenericPassword => a.service == b.service && a.account == b.account,
        ItemClass::Key => {
            a.application_label == b.application_label
                && a.application_tag == b.application_tag
                && a.key_type == b.key_type
                && (a.application_label.is_some() || a.application_tag.is_some())
        }
        ItemClass::Certificate => a.value_data.is_some() && a.value_data == b.value_data,
        ItemClass::Identity => a.label == b.label && a.value_ref_id == b.value_ref_id,
    }
}

/// In-memory keychain store.
#[derive(Clone, Debug)]
pub struct Keychain {
    next_id: u64,
    items: Vec<KeychainItem>,
    pub user_interaction_allowed: bool,
}

impl Default for Keychain {
    fn default() -> Self {
        Self::new()
    }
}

impl Keychain {
    /// Create an empty keychain.
    pub const fn new() -> Self {
        Self { next_id: 1, items: Vec::new(), user_interaction_allowed: true }
    }

    /// Number of stored items.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the keychain is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Add an item (`SecItemAdd`). Returns the assigned item ID or
    /// `ERR_SEC_DUPLICATE_ITEM` on unique key collision.
    pub fn add(&mut self, class: ItemClass, attrs: Attributes) -> Result<u64, i32> {
        if self
            .items
            .iter()
            .any(|existing| existing.class == class && unique_key_collides(class, &existing.attrs, &attrs))
        {
            return Err(ERR_SEC_DUPLICATE_ITEM);
        }
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.items.push(KeychainItem { id, class, attrs });
        Ok(id)
    }

    /// Look up items matching `query` (`SecItemCopyMatching`).
    pub fn copy_matching(&self, query: &Query) -> Result<Vec<KeychainItem>, i32> {
        let limit = query.limit.unwrap_or(MatchLimit::One);
        let mut out = Vec::new();
        for item in &self.items {
            if query.matches(item) {
                out.push(item.clone());
                if limit == MatchLimit::One {
                    break;
                }
            }
        }
        if out.is_empty() { Err(ERR_SEC_ITEM_NOT_FOUND) } else { Ok(out) }
    }

    /// Update matching items (`SecItemUpdate`). Returns the number of updated items.
    ///
    /// Returns `ERR_SEC_DUPLICATE_ITEM` if updating an item would cause its
    /// unique key tuple to collide with another stored item of the same class.
    pub fn update(&mut self, query: &Query, attrs: &Attributes) -> Result<usize, i32> {
        let mut updated_indices = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            if query.matches(item) {
                updated_indices.push(i);
            }
        }
        if updated_indices.is_empty() {
            return Err(ERR_SEC_ITEM_NOT_FOUND);
        }

        // Pre-validate that applying `attrs` produces no duplicate unique keys.
        let mut candidate_items = self.items.clone();
        for &idx in &updated_indices {
            merge_attrs(&mut candidate_items[idx].attrs, attrs);
        }
        for (i, a) in candidate_items.iter().enumerate() {
            for b in candidate_items.iter().skip(i + 1) {
                if a.class == b.class && unique_key_collides(a.class, &a.attrs, &b.attrs) {
                    return Err(ERR_SEC_DUPLICATE_ITEM);
                }
            }
        }

        self.items = candidate_items;
        Ok(updated_indices.len())
    }

    /// Delete matching items (`SecItemDelete`). Returns the number of deleted items.
    pub fn delete(&mut self, query: &Query) -> Result<usize, i32> {
        let before = self.items.len();
        self.items.retain(|item| !query.matches(item));
        let removed = before - self.items.len();
        if removed == 0 { Err(ERR_SEC_ITEM_NOT_FOUND) } else { Ok(removed) }
    }

    /// Look up an item by its internal ID.
    pub fn get_by_id(&self, id: u64) -> Option<&KeychainItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// `SecKeychainAddGenericPassword` helper.
    pub fn add_generic_password(&mut self, service: &str, account: &str, password: &[u8]) -> Result<u64, i32> {
        self.create_from_content(ItemClass::GenericPassword, Some(service), Some(account), password)
    }

    /// `SecKeychainItemModifyAttributesAndData` helper for generic passwords.
    pub fn modify_generic_password(&mut self, service: &str, account: &str, password: &[u8]) -> Result<(), i32> {
        let query = Query {
            class: Some(ItemClass::GenericPassword),
            service: Some(String::from(service)),
            account: Some(String::from(account)),
            limit: Some(MatchLimit::One),
            ..Query::default()
        };
        let attrs = Attributes { value_data: Some(password.to_vec()), ..Attributes::default() };
        self.update(&query, &attrs).map(|_| ())
    }

    /// `SecKeychainFindGenericPassword` helper.
    pub fn find_generic_password(&self, service: &str, account: &str) -> Result<KeychainItem, i32> {
        let query = Query {
            class: Some(ItemClass::GenericPassword),
            service: Some(String::from(service)),
            account: Some(String::from(account)),
            limit: Some(MatchLimit::One),
            ..Query::default()
        };
        let mut found = self.copy_matching(&query)?;
        Ok(found.remove(0))
    }

    /// `SecKeychainItemCreateFromContent` helper for generic passwords.
    pub fn create_from_content(
        &mut self,
        class: ItemClass,
        service: Option<&str>,
        account: Option<&str>,
        data: &[u8],
    ) -> Result<u64, i32> {
        let attrs = Attributes {
            service: service.map(String::from),
            account: account.map(String::from),
            value_data: Some(data.to_vec()),
            ..Attributes::default()
        };
        self.add(class, attrs)
    }

    /// `SecKeychainItemDelete` helper by item ID.
    pub fn delete_item(&mut self, id: u64) -> Result<(), i32> {
        if id == 0 {
            return Err(ERR_SEC_PARAM);
        }
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        if self.items.len() == before { Err(ERR_SEC_ITEM_NOT_FOUND) } else { Ok(()) }
    }
}
