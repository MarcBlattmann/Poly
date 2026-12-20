//! Clean-room `UserNotifications.framework` (`<UserNotifications/UserNotifications.h>`).

use alloc::string::String;
use alloc::vec::Vec;

pub const UN_ERROR_DOMAIN: &str = "UNErrorDomain";
pub const UN_NOTIFICATION_ATTACHMENT_OPTIONS_TYPE_HINT_KEY: &str = "UNNotificationAttachmentOptionsTypeHintKey";
pub const UN_NOTIFICATION_DEFAULT_ACTION_IDENTIFIER: &str = "com.apple.UNNotificationDefaultActionIdentifier";
pub const UN_NOTIFICATION_DISMISS_ACTION_IDENTIFIER: &str = "com.apple.UNNotificationDismissActionIdentifier";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotificationContent {
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub category_identifier: String,
    pub thread_identifier: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationRequest {
    pub identifier: String,
    pub content: NotificationContent,
}

/// Clean-room `UNUserNotificationCenter` state.
#[derive(Debug, Default)]
pub struct NotificationCenter {
    pending: Vec<NotificationRequest>,
    delivered: Vec<NotificationRequest>,
    categories: Vec<String>,
    pub authorization_granted: bool,
}

impl NotificationCenter {
    pub const fn new() -> Self {
        Self { pending: Vec::new(), delivered: Vec::new(), categories: Vec::new(), authorization_granted: true }
    }

    pub fn add_request(&mut self, req: NotificationRequest) {
        self.pending.retain(|r| r.identifier != req.identifier);
        self.delivered.retain(|r| r.identifier != req.identifier);
        self.delivered.push(req);
    }

    pub fn remove_pending(&mut self, ids: &[&str]) {
        self.pending.retain(|r| !ids.contains(&r.identifier.as_str()));
    }

    pub fn remove_delivered(&mut self, ids: &[&str]) {
        self.delivered.retain(|r| !ids.contains(&r.identifier.as_str()));
    }

    pub fn remove_all_delivered(&mut self) {
        self.delivered.clear();
    }

    pub fn set_categories(&mut self, ids: Vec<String>) {
        self.categories = ids;
    }

    pub fn pending(&self) -> &[NotificationRequest] {
        &self.pending
    }

    pub fn delivered(&self) -> &[NotificationRequest] {
        &self.delivered
    }

    pub fn categories(&self) -> &[String] {
        &self.categories
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_lifecycle() {
        let mut center = NotificationCenter::new();
        center.add_request(NotificationRequest {
            identifier: String::from("n1"),
            content: NotificationContent { title: String::from("Hello"), ..NotificationContent::default() },
        });
        assert_eq!(center.delivered().len(), 1);
        center.remove_delivered(&["n1"]);
        assert!(center.delivered().is_empty());
    }
}
