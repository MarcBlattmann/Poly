//! Pure-Rust state structures for Darwin `posix_spawnattr_t` and
//! `posix_spawn_file_actions_t` (`<spawn.h>`).

// Darwin <spawn.h> attribute flags.
pub const POSIX_SPAWN_RESETIDS: i16 = 0x0001;
pub const POSIX_SPAWN_SETPGROUP: i16 = 0x0002;
pub const POSIX_SPAWN_SETSIGDEF: i16 = 0x0004;
pub const POSIX_SPAWN_SETSIGMASK: i16 = 0x0008;
pub const POSIX_SPAWN_SETEXEC: i16 = 0x0040;
pub const POSIX_SPAWN_START_SUSPENDED: i16 = 0x0080;
pub const POSIX_SPAWN_CLOEXEC_DEFAULT: i16 = 0x4000;

// Darwin <errno.h> codes returned by spawn helpers.
const EBADF: i32 = 9;
const ENOMEM: i32 = 12;
const ENAMETOOLONG: i32 = 63;

/// Maximum number of file actions stored inline in [`FileActions`].
pub const MAX_FILE_ACTIONS: usize = 32;

/// Maximum path length (in bytes) stored inline for `Open` and `Chdir` actions.
pub const MAX_SPAWN_PATH_LEN: usize = 256;

/// Spawn attributes corresponding to `posix_spawnattr_t`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpawnAttr {
    pub flags: i16,
    pub pgroup: i32,
    pub csm_np: u32,
}

impl SpawnAttr {
    /// Creates zero-initialized spawn attributes.
    pub const fn new() -> Self {
        Self { flags: 0, pgroup: 0, csm_np: 0 }
    }

    /// Initializes `self` to defaults (`posix_spawnattr_init`).
    pub fn init(&mut self) -> i32 {
        *self = Self::new();
        0
    }

    /// Sets the spawn flags (`posix_spawnattr_setflags`).
    pub fn setflags(&mut self, flags: i16) -> i32 {
        self.flags = flags;
        0
    }

    /// Returns the spawn flags (`posix_spawnattr_getflags`).
    pub fn getflags(&self) -> i16 {
        self.flags
    }

    /// Sets the process group ID (`posix_spawnattr_setpgroup`).
    pub fn setpgroup(&mut self, pgroup: i32) -> i32 {
        self.pgroup = pgroup;
        0
    }

    /// Returns the process group ID (`posix_spawnattr_getpgroup`).
    pub fn getpgroup(&self) -> i32 {
        self.pgroup
    }

    /// Sets the Darwin crash-service / coalited-state flags (`posix_spawnattr_set_csm_np`).
    pub fn set_csm_np(&mut self, flags: u32) -> i32 {
        self.csm_np = flags;
        0
    }

    /// Returns the Darwin CSM flags.
    pub fn get_csm_np(&self) -> u32 {
        self.csm_np
    }

    /// Destroys and clears `self` (`posix_spawnattr_destroy`).
    pub fn destroy(&mut self) -> i32 {
        *self = Self::new();
        0
    }
}

/// A single queued file action for `posix_spawn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    Dup2 { fd: i32, newfd: i32 },
    Open { fd: i32, path: [u8; MAX_SPAWN_PATH_LEN], path_len: usize, oflag: i32, mode: u16 },
    Chdir { path: [u8; MAX_SPAWN_PATH_LEN], path_len: usize },
    Inherit { fd: i32 },
}

/// Fixed-capacity list of file actions corresponding to
/// `posix_spawn_file_actions_t`.
#[derive(Debug, Clone, Copy)]
pub struct FileActions {
    len: usize,
    actions: [Option<FileAction>; MAX_FILE_ACTIONS],
}

impl Default for FileActions {
    fn default() -> Self {
        Self::new()
    }
}

impl FileActions {
    /// Creates an empty file-actions list.
    pub const fn new() -> Self {
        Self { len: 0, actions: [const { None }; MAX_FILE_ACTIONS] }
    }

    /// Initializes `self` to an empty list (`posix_spawn_file_actions_init`).
    pub fn init(&mut self) -> i32 {
        *self = Self::new();
        0
    }

    fn push(&mut self, action: FileAction) -> i32 {
        if self.len >= MAX_FILE_ACTIONS {
            return ENOMEM;
        }
        self.actions[self.len] = Some(action);
        self.len += 1;
        0
    }

    /// Queues a `dup2(fd, newfd)` action (`posix_spawn_file_actions_adddup2`).
    pub fn adddup2(&mut self, fd: i32, newfd: i32) -> i32 {
        if fd < 0 || newfd < 0 {
            return EBADF;
        }
        self.push(FileAction::Dup2 { fd, newfd })
    }

    /// Queues an `open(path, oflag, mode)` onto `fd`
    /// (`posix_spawn_file_actions_addopen`).
    pub fn addopen(&mut self, fd: i32, path: &[u8], oflag: i32, mode: u16) -> i32 {
        if fd < 0 {
            return EBADF;
        }
        if path.len() >= MAX_SPAWN_PATH_LEN {
            return ENAMETOOLONG;
        }
        let mut buf = [0u8; MAX_SPAWN_PATH_LEN];
        buf[..path.len()].copy_from_slice(path);
        self.push(FileAction::Open { fd, path: buf, path_len: path.len(), oflag, mode })
    }

    /// Queues a `chdir(path)` action (`posix_spawn_file_actions_addchdir`).
    pub fn addchdir(&mut self, path: &[u8]) -> i32 {
        if path.len() >= MAX_SPAWN_PATH_LEN {
            return ENAMETOOLONG;
        }
        let mut buf = [0u8; MAX_SPAWN_PATH_LEN];
        buf[..path.len()].copy_from_slice(path);
        self.push(FileAction::Chdir { path: buf, path_len: path.len() })
    }

    /// Queues an inherit-fd action (`posix_spawn_file_actions_addinherit_np`).
    pub fn addinherit_np(&mut self, fd: i32) -> i32 {
        if fd < 0 {
            return EBADF;
        }
        self.push(FileAction::Inherit { fd })
    }

    /// Returns `true` if no file actions are queued.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the number of queued file actions.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns the action at `index`, if present.
    pub fn get(&self, index: usize) -> Option<&FileAction> {
        if index < self.len { self.actions[index].as_ref() } else { None }
    }

    /// Destroys and clears `self` (`posix_spawn_file_actions_destroy`).
    pub fn destroy(&mut self) -> i32 {
        *self = Self::new();
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawn_attr_lifecycle() {
        let mut attr = SpawnAttr::new();
        assert_eq!(attr.init(), 0);
        assert_eq!(attr.getflags(), 0);
        assert_eq!(attr.getpgroup(), 0);
        assert_eq!(attr.get_csm_np(), 0);

        assert_eq!(attr.setflags(POSIX_SPAWN_RESETIDS | POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT), 0);
        assert_eq!(attr.getflags(), POSIX_SPAWN_RESETIDS | POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT);
        assert_eq!(attr.setpgroup(42), 0);
        assert_eq!(attr.getpgroup(), 42);
        assert_eq!(attr.set_csm_np(0x10), 0);
        assert_eq!(attr.get_csm_np(), 0x10);

        assert_eq!(attr.destroy(), 0);
        assert_eq!(attr, SpawnAttr::new());
    }

    #[test]
    fn file_actions_operations() {
        let mut fa = FileActions::new();
        assert_eq!(fa.init(), 0);
        assert!(fa.is_empty());
        assert_eq!(fa.len(), 0);

        assert_eq!(fa.adddup2(1, 2), 0);
        assert_eq!(fa.addopen(3, b"/dev/null", 0, 0o644), 0);
        assert_eq!(fa.addchdir(b"/tmp"), 0);
        assert_eq!(fa.addinherit_np(4), 0);

        assert!(!fa.is_empty());
        assert_eq!(fa.len(), 4);
        assert_eq!(fa.get(0), Some(&FileAction::Dup2 { fd: 1, newfd: 2 }));
        match fa.get(1) {
            Some(FileAction::Open { fd, path, path_len, oflag, mode }) => {
                assert_eq!(*fd, 3);
                assert_eq!(&path[..*path_len], b"/dev/null");
                assert_eq!(*oflag, 0);
                assert_eq!(*mode, 0o644);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        match fa.get(2) {
            Some(FileAction::Chdir { path, path_len }) => {
                assert_eq!(&path[..*path_len], b"/tmp");
            }
            other => panic!("unexpected action: {other:?}"),
        }
        assert_eq!(fa.get(3), Some(&FileAction::Inherit { fd: 4 }));
        assert_eq!(fa.get(4), None);

        assert_eq!(fa.destroy(), 0);
        assert!(fa.is_empty());
    }

    #[test]
    fn file_actions_errors_and_capacity() {
        let mut fa = FileActions::new();
        assert_eq!(fa.adddup2(-1, 2), EBADF);
        assert_eq!(fa.adddup2(1, -1), EBADF);
        assert_eq!(fa.addopen(-1, b"/tmp/x", 0, 0), EBADF);
        assert_eq!(fa.addinherit_np(-1), EBADF);

        let too_long = [b'a'; MAX_SPAWN_PATH_LEN];
        assert_eq!(fa.addopen(0, &too_long, 0, 0), ENAMETOOLONG);
        assert_eq!(fa.addchdir(&too_long), ENAMETOOLONG);

        for i in 0..MAX_FILE_ACTIONS {
            assert_eq!(fa.addinherit_np(i as i32), 0);
        }
        assert_eq!(fa.addinherit_np(99), ENOMEM);
        assert_eq!(fa.len(), MAX_FILE_ACTIONS);
    }
}
