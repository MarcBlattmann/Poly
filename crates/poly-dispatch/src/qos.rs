//! Quality of Service (QoS) classes, legacy queue priorities, global queue
//! descriptors, and the interned static [`QueueAttr`] table.

/// User-interactive QoS class (highest responsiveness).
pub const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;

/// User-initiated QoS class.
pub const QOS_CLASS_USER_INITIATED: u32 = 0x19;

/// Default QoS class.
pub const QOS_CLASS_DEFAULT: u32 = 0x15;

/// Utility QoS class.
pub const QOS_CLASS_UTILITY: u32 = 0x11;

/// Background QoS class.
pub const QOS_CLASS_BACKGROUND: u32 = 0x09;

/// Unspecified QoS class.
pub const QOS_CLASS_UNSPECIFIED: u32 = 0x00;

/// Minimum legal QoS relative priority (`-15`).
pub const QOS_MIN_RELATIVE_PRIORITY: i32 = -15;

/// Legacy global queue priority: high (maps to `UserInitiated`).
pub const DISPATCH_QUEUE_PRIORITY_HIGH: isize = 2;

/// Legacy global queue priority: default (maps to `Default`).
pub const DISPATCH_QUEUE_PRIORITY_DEFAULT: isize = 0;

/// Legacy global queue priority: low (maps to `Utility`).
pub const DISPATCH_QUEUE_PRIORITY_LOW: isize = -2;

/// Legacy global queue priority: background (`i16::MIN`, maps to `Background`).
pub const DISPATCH_QUEUE_PRIORITY_BACKGROUND: isize = i16::MIN as isize;

/// Valid QoS classes in canonical table order (6 entries).
const VALID_QOS_CLASSES: [u32; 6] = [
    QOS_CLASS_UNSPECIFIED,
    QOS_CLASS_BACKGROUND,
    QOS_CLASS_UTILITY,
    QOS_CLASS_DEFAULT,
    QOS_CLASS_USER_INITIATED,
    QOS_CLASS_USER_INTERACTIVE,
];

/// Returns `true` if `qos_class` is one of the 6 defined macOS QoS classes.
#[inline]
pub const fn is_valid_qos_class(qos_class: u32) -> bool {
    qos_class_index(qos_class).is_some()
}

/// Maps a valid QoS class to its index `0..6` in [`QUEUE_ATTR_TABLE`].
#[inline]
const fn qos_class_index(qos_class: u32) -> Option<usize> {
    match qos_class {
        QOS_CLASS_UNSPECIFIED => Some(0),
        QOS_CLASS_BACKGROUND => Some(1),
        QOS_CLASS_UTILITY => Some(2),
        QOS_CLASS_DEFAULT => Some(3),
        QOS_CLASS_USER_INITIATED => Some(4),
        QOS_CLASS_USER_INTERACTIVE => Some(5),
        _ => None,
    }
}

/// Identifies one of the system's global concurrent root queues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlobalQueueKind {
    /// User-interactive root queue.
    UserInteractive,
    /// User-initiated root queue.
    UserInitiated,
    /// Default root queue.
    Default,
    /// Utility root queue.
    Utility,
    /// Background root queue.
    Background,
    /// Default overcommit root queue (internal default target).
    DefaultOvercommit,
}

impl GlobalQueueKind {
    /// Maps a `dispatch_get_global_queue(identifier, flags)` pair to a
    /// [`GlobalQueueKind`].
    ///
    /// Returns `None` if `flags != 0` or `identifier` is not a recognized QoS
    /// class or legacy queue priority.
    pub const fn from_identifier(id: isize, flags: usize) -> Option<Self> {
        if flags != 0 {
            return None;
        }
        match id {
            33 => Some(Self::UserInteractive),
            25 | DISPATCH_QUEUE_PRIORITY_HIGH => Some(Self::UserInitiated),
            21 | DISPATCH_QUEUE_PRIORITY_DEFAULT => Some(Self::Default),
            17 | DISPATCH_QUEUE_PRIORITY_LOW => Some(Self::Utility),
            9 | DISPATCH_QUEUE_PRIORITY_BACKGROUND => Some(Self::Background),
            _ => None,
        }
    }

    /// Returns the NUL-terminated static label for this global queue.
    pub const fn label(self) -> &'static [u8] {
        match self {
            Self::UserInteractive => b"com.apple.root.user-interactive-qos\0",
            Self::UserInitiated => b"com.apple.root.user-initiated-qos\0",
            Self::Default => b"com.apple.root.default-qos\0",
            Self::Utility => b"com.apple.root.utility-qos\0",
            Self::Background => b"com.apple.root.background-qos\0",
            Self::DefaultOvercommit => b"com.apple.root.default-qos.overcommit\0",
        }
    }

    /// Returns the QoS class reported by `dispatch_queue_get_qos_class`.
    ///
    /// For `Default` and `DefaultOvercommit`, macOS reports
    /// [`QOS_CLASS_UNSPECIFIED`] (`0`).
    pub const fn reported_qos_class(self) -> u32 {
        match self {
            Self::UserInteractive => QOS_CLASS_USER_INTERACTIVE,
            Self::UserInitiated => QOS_CLASS_USER_INITIATED,
            Self::Default | Self::DefaultOvercommit => QOS_CLASS_UNSPECIFIED,
            Self::Utility => QOS_CLASS_UTILITY,
            Self::Background => QOS_CLASS_BACKGROUND,
        }
    }

    /// Returns the effective scheduling QoS class (`QOS_CLASS_DEFAULT` for
    /// `Default` / `DefaultOvercommit`).
    pub const fn effective_qos_class(self) -> u32 {
        match self {
            Self::UserInteractive => QOS_CLASS_USER_INTERACTIVE,
            Self::UserInitiated => QOS_CLASS_USER_INITIATED,
            Self::Default | Self::DefaultOvercommit => QOS_CLASS_DEFAULT,
            Self::Utility => QOS_CLASS_UTILITY,
            Self::Background => QOS_CLASS_BACKGROUND,
        }
    }
}

/// Immutable queue creation attributes (concurrency, QoS class, and relative
/// priority).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueAttr {
    /// `true` for a concurrent queue, `false` for a serial queue.
    pub concurrent: bool,
    /// QoS class (`QOS_CLASS_*`).
    pub qos_class: u32,
    /// Relative priority within the QoS class (`0` down to `-15`).
    pub relative_priority: i32,
}

/// Constant concurrent queue attribute (`DISPATCH_QUEUE_CONCURRENT`).
pub const CONCURRENT_ATTR: QueueAttr =
    QueueAttr { concurrent: true, qos_class: QOS_CLASS_UNSPECIFIED, relative_priority: 0 };

/// Constant serial queue attribute (`DISPATCH_QUEUE_SERIAL` equivalent).
pub const SERIAL_ATTR: QueueAttr =
    QueueAttr { concurrent: false, qos_class: QOS_CLASS_UNSPECIFIED, relative_priority: 0 };

const fn build_attr_table() -> [[[QueueAttr; 16]; 6]; 2] {
    let mut table = [[[SERIAL_ATTR; 16]; 6]; 2];
    let mut conc = 0usize;
    while conc < 2 {
        let mut qos_idx = 0usize;
        while qos_idx < 6 {
            let mut prio_idx = 0usize;
            while prio_idx < 16 {
                table[conc][qos_idx][prio_idx] = QueueAttr {
                    concurrent: conc == 1,
                    qos_class: VALID_QOS_CLASSES[qos_idx],
                    relative_priority: -(prio_idx as i32),
                };
                prio_idx += 1;
            }
            qos_idx += 1;
        }
        conc += 1;
    }
    table
}

/// Static interned table of all 192 valid `(concurrency, qos_class, rel_prio)`
/// queue attribute combinations (`2 * 6 * 16`).
static QUEUE_ATTR_TABLE: [[[QueueAttr; 16]; 6]; 2] = build_attr_table();

/// Returns a canonical `'static` reference to the default concurrent attribute
/// inside [`QUEUE_ATTR_TABLE`].
#[inline]
pub fn concurrent_attr() -> &'static QueueAttr {
    &QUEUE_ATTR_TABLE[1][0][0]
}

/// Implements `dispatch_queue_attr_make_with_qos_class`.
///
/// Returns a shared `'static` pointer from the 192-entry static attribute table
/// so identical `(concurrent, qos_class, rel_prio)` combinations always compare
/// equal by pointer identity, matching macOS.
///
/// Returns `None` if `qos_class` is invalid or `rel_prio` is outside `-15..=0`.
pub fn attr_make_with_qos_class(base: Option<&QueueAttr>, qos_class: u32, rel_prio: i32) -> Option<&'static QueueAttr> {
    if !(QOS_MIN_RELATIVE_PRIORITY..=0).contains(&rel_prio) {
        return None;
    }
    let qos_idx = qos_class_index(qos_class)?;
    let conc_idx = usize::from(base.is_some_and(|b| b.concurrent));
    let prio_idx = (-rel_prio) as usize;
    Some(&QUEUE_ATTR_TABLE[conc_idx][qos_idx][prio_idx])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qos_and_priority_constants() {
        assert_eq!(QOS_CLASS_USER_INTERACTIVE, 0x21);
        assert_eq!(QOS_CLASS_USER_INITIATED, 0x19);
        assert_eq!(QOS_CLASS_DEFAULT, 0x15);
        assert_eq!(QOS_CLASS_UTILITY, 0x11);
        assert_eq!(QOS_CLASS_BACKGROUND, 0x09);
        assert_eq!(QOS_CLASS_UNSPECIFIED, 0x00);

        assert_eq!(DISPATCH_QUEUE_PRIORITY_HIGH, 2);
        assert_eq!(DISPATCH_QUEUE_PRIORITY_DEFAULT, 0);
        assert_eq!(DISPATCH_QUEUE_PRIORITY_LOW, -2);
        assert_eq!(DISPATCH_QUEUE_PRIORITY_BACKGROUND, -32768);
    }

    #[test]
    fn global_queue_identifier_mapping() {
        assert_eq!(GlobalQueueKind::from_identifier(33, 0), Some(GlobalQueueKind::UserInteractive));
        assert_eq!(GlobalQueueKind::from_identifier(25, 0), Some(GlobalQueueKind::UserInitiated));
        assert_eq!(GlobalQueueKind::from_identifier(2, 0), Some(GlobalQueueKind::UserInitiated));
        assert_eq!(GlobalQueueKind::from_identifier(21, 0), Some(GlobalQueueKind::Default));
        assert_eq!(GlobalQueueKind::from_identifier(0, 0), Some(GlobalQueueKind::Default));
        assert_eq!(GlobalQueueKind::from_identifier(17, 0), Some(GlobalQueueKind::Utility));
        assert_eq!(GlobalQueueKind::from_identifier(-2, 0), Some(GlobalQueueKind::Utility));
        assert_eq!(GlobalQueueKind::from_identifier(9, 0), Some(GlobalQueueKind::Background));
        assert_eq!(GlobalQueueKind::from_identifier(-32768, 0), Some(GlobalQueueKind::Background));

        // Non-zero flags always rejected.
        assert_eq!(GlobalQueueKind::from_identifier(0, 1), None);
        assert_eq!(GlobalQueueKind::from_identifier(33, 0x10), None);

        // Unknown identifiers rejected.
        assert_eq!(GlobalQueueKind::from_identifier(1, 0), None);
        assert_eq!(GlobalQueueKind::from_identifier(-1, 0), None);
        assert_eq!(GlobalQueueKind::from_identifier(99, 0), None);
    }

    #[test]
    fn global_queue_labels_and_qos() {
        let cases = [
            (GlobalQueueKind::UserInteractive, &b"com.apple.root.user-interactive-qos\0"[..], 33, 33),
            (GlobalQueueKind::UserInitiated, &b"com.apple.root.user-initiated-qos\0"[..], 25, 25),
            (GlobalQueueKind::Default, &b"com.apple.root.default-qos\0"[..], 0, 21),
            (GlobalQueueKind::Utility, &b"com.apple.root.utility-qos\0"[..], 17, 17),
            (GlobalQueueKind::Background, &b"com.apple.root.background-qos\0"[..], 9, 9),
            (GlobalQueueKind::DefaultOvercommit, &b"com.apple.root.default-qos.overcommit\0"[..], 0, 21),
        ];

        for (kind, expected_label, reported, effective) in cases {
            assert_eq!(kind.label(), expected_label);
            assert_eq!(kind.label().last(), Some(&0));
            assert_eq!(kind.reported_qos_class(), reported);
            assert_eq!(kind.effective_qos_class(), effective);
        }
    }

    #[test]
    fn attr_table_pointer_equality_and_validation() {
        // Same parameters return identical static pointers.
        let a1 = attr_make_with_qos_class(None, QOS_CLASS_UTILITY, -5).unwrap();
        let a2 = attr_make_with_qos_class(Some(&SERIAL_ATTR), QOS_CLASS_UTILITY, -5).unwrap();
        assert!(core::ptr::eq(a1, a2));
        assert!(!a1.concurrent);
        assert_eq!(a1.qos_class, QOS_CLASS_UTILITY);
        assert_eq!(a1.relative_priority, -5);

        // Chaining preserves concurrency and returns same static pointer.
        let c1 = attr_make_with_qos_class(Some(&CONCURRENT_ATTR), QOS_CLASS_USER_INITIATED, -15).unwrap();
        let c2 = attr_make_with_qos_class(Some(c1), QOS_CLASS_USER_INITIATED, -15).unwrap();
        assert!(core::ptr::eq(c1, c2));
        assert!(c1.concurrent);
        assert_eq!(c1.qos_class, QOS_CLASS_USER_INITIATED);
        assert_eq!(c1.relative_priority, -15);

        // Overwriting QoS on an existing concurrent attr preserves concurrency.
        let c3 = attr_make_with_qos_class(Some(c1), QOS_CLASS_BACKGROUND, 0).unwrap();
        assert!(c3.concurrent);
        assert_eq!(c3.qos_class, QOS_CLASS_BACKGROUND);
        assert_eq!(c3.relative_priority, 0);
        assert!(!core::ptr::eq(c1, c3));

        // Concurrent unspecified 0 matches concurrent_attr().
        let c0 = attr_make_with_qos_class(Some(&CONCURRENT_ATTR), QOS_CLASS_UNSPECIFIED, 0).unwrap();
        assert!(core::ptr::eq(c0, concurrent_attr()));

        // All 192 combinations are valid and distinct.
        let mut count = 0usize;
        for base in [None, Some(&CONCURRENT_ATTR)] {
            for qos in VALID_QOS_CLASSES {
                for prio in QOS_MIN_RELATIVE_PRIORITY..=0 {
                    let attr = attr_make_with_qos_class(base, qos, prio).unwrap();
                    assert_eq!(attr.concurrent, base.is_some());
                    assert_eq!(attr.qos_class, qos);
                    assert_eq!(attr.relative_priority, prio);
                    count += 1;
                }
            }
        }
        assert_eq!(count, 192);

        // Invalid QoS classes and relative priorities rejected.
        assert!(attr_make_with_qos_class(None, 0x10, 0).is_none());
        assert!(attr_make_with_qos_class(None, 0xFF, 0).is_none());
        assert!(attr_make_with_qos_class(None, QOS_CLASS_DEFAULT, 1).is_none());
        assert!(attr_make_with_qos_class(None, QOS_CLASS_DEFAULT, -16).is_none());
        assert!(attr_make_with_qos_class(Some(&CONCURRENT_ATTR), QOS_CLASS_DEFAULT, i32::MIN).is_none());
    }
}
