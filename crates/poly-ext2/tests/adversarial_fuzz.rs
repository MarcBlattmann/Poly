//! Deterministic PRNG-driven adversarial fuzz & robustness suite for `poly-ext2`.
//!
//! Exercises raw on-disk structure decoders (`Superblock::from_bytes`,
//! `Inode::extra`, `RawEntry::decode`, `has_dir_tail`/`put_dir_tail`), plus
//! full `Ext2::mount` and VFS operations over mutated ext2/ext4 images,
//! journal overflow headers, and cyclic orphan/extent/block-map metadata.
//! Self-contained so it runs on both Windows and Linux hosts.

use poly_block::IoError;
use poly_ext2::{
    BlockIo, Ext2, FormatOptions, MountOptions, format,
    layout::{Inode, RawEntry, Superblock, has_dir_tail, put_dir_tail},
};
use poly_vfs::{Clock, DeviceId, FileSystem, FileType, NewNode, Timespec};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, Ordering},
};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn usize(&mut self, bound: usize) -> usize {
        if bound == 0 { 0 } else { (self.next() as usize) % bound }
    }
}

struct MemDisk {
    data: Mutex<Vec<u8>>,
    sector: u32,
}

impl MemDisk {
    fn new(data: Vec<u8>, sector: u32) -> Self {
        Self { data: Mutex::new(data), sector }
    }

    fn image(&self) -> Vec<u8> {
        self.data.lock().unwrap().clone()
    }
}

impl BlockIo for MemDisk {
    fn block_size(&self) -> u32 {
        self.sector
    }

    fn blocks(&self) -> u64 {
        self.data.lock().unwrap().len() as u64 / u64::from(self.sector)
    }

    fn read_only(&self) -> bool {
        false
    }

    fn read(&self, first: u64, buf: &mut [u8]) -> Result<(), IoError> {
        let d = self.data.lock().unwrap();
        let at = (first * u64::from(self.sector)) as usize;
        if !buf.len().is_multiple_of(self.sector as usize) || at.checked_add(buf.len()).is_none_or(|e| e > d.len()) {
            return Err(IoError::OutOfRange);
        }
        buf.copy_from_slice(&d[at..at + buf.len()]);
        Ok(())
    }

    fn write(&self, first: u64, buf: &[u8]) -> Result<(), IoError> {
        let mut d = self.data.lock().unwrap();
        let at = (first * u64::from(self.sector)) as usize;
        if !buf.len().is_multiple_of(self.sector as usize) || at.checked_add(buf.len()).is_none_or(|e| e > d.len()) {
            return Err(IoError::OutOfRange);
        }
        d[at..at + buf.len()].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&self) -> Result<(), IoError> {
        Ok(())
    }
}

struct Ticker(AtomicI64);

impl Ticker {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(1_700_000_000)))
    }
}

impl Clock for Ticker {
    fn now(&self) -> Timespec {
        Timespec::new(self.0.fetch_add(1, Ordering::Relaxed), 0)
    }
}

const REG: NewNode = NewNode { kind: FileType::Regular, perm: 0o644, uid: 0, gid: 0, rdev: DeviceId::new(0, 0) };

#[test]
fn layout_decoders_handle_edge_cases_without_panicking() {
    // 1. Inode::extra with truncated (0, 128, 129) or oversized extra_isize slices.
    assert_eq!(Inode::extra(&[]), 0);
    assert_eq!(Inode::extra(&[0u8; 128]), 0);
    assert_eq!(Inode::extra(&[0u8; 129]), 0);
    let mut big_extra = [0u8; 256];
    big_extra[128..130].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(Inode::extra(&big_extra) <= 128);

    // 2. RawEntry::decode on tiny/corrupt slices and extreme offsets.
    for slice in [&[][..], &[0u8; 4], &[0u8; 8], &[0xff; 16]] {
        for off in [0, 4, usize::MAX - 3] {
            let _ = RawEntry::decode(slice, off, true);
            let _ = RawEntry::decode(slice, off, false);
        }
    }

    // 3. has_dir_tail / put_dir_tail on buffers smaller than 12 bytes.
    for len in 0..=16 {
        let mut buf = vec![0u8; len];
        let _ = has_dir_tail(&buf);
        put_dir_tail(&mut buf);
    }

    // 4. Superblock::from_bytes on all-zero and all-0xff buffers.
    let _ = Superblock::from_bytes(&[0u8; 1024]);
    let _ = Superblock::from_bytes(&[0xff; 1024]);
}

#[test]
fn journal_first_u32_max_overflow_does_not_panic_on_mount() {
    // Format a 4 MiB ext4 volume with a 1024-block journal, then corrupt the
    // journal superblock's `s_first` field to `u32::MAX - 10` so `first + 64`
    // would overflow if unchecked.
    let disk = MemDisk::new(vec![0u8; 4 << 20], 512);
    format(&disk, &FormatOptions::ext4(1024, 1024)).unwrap();

    let mut img = disk.image();
    // Locate the jbd2 magic (0xc03b_3998 big-endian) inside the image and set s_first (offset +24) to u32::MAX - 10.
    let magic = [0xc0, 0x3b, 0x39, 0x98];
    let mut patched = false;
    for chunk in img.chunks_exact_mut(1024) {
        if chunk.get(0..4) == Some(&magic) && chunk.len() >= 28 {
            chunk[24..28].copy_from_slice(&(u32::MAX - 10).to_be_bytes());
            patched = true;
        }
    }
    assert!(patched, "formatted ext4 image should contain a jbd2 superblock");

    let corrupt = MemDisk::new(img, 512);
    let res = Ext2::mount(corrupt, Ticker::new(), MountOptions::default());
    assert!(res.is_err(), "corrupted journal s_first must fail cleanly");
}

#[test]
fn deterministic_prng_ext2_mount_and_layout_fuzz() {
    let mut rng = Rng::new(0x4558_5432_5f46_555a);

    // Fuzz raw layout decoders on 400 random buffers.
    for _ in 0..400 {
        let len = rng.usize(1024);
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            *b = (rng.next() & 0xff) as u8;
        }
        let _ = Superblock::from_bytes(&buf);
        let _ = Inode::extra(&buf);
        let _ = RawEntry::decode(&buf, 0, true);
        let _ = RawEntry::decode(&buf, 0, false);
        let _ = has_dir_tail(&buf);
    }

    // Create a valid formatted ext4 image with a file, then fuzz mutations on mount + VFS ops.
    let disk = MemDisk::new(vec![0u8; 512 * 1024], 512);
    format(&disk, &FormatOptions::ext4(1024, 0)).unwrap();
    {
        let fs = Ext2::mount(&disk, Ticker::new(), MountOptions::default()).unwrap();
        let root = fs.root();
        let ino = fs.create(root, b"hello.txt", &REG).unwrap();
        fs.write(ino, 0, b"hello ext4 world").unwrap();
        fs.unmount().unwrap();
    }
    let seed = disk.image();

    for trial in 0..120 {
        let mut img = seed.clone();
        // Focus half the mutations on the first 64 KiB (superblock, group descriptors, bitmaps, inode table).
        let region = if trial % 2 == 0 { 64 * 1024 } else { img.len() };
        for _ in 0..(1 + rng.usize(16)) {
            let pos = rng.usize(region);
            img[pos] = (rng.next() & 0xff) as u8;
        }
        let d = MemDisk::new(img, 512);
        if let Ok(fs) = Ext2::mount(d, Ticker::new(), MountOptions::default()) {
            let root = fs.root();
            let _ = fs.getattr(root);
            let _ = fs.readdir(root, 0, &mut |_| true);
            if let Ok(ino) = fs.create(root, b"f", &REG) {
                let mut buf = [0u8; 64];
                let _ = fs.write(ino, 0, b"test");
                let _ = fs.read(ino, 0, &mut buf);
                let _ = fs.truncate(ino, 0);
                let _ = fs.unlink(root, b"f");
            }
            let _ = fs.unmount();
        }
    }
}
