//! Clean-room `libbz2.1.0.dylib` streaming bzip2 decompressor
//! (`BZ2_bzDecompressInit`, `BZ2_bzDecompress`, `BZ2_bzDecompressEnd`).
//!
//! Implemented directly from the public bzip2 bitstream specification:
//! - Stream header `BZh[1-9]`
//! - Block header magic `0x314159265359` + CRC-32 + randomised bit + origin ptr
//! - `inUse16` symbol bitmap + selector count/list (MTF) + canonical Huffman
//!   tables (up to 6 tables, max length 20, alpha size up to 258)
//! - Bijective base-2 zero-run RLE1 (`RUNA`/`RUNB`) + MTF decoding
//! - Inverse Burrows-Wheeler Transform (`tt` LF-mapping)
//! - Initial RLE2 decoding (4 identical bytes + repeat count byte)
//! - Stream trailer magic `0x177245385090` + combined stream CRC-32
//!
//! Matches the public `<bzlib.h>` `bz_stream` ABI and `BZ_*` return codes.

use alloc::vec;
use alloc::vec::Vec;

pub const BZ_OK: i32 = 0;
pub const BZ_STREAM_END: i32 = 4;
pub const BZ_SEQUENCE_ERROR: i32 = -1;
pub const BZ_PARAM_ERROR: i32 = -2;
pub const BZ_MEM_ERROR: i32 = -3;
pub const BZ_DATA_ERROR: i32 = -4;
pub const BZ_DATA_ERROR_MAGIC: i32 = -5;
pub const BZ_UNEXPECTED_EOF: i32 = -7;

const BLOCK_MAGIC: u64 = 0x3141_5926_5359;
const EOS_MAGIC: u64 = 0x1772_4538_5090;
const MAX_GROUPS: usize = 6;
const MAX_CODE_LEN: usize = 20;
const MAX_ALPHA_SIZE: usize = 258;
const GROUP_SIZE: usize = 50;

/// Compute the MSB-first CRC-32 lookup table used by bzip2 (polynomial `0x04C11DB7`).
const fn make_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u32) << 24;
        let mut j = 0;
        while j < 8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
            j += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

const CRC_TABLE: [u32; 256] = make_crc_table();

#[inline]
fn crc_update(crc: u32, byte: u8) -> u32 {
    (crc << 8) ^ CRC_TABLE[((crc >> 24) as u8 ^ byte) as usize]
}

#[derive(Debug, Clone)]
struct HuffmanTable {
    min_len: usize,
    max_len: usize,
    limit: [u32; MAX_CODE_LEN + 2],
    base: [u32; MAX_CODE_LEN + 2],
    perm: Vec<u16>,
}

impl HuffmanTable {
    fn build(lengths: &[u8]) -> Result<Self, i32> {
        let alpha = lengths.len();
        let mut min_len = MAX_CODE_LEN;
        let mut max_len = 1;
        for &l in lengths {
            let l = l as usize;
            if !(1..=MAX_CODE_LEN).contains(&l) {
                return Err(BZ_DATA_ERROR);
            }
            if l < min_len {
                min_len = l;
            }
            if l > max_len {
                max_len = l;
            }
        }
        if min_len > max_len {
            return Err(BZ_DATA_ERROR);
        }

        let mut perm = Vec::with_capacity(alpha);
        for len in min_len..=max_len {
            for (sym, &l) in lengths.iter().enumerate() {
                if l as usize == len {
                    perm.push(sym as u16);
                }
            }
        }

        let mut base = [0u32; MAX_CODE_LEN + 2];
        let mut limit = [0u32; MAX_CODE_LEN + 2];
        let mut counts = [0u32; MAX_CODE_LEN + 2];
        for &l in lengths {
            counts[(l as usize) + 1] += 1;
        }
        for i in 1..counts.len() {
            counts[i] += counts[i - 1];
        }
        let mut vec_val = 0u32;
        for i in min_len..=max_len {
            let n = counts[i + 1] - counts[i];
            vec_val = vec_val.checked_add(n).ok_or(BZ_DATA_ERROR)?;
            limit[i] = vec_val.wrapping_sub(1);
            vec_val <<= 1;
        }
        for i in (min_len + 1)..=max_len {
            base[i] = ((limit[i - 1].wrapping_add(1)) << 1).wrapping_sub(counts[i]);
        }
        // Align base for min_len too.
        base[min_len] = 0;

        Ok(Self { min_len, max_len, limit, base, perm })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Header,
    BlockMagic,
    BlockHeader,
    Bitmap,
    Selectors,
    CodeLengths,
    DecodeSymbols,
    EmitBlock,
    StreamTrailer,
    Finished,
}

/// Streaming clean-room bzip2 decompressor.
#[derive(Debug)]
pub struct Decompressor {
    phase: Phase,
    bit_buf: u64,
    bit_len: u32,
    block_size_100k: usize,
    // Combined stream CRC
    calculated_combined_crc: u32,
    // Current block header
    stored_block_crc: u32,
    calculated_block_crc: u32,
    block_randomised: bool,
    orig_ptr: usize,
    // Symbol map
    seq_to_unseq: Vec<u8>,
    eob: u16,
    alpha_size: usize,
    // Huffman / selectors
    n_groups: usize,
    n_selectors: usize,
    selectors: Vec<u8>,
    tables: Vec<HuffmanTable>,
    // Partial state during header parsing
    hdr_buf: [u8; 4],
    hdr_pos: usize,
    magic_buf: u64,
    magic_bits: u32,
    in_use_16: u16,
    in_use_idx: usize,
    in_use: [bool; 256],
    sel_mtf: [u8; MAX_GROUPS],
    sel_idx: usize,
    sel_j: u8,
    tbl_idx: usize,
    len_idx: usize,
    curr_len: i32,
    code_lengths: Vec<Vec<u8>>,
    // Block data / inverse BWT
    mtf: [u8; 256],
    tt: Vec<u32>,
    unzftab: [u32; 256],
    group_no: usize,
    group_pos: usize,
    cur_table: usize,
    // RLE1 zero-run pending state
    run_n: usize,
    run_v: usize,
    // Output emission (inverse BWT + randomisation + RLE2)
    bwt_pos: usize,
    bwt_remaining: usize,
    bwt_cftab: [u32; 257],
    bwt_prev: i16,
    bwt_run_len: u8,
    bwt_emit_count: usize,
    bwt_emit_byte: u8,
    r_n_to_go: i32,
    r_t_pos: usize,
    // Error latch
    failed: Option<i32>,
}

impl Default for Decompressor {
    fn default() -> Self {
        Self::new()
    }
}

impl Decompressor {
    pub fn new() -> Self {
        Self {
            phase: Phase::Header,
            bit_buf: 0,
            bit_len: 0,
            block_size_100k: 0,
            calculated_combined_crc: 0,
            stored_block_crc: 0,
            calculated_block_crc: 0xFFFF_FFFF,
            block_randomised: false,
            orig_ptr: 0,
            seq_to_unseq: Vec::new(),
            eob: 0,
            alpha_size: 0,
            n_groups: 0,
            n_selectors: 0,
            selectors: Vec::new(),
            tables: Vec::new(),
            hdr_buf: [0; 4],
            hdr_pos: 0,
            magic_buf: 0,
            magic_bits: 0,
            in_use_16: 0,
            in_use_idx: 0,
            in_use: [false; 256],
            sel_mtf: [0, 1, 2, 3, 4, 5],
            sel_idx: 0,
            sel_j: 0,
            tbl_idx: 0,
            len_idx: 0,
            curr_len: 0,
            code_lengths: Vec::new(),
            mtf: [0; 256],
            tt: Vec::new(),
            unzftab: [0; 256],
            group_no: 0,
            group_pos: 0,
            cur_table: 0,
            run_n: 0,
            run_v: 1,
            bwt_pos: 0,
            bwt_remaining: 0,
            bwt_cftab: [0; 257],
            bwt_prev: -1,
            bwt_run_len: 0,
            bwt_emit_count: 0,
            bwt_emit_byte: 0,
            r_n_to_go: 0,
            r_t_pos: 0,
            failed: None,
        }
    }

    #[inline]
    fn fill_bits(&mut self, input: &[u8], in_pos: &mut usize, need: u32) -> bool {
        while self.bit_len < need {
            if *in_pos >= input.len() {
                return false;
            }
            self.bit_buf = (self.bit_buf << 8) | u64::from(input[*in_pos]);
            *in_pos += 1;
            self.bit_len += 8;
        }
        true
    }

    #[inline]
    fn read_bits(&mut self, input: &[u8], in_pos: &mut usize, n: u32) -> Option<u32> {
        if !self.fill_bits(input, in_pos, n) {
            return None;
        }
        self.bit_len -= n;
        let mask = if n == 32 { u64::from(u32::MAX) } else { (1u64 << n) - 1 };
        Some(((self.bit_buf >> self.bit_len) & mask) as u32)
    }

    fn decode_huffman(&mut self, table_idx: usize, input: &[u8], in_pos: &mut usize) -> Result<Option<u16>, i32> {
        let min_len = self.tables[table_idx].min_len;
        let max_len = self.tables[table_idx].max_len;
        // Peek bit-by-bit starting from min_len.
        let mut zvec: u32;
        if !self.fill_bits(input, in_pos, min_len as u32) {
            return Ok(None);
        }
        // Temporarily read min_len bits without losing them if more bits are needed later:
        // Wait until we can decide cleanly by ensuring max_len bits when possible, or saving on EOF.
        let saved_buf = self.bit_buf;
        let saved_len = self.bit_len;
        let saved_in = *in_pos;

        self.bit_len -= min_len as u32;
        let mask = (1u64 << min_len) - 1;
        zvec = ((self.bit_buf >> self.bit_len) & mask) as u32;
        let mut zn = min_len;
        loop {
            if zvec <= self.tables[table_idx].limit[zn] {
                let offset = zvec.wrapping_sub(self.tables[table_idx].base[zn]) as usize;
                let sym = *self.tables[table_idx].perm.get(offset).ok_or(BZ_DATA_ERROR)?;
                return Ok(Some(sym));
            }
            if zn >= max_len {
                return Err(BZ_DATA_ERROR);
            }
            zn += 1;
            if !self.fill_bits(input, in_pos, 1) {
                // Restore bit reader so caller can supply more input and retry cleanly.
                self.bit_buf = saved_buf;
                self.bit_len = saved_len;
                *in_pos = saved_in;
                return Ok(None);
            }
            self.bit_len -= 1;
            let bit = ((self.bit_buf >> self.bit_len) & 1) as u32;
            zvec = (zvec << 1) | bit;
        }
    }

    fn reset_for_next_block(&mut self) {
        self.magic_buf = 0;
        self.magic_bits = 0;
        self.phase = Phase::BlockMagic;
    }

    fn push_bwt_byte(&mut self, byte: u8) -> Result<(), i32> {
        let max_len = self.block_size_100k * 100_000;
        if self.tt.len() >= max_len {
            return Err(BZ_DATA_ERROR);
        }
        self.unzftab[byte as usize] += 1;
        self.tt.push(u32::from(byte));
        Ok(())
    }

    fn prepare_bwt_output(&mut self) -> Result<(), i32> {
        let nblock = self.tt.len();
        if self.orig_ptr >= nblock {
            return Err(BZ_DATA_ERROR);
        }
        self.bwt_cftab[0] = 0;
        for i in 1..=256 {
            self.bwt_cftab[i] = self.bwt_cftab[i - 1] + self.unzftab[i - 1];
        }
        // Build LF-mapping pointers in upper bits of `tt`.
        for i in 0..nblock {
            let uc = (self.tt[i] & 0xFF) as usize;
            let pos = self.bwt_cftab[uc] as usize;
            self.bwt_cftab[uc] += 1;
            self.tt[pos] |= (i as u32) << 8;
        }
        self.bwt_pos = (self.tt[self.orig_ptr] >> 8) as usize;
        self.bwt_remaining = nblock;
        self.calculated_block_crc = 0xFFFF_FFFF;
        self.bwt_prev = -1;
        self.bwt_run_len = 0;
        self.bwt_emit_count = 0;
        self.r_n_to_go = 0;
        self.r_t_pos = 0;
        self.phase = Phase::EmitBlock;
        Ok(())
    }

    fn next_bwt_byte(&mut self) -> Option<u8> {
        if self.bwt_remaining == 0 {
            return None;
        }
        self.bwt_remaining -= 1;
        let entry = self.tt[self.bwt_pos];
        let ch = (entry & 0xFF) as u8;
        self.bwt_pos = (entry >> 8) as usize;
        Some(ch)
    }

    fn fail(&mut self, code: i32) -> i32 {
        self.failed = Some(code);
        code
    }

    /// Decompress from `input` into `output`.
    /// Returns `(status_code, bytes_consumed, bytes_produced)`.
    pub fn decompress(&mut self, input: &[u8], output: &mut [u8]) -> (i32, usize, usize) {
        if let Some(err) = self.failed {
            return (err, 0, 0);
        }
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;

        loop {
            match self.phase {
                Phase::Header => {
                    while self.hdr_pos < 4 {
                        if in_pos >= input.len() {
                            return (BZ_OK, in_pos, out_pos);
                        }
                        self.hdr_buf[self.hdr_pos] = input[in_pos];
                        in_pos += 1;
                        self.hdr_pos += 1;
                    }
                    if self.hdr_buf[0] != b'B'
                        || self.hdr_buf[1] != b'Z'
                        || self.hdr_buf[2] != b'h'
                        || !(b'1'..=b'9').contains(&self.hdr_buf[3])
                    {
                        return (self.fail(BZ_DATA_ERROR_MAGIC), in_pos, out_pos);
                    }
                    self.block_size_100k = (self.hdr_buf[3] - b'0') as usize;
                    self.reset_for_next_block();
                }
                Phase::BlockMagic => {
                    while self.magic_bits < 48 {
                        let Some(b) = self.read_bits(input, &mut in_pos, 8) else {
                            return (BZ_OK, in_pos, out_pos);
                        };
                        self.magic_buf = (self.magic_buf << 8) | u64::from(b);
                        self.magic_bits += 8;
                    }
                    if self.magic_buf == BLOCK_MAGIC {
                        self.magic_bits = 0;
                        self.phase = Phase::BlockHeader;
                    } else if self.magic_buf == EOS_MAGIC {
                        self.magic_bits = 0;
                        self.phase = Phase::StreamTrailer;
                    } else {
                        return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                    }
                }
                Phase::BlockHeader => {
                    // 32-bit CRC + 1-bit randomised + 24-bit origPtr = 57 bits.
                    if !self.fill_bits(input, &mut in_pos, 57) {
                        return (BZ_OK, in_pos, out_pos);
                    }
                    self.stored_block_crc = self.read_bits(input, &mut in_pos, 32).unwrap_or(0);
                    self.block_randomised = self.read_bits(input, &mut in_pos, 1).unwrap_or(0) != 0;
                    if self.block_randomised {
                        return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                    }
                    self.orig_ptr = self.read_bits(input, &mut in_pos, 24).unwrap_or(0) as usize;
                    self.in_use_16 = 0;
                    self.in_use_idx = 0;
                    self.in_use = [false; 256];
                    self.phase = Phase::Bitmap;
                    self.hdr_pos = 0; // 0 = reading in_use_16, 1 = reading sub-maps
                }
                Phase::Bitmap => {
                    if self.hdr_pos == 0 {
                        let Some(v) = self.read_bits(input, &mut in_pos, 16) else {
                            return (BZ_OK, in_pos, out_pos);
                        };
                        self.in_use_16 = v as u16;
                        self.hdr_pos = 1;
                        self.in_use_idx = 0;
                    }
                    while self.in_use_idx < 16 {
                        if (self.in_use_16 & (1 << (15 - self.in_use_idx))) != 0 {
                            let Some(bits) = self.read_bits(input, &mut in_pos, 16) else {
                                return (BZ_OK, in_pos, out_pos);
                            };
                            for j in 0..16 {
                                if (bits & (1 << (15 - j))) != 0 {
                                    self.in_use[self.in_use_idx * 16 + j] = true;
                                }
                            }
                        }
                        self.in_use_idx += 1;
                    }
                    self.seq_to_unseq.clear();
                    for (i, &used) in self.in_use.iter().enumerate() {
                        if used {
                            self.seq_to_unseq.push(i as u8);
                        }
                    }
                    if self.seq_to_unseq.is_empty() {
                        return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                    }
                    self.alpha_size = self.seq_to_unseq.len() + 2;
                    if self.alpha_size > MAX_ALPHA_SIZE {
                        return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                    }
                    self.eob = (self.seq_to_unseq.len() + 1) as u16;
                    self.hdr_pos = 0;
                    self.phase = Phase::Selectors;
                }
                Phase::Selectors => {
                    if self.hdr_pos == 0 {
                        if !self.fill_bits(input, &mut in_pos, 18) {
                            return (BZ_OK, in_pos, out_pos);
                        }
                        self.n_groups = self.read_bits(input, &mut in_pos, 3).unwrap_or(0) as usize;
                        self.n_selectors = self.read_bits(input, &mut in_pos, 15).unwrap_or(0) as usize;
                        if !(2..=MAX_GROUPS).contains(&self.n_groups) || self.n_selectors == 0 {
                            return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                        }
                        self.selectors.clear();
                        self.sel_mtf = [0, 1, 2, 3, 4, 5];
                        self.sel_idx = 0;
                        self.sel_j = 0;
                        self.hdr_pos = 1;
                    }
                    while self.sel_idx < self.n_selectors {
                        let Some(bit) = self.read_bits(input, &mut in_pos, 1) else {
                            return (BZ_OK, in_pos, out_pos);
                        };
                        if bit != 0 {
                            self.sel_j += 1;
                            if self.sel_j as usize >= self.n_groups {
                                return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                            }
                        } else {
                            let idx = self.sel_j as usize;
                            let val = self.sel_mtf[idx];
                            for k in (1..=idx).rev() {
                                self.sel_mtf[k] = self.sel_mtf[k - 1];
                            }
                            self.sel_mtf[0] = val;
                            self.selectors.push(val);
                            self.sel_idx += 1;
                            self.sel_j = 0;
                        }
                    }
                    self.code_lengths = vec![vec![0u8; self.alpha_size]; self.n_groups];
                    self.tbl_idx = 0;
                    self.len_idx = 0;
                    self.hdr_pos = 0; // 0 = read initial 5-bit length, 1 = read delta bit
                    self.phase = Phase::CodeLengths;
                }
                Phase::CodeLengths => {
                    while self.tbl_idx < self.n_groups {
                        if self.hdr_pos == 0 {
                            let Some(curr) = self.read_bits(input, &mut in_pos, 5) else {
                                return (BZ_OK, in_pos, out_pos);
                            };
                            self.curr_len = curr as i32;
                            self.len_idx = 0;
                            self.hdr_pos = 1;
                        }
                        while self.len_idx < self.alpha_size {
                            if self.hdr_pos == 1 {
                                let Some(b) = self.read_bits(input, &mut in_pos, 1) else {
                                    return (BZ_OK, in_pos, out_pos);
                                };
                                if b == 0 {
                                    if !(1..=MAX_CODE_LEN as i32).contains(&self.curr_len) {
                                        return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                                    }
                                    self.code_lengths[self.tbl_idx][self.len_idx] = self.curr_len as u8;
                                    self.len_idx += 1;
                                    continue;
                                }
                                self.hdr_pos = 2;
                            }
                            if self.hdr_pos == 2 {
                                let Some(b) = self.read_bits(input, &mut in_pos, 1) else {
                                    return (BZ_OK, in_pos, out_pos);
                                };
                                self.curr_len += if b == 0 { 1 } else { -1 };
                                self.hdr_pos = 1;
                            }
                        }
                        self.tbl_idx += 1;
                        self.hdr_pos = 0;
                    }
                    self.tables.clear();
                    for lens in &self.code_lengths {
                        match HuffmanTable::build(lens) {
                            Ok(t) => self.tables.push(t),
                            Err(e) => return (self.fail(e), in_pos, out_pos),
                        }
                    }
                    for (i, slot) in self.mtf.iter_mut().enumerate() {
                        *slot = i as u8;
                    }
                    self.tt.clear();
                    self.unzftab = [0; 256];
                    self.group_no = 0;
                    self.group_pos = GROUP_SIZE;
                    self.cur_table = 0;
                    self.run_n = 0;
                    self.run_v = 1;
                    self.phase = Phase::DecodeSymbols;
                }
                Phase::DecodeSymbols => {
                    if self.group_pos == GROUP_SIZE {
                        if self.group_no >= self.selectors.len() {
                            return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                        }
                        self.cur_table = self.selectors[self.group_no] as usize;
                        self.group_no += 1;
                        self.group_pos = 0;
                    }
                    let sym = match self.decode_huffman(self.cur_table, input, &mut in_pos) {
                        Ok(Some(s)) => s,
                        Ok(None) => return (BZ_OK, in_pos, out_pos),
                        Err(e) => return (self.fail(e), in_pos, out_pos),
                    };
                    self.group_pos += 1;

                    if sym == 0 || sym == 1 {
                        // RUNA / RUNB bijective base-2 zero-run length encoding.
                        self.run_n += if sym == 0 { self.run_v } else { self.run_v << 1 };
                        self.run_v <<= 1;
                        continue;
                    }

                    // Flush any pending zero-run before handling literal / EOB.
                    if self.run_n > 0 {
                        let byte = self.seq_to_unseq[self.mtf[0] as usize];
                        for _ in 0..self.run_n {
                            if let Err(e) = self.push_bwt_byte(byte) {
                                return (self.fail(e), in_pos, out_pos);
                            }
                        }
                        self.run_n = 0;
                        self.run_v = 1;
                    }

                    if sym == self.eob {
                        if let Err(e) = self.prepare_bwt_output() {
                            return (self.fail(e), in_pos, out_pos);
                        }
                        continue;
                    }

                    let mtf_idx = (sym - 1) as usize;
                    if mtf_idx >= self.seq_to_unseq.len() {
                        return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                    }
                    let val = self.mtf[mtf_idx];
                    for k in (1..=mtf_idx).rev() {
                        self.mtf[k] = self.mtf[k - 1];
                    }
                    self.mtf[0] = val;
                    let byte = self.seq_to_unseq[val as usize];
                    if let Err(e) = self.push_bwt_byte(byte) {
                        return (self.fail(e), in_pos, out_pos);
                    }
                }
                Phase::EmitBlock => {
                    while out_pos < output.len() {
                        if self.bwt_emit_count > 0 {
                            let b = self.bwt_emit_byte;
                            output[out_pos] = b;
                            out_pos += 1;
                            self.calculated_block_crc = crc_update(self.calculated_block_crc, b);
                            self.bwt_emit_count -= 1;
                            continue;
                        }
                        let Some(b) = self.next_bwt_byte() else {
                            let final_crc = !self.calculated_block_crc;
                            if final_crc != self.stored_block_crc {
                                return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                            }
                            self.calculated_combined_crc = self.calculated_combined_crc.rotate_left(1) ^ final_crc;
                            self.reset_for_next_block();
                            break;
                        };
                        if self.bwt_run_len == 4 {
                            // RLE2 repeat count byte (0..=255 extra copies of `bwt_prev`).
                            self.bwt_emit_byte = self.bwt_prev as u8;
                            self.bwt_emit_count = b as usize;
                            self.bwt_run_len = 0;
                            self.bwt_prev = -1;
                        } else {
                            if i16::from(b) == self.bwt_prev {
                                self.bwt_run_len += 1;
                            } else {
                                self.bwt_prev = i16::from(b);
                                self.bwt_run_len = 1;
                            }
                            self.bwt_emit_byte = b;
                            self.bwt_emit_count = 1;
                        }
                    }
                    if self.phase == Phase::EmitBlock && out_pos >= output.len() {
                        return (BZ_OK, in_pos, out_pos);
                    }
                }
                Phase::StreamTrailer => {
                    let Some(stored_crc) = self.read_bits(input, &mut in_pos, 32) else {
                        return (BZ_OK, in_pos, out_pos);
                    };
                    if stored_crc != self.calculated_combined_crc {
                        return (self.fail(BZ_DATA_ERROR), in_pos, out_pos);
                    }
                    self.phase = Phase::Finished;
                    return (BZ_STREAM_END, in_pos, out_pos);
                }
                Phase::Finished => {
                    return (BZ_STREAM_END, in_pos, out_pos);
                }
            }
        }
    }
}

/// One-shot helper for tests and callers that have complete buffers.
pub fn decompress_all(input: &[u8]) -> Result<Vec<u8>, i32> {
    let mut dec = Decompressor::new();
    let mut in_pos = 0;
    let mut out = Vec::new();
    let mut scratch = [0u8; 4096];
    loop {
        let (rc, used, produced) = dec.decompress(&input[in_pos..], &mut scratch);
        in_pos += used;
        out.extend_from_slice(&scratch[..produced]);
        if rc == BZ_STREAM_END {
            return Ok(out);
        }
        if rc != BZ_OK {
            return Err(rc);
        }
        if used == 0 && produced == 0 {
            return Err(BZ_UNEXPECTED_EOF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decompresses_empty_bzip2_stream() {
        // Real `bz2.compress(b"")` (BZh9 + sqrt(pi) EOS magic + 0 CRC)
        let data = b"BZh9\x17\x72\x45\x38\x50\x90\x00\x00\x00\x00";
        assert_eq!(decompress_all(data).unwrap(), b"");
    }

    #[test]
    fn decompresses_real_hello_and_rle_streams() {
        // Real `bz2.compress(b"hello world! hello world!")`
        let hello: &[u8] = &[
            0x42, 0x5a, 0x68, 0x39, 0x31, 0x41, 0x59, 0x26, 0x53, 0x59, 0x4a, 0xc2, 0x56, 0x48, 0x00, 0x00, 0x04, 0x91,
            0x80, 0x60, 0x00, 0x06, 0x44, 0x90, 0x80, 0x20, 0x00, 0x20, 0xaa, 0x81, 0xb4, 0x42, 0x0c, 0x98, 0x8d, 0xc7,
            0x51, 0x1e, 0xab, 0x5a, 0x8c, 0x62, 0x9f, 0x17, 0x72, 0x45, 0x38, 0x50, 0x90, 0x4a, 0xc2, 0x56, 0x48,
        ];
        // Test 1-byte streaming boundaries!
        let mut dec = Decompressor::new();
        let mut out = Vec::new();
        let mut single = [0u8; 1];
        let mut i = 0;
        let mut rc = BZ_OK;
        while i < hello.len() || rc == BZ_OK {
            let chunk = if i < hello.len() { &hello[i..i + 1] } else { &[] };
            let (r, used, prod) = dec.decompress(chunk, &mut single);
            i += used;
            out.extend_from_slice(&single[..prod]);
            rc = r;
            if r == BZ_STREAM_END {
                break;
            }
            assert_eq!(r, BZ_OK);
            if used == 0 && prod == 0 {
                panic!("stalled at i={i}");
            }
        }
        assert_eq!(out, b"hello world! hello world!");

        // Real `bz2.compress(b"AAAAAAABBBBBBBBCCCCCCCC" * 50, 1)` (exercises RLE2 + BWT + zero runs)
        let rle: &[u8] = &[
            0x42, 0x5a, 0x68, 0x31, 0x31, 0x41, 0x59, 0x26, 0x53, 0x59, 0x9c, 0xf0, 0x31, 0xed, 0x00, 0x00, 0xae, 0xc4,
            0x00, 0x0c, 0x00, 0x38, 0x00, 0x20, 0x00, 0x40, 0x52, 0xa9, 0xea, 0x7e, 0xa0, 0xcd, 0x07, 0x22, 0xc8, 0xb2,
            0x2e, 0x52, 0x32, 0x2e, 0x52, 0x32, 0x2c, 0xa4, 0x7e, 0x8b, 0xc2, 0xee, 0x48, 0xa7, 0x0a, 0x12, 0x13, 0x9e,
            0x06, 0x3d, 0xa0,
        ];
        assert_eq!(decompress_all(rle).unwrap(), b"AAAAAAABBBBBBBBCCCCCCCC".repeat(50));
    }

    #[test]
    fn rejects_bad_magic() {
        assert_eq!(decompress_all(b"NOTBZ2DATA"), Err(BZ_DATA_ERROR_MAGIC));
    }
}
