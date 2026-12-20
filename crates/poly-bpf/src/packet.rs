//! Classic BPF socket filters (`SO_ATTACH_FILTER`, `linux/filter.h`).
//!
//! Socket filters run over raw packet bytes (such as `libudev`'s bloom-filter
//! programs attached to `NETLINK_KOBJECT_UEVENT` sockets). Unlike seccomp
//! programs, packet loads read big-endian byte, half-word, or word values from
//! arbitrary packet offsets (`BPF_ABS`, `BPF_IND`, `BPF_MSH`), and an
//! out-of-bounds packet load returns 0 (drop).

use crate::{Error, Insn, MAXINSNS, MEMWORDS, code};
use alloc::boxed::Box;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Src {
    K(u32),
    X,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Size {
    Byte,
    Half,
    Word,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AluOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Or,
    And,
    Lsh,
    Rsh,
    Xor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cond {
    Eq,
    Gt,
    Ge,
    Set,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    LoadAbs(Size, u32),
    LoadInd(Size, u32),
    LoadLenA,
    LoadImmA(u32),
    LoadMemA(u8),
    LoadLenX,
    LoadImmX(u32),
    LoadMemX(u8),
    LoadMsh(u32),
    StoreA(u8),
    StoreX(u8),
    Alu(AluOp, Src),
    Neg,
    Ja(u32),
    Jump(Cond, Src, u8, u8),
    RetK(u32),
    RetA,
    RetX,
    Tax,
    Txa,
}

/// A validated classic BPF packet filter for `SO_ATTACH_FILTER`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SocketFilter {
    ops: Box<[Op]>,
}

impl SocketFilter {
    /// Validate and compile `insns` as a classic socket packet filter.
    pub fn new(insns: &[Insn]) -> Result<SocketFilter, Error> {
        if insns.is_empty() {
            return Err(Error::Empty);
        }
        if insns.len() > MAXINSNS {
            return Err(Error::TooLong);
        }
        let len = insns.len();
        let mut ops = Vec::with_capacity(len);
        for (pc, insn) in insns.iter().enumerate() {
            ops.push(decode(pc, insn, len)?);
        }
        if !matches!(ops[len - 1], Op::RetK(_) | Op::RetA | Op::RetX) {
            return Err(Error::NoReturn);
        }
        Ok(SocketFilter { ops: ops.into_boxed_slice() })
    }

    /// Number of instructions in the filter.
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Never true for a validated filter.
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Run the filter on `packet`. Returns 0 to drop the packet, or a non-zero
    /// byte count (snaplen) to accept it.
    pub fn run(&self, packet: &[u8]) -> u32 {
        let mut a: u32 = 0;
        let mut x: u32 = 0;
        let mut mem = [0u32; MEMWORDS];
        let mut pc = 0usize;
        while let Some(op) = self.ops.get(pc) {
            pc += 1;
            match *op {
                Op::LoadAbs(sz, k) => match load_be(packet, k as usize, sz) {
                    Some(v) => a = v,
                    None => return 0,
                },
                Op::LoadInd(sz, k) => {
                    let off = (x as usize).checked_add(k as usize);
                    match off.and_then(|o| load_be(packet, o, sz)) {
                        Some(v) => a = v,
                        None => return 0,
                    }
                }
                Op::LoadLenA => a = packet.len() as u32,
                Op::LoadImmA(k) => a = k,
                Op::LoadMemA(i) => a = mem[usize::from(i)],
                Op::LoadLenX => x = packet.len() as u32,
                Op::LoadImmX(k) => x = k,
                Op::LoadMemX(i) => x = mem[usize::from(i)],
                Op::LoadMsh(k) => match packet.get(k as usize) {
                    Some(&b) => x = u32::from(b & 0x0f) * 4,
                    None => return 0,
                },
                Op::StoreA(i) => mem[usize::from(i)] = a,
                Op::StoreX(i) => mem[usize::from(i)] = x,
                Op::Alu(op, src) => {
                    let v = match src {
                        Src::K(k) => k,
                        Src::X => x,
                    };
                    a = match op {
                        AluOp::Add => a.wrapping_add(v),
                        AluOp::Sub => a.wrapping_sub(v),
                        AluOp::Mul => a.wrapping_mul(v),
                        AluOp::Div if v == 0 => return 0,
                        AluOp::Div => a / v,
                        AluOp::Mod if v == 0 => return 0,
                        AluOp::Mod => a % v,
                        AluOp::Or => a | v,
                        AluOp::And => a & v,
                        AluOp::Xor => a ^ v,
                        AluOp::Lsh => a << (v & 31),
                        AluOp::Rsh => a >> (v & 31),
                    };
                }
                Op::Neg => a = a.wrapping_neg(),
                Op::Ja(k) => pc += k as usize,
                Op::Jump(cond, src, jt, jf) => {
                    let v = match src {
                        Src::K(k) => k,
                        Src::X => x,
                    };
                    let taken = match cond {
                        Cond::Eq => a == v,
                        Cond::Gt => a > v,
                        Cond::Ge => a >= v,
                        Cond::Set => a & v != 0,
                    };
                    pc += usize::from(if taken { jt } else { jf });
                }
                Op::RetK(k) => return k,
                Op::RetA => return a,
                Op::RetX => return x,
                Op::Tax => x = a,
                Op::Txa => a = x,
            }
        }
        0
    }
}

fn load_be(packet: &[u8], offset: usize, size: Size) -> Option<u32> {
    match size {
        Size::Byte => packet.get(offset).map(|&b| u32::from(b)),
        Size::Half => {
            let s = packet.get(offset..offset.checked_add(2)?)?;
            Some(u32::from(u16::from_be_bytes([s[0], s[1]])))
        }
        Size::Word => {
            let s = packet.get(offset..offset.checked_add(4)?)?;
            Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
        }
    }
}

fn decode_size(bits: u16) -> Option<Size> {
    match bits {
        code::W => Some(Size::Word),
        code::H => Some(Size::Half),
        code::B => Some(Size::Byte),
        _ => None,
    }
}

fn decode(pc: usize, insn: &Insn, len: usize) -> Result<Op, Error> {
    use code::*;
    let c = insn.code;
    let k = insn.k;
    let bad = Error::BadOpcode { pc };
    let mem = |k: u32| if (k as usize) < MEMWORDS { Ok(k as u8) } else { Err(Error::BadMemory { pc }) };
    let target_ok = |n: u64| (pc as u64) + 1 + n < len as u64;
    Ok(match class(c) {
        LD => {
            let mode = c & 0xe0;
            let sz_bits = c & 0x18;
            if c & !0xff != 0 {
                return Err(bad);
            }
            match mode {
                ABS => Op::LoadAbs(decode_size(sz_bits).ok_or(bad)?, k),
                IND => Op::LoadInd(decode_size(sz_bits).ok_or(bad)?, k),
                LEN if sz_bits == W => Op::LoadLenA,
                IMM if sz_bits == W => Op::LoadImmA(k),
                MEM if sz_bits == W => Op::LoadMemA(mem(k)?),
                _ => return Err(bad),
            }
        }
        LDX => {
            if c & !0xff != 0 {
                return Err(bad);
            }
            match c & !0x07 {
                m if m == W | LEN => Op::LoadLenX,
                m if m == W | IMM => Op::LoadImmX(k),
                m if m == W | MEM => Op::LoadMemX(mem(k)?),
                m if m == B | MSH => Op::LoadMsh(k),
                _ => return Err(bad),
            }
        }
        ST if c == ST => Op::StoreA(mem(k)?),
        STX if c == STX => Op::StoreX(mem(k)?),
        ALU => {
            let src = if c & X != 0 { Src::X } else { Src::K(k) };
            if c & !(0x07 | 0xf0 | X) != 0 {
                return Err(bad);
            }
            let op = match c & 0xf0 {
                ADD => AluOp::Add,
                SUB => AluOp::Sub,
                MUL => AluOp::Mul,
                DIV => AluOp::Div,
                MOD => AluOp::Mod,
                OR => AluOp::Or,
                AND => AluOp::And,
                LSH => AluOp::Lsh,
                RSH => AluOp::Rsh,
                XOR => AluOp::Xor,
                NEG if c & X == 0 => return Ok(Op::Neg),
                _ => return Err(bad),
            };
            match (op, src) {
                (AluOp::Div | AluOp::Mod, Src::K(0)) => return Err(Error::BadConstant { pc }),
                (AluOp::Lsh | AluOp::Rsh, Src::K(k)) if k >= 32 => return Err(Error::BadConstant { pc }),
                _ => {}
            }
            Op::Alu(op, src)
        }
        JMP => {
            if c & !(0x07 | 0xf0 | X) != 0 {
                return Err(bad);
            }
            let src = if c & X != 0 { Src::X } else { Src::K(k) };
            let cond = match c & 0xf0 {
                JA if c & X == 0 => {
                    if !target_ok(u64::from(k)) {
                        return Err(Error::BadJump { pc });
                    }
                    return Ok(Op::Ja(k));
                }
                JEQ => Cond::Eq,
                JGT => Cond::Gt,
                JGE => Cond::Ge,
                JSET => Cond::Set,
                _ => return Err(bad),
            };
            if !target_ok(u64::from(insn.jt)) || !target_ok(u64::from(insn.jf)) {
                return Err(Error::BadJump { pc });
            }
            Op::Jump(cond, src, insn.jt, insn.jf)
        }
        RET => match c & !0x07 {
            K => Op::RetK(k),
            A => Op::RetA,
            X => Op::RetX,
            _ => return Err(bad),
        },
        MISC => match c & !0x07 {
            TAX => Op::Tax,
            TXA => Op::Txa,
            _ => return Err(bad),
        },
        _ => return Err(bad),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use code::*;

    #[test]
    fn udev_magic_and_bloom_filter() {
        // Matches a libudev netlink header: magic 0xfeedcafe at offset 8,
        // and bloom bit 0x0000_0004 set in word at offset 28.
        let insns = [
            Insn::stmt(LD | W | ABS, 8),
            Insn::jump(JMP | JEQ | K, 0xfeed_cafe, 0, 3),
            Insn::stmt(LD | W | ABS, 28),
            Insn::jump(JMP | JSET | K, 0x0000_0004, 0, 1),
            Insn::stmt(RET | K, 0xffff_ffff),
            Insn::stmt(RET | K, 0),
        ];
        let filter = SocketFilter::new(&insns).unwrap();
        let mut pkt = [0u8; 40];
        pkt[8..12].copy_from_slice(&0xfeed_cafeu32.to_be_bytes());
        pkt[28..32].copy_from_slice(&0x0000_0004u32.to_be_bytes());
        assert_eq!(filter.run(&pkt), 0xffff_ffff);

        // Wrong bloom bit -> dropped.
        pkt[28..32].copy_from_slice(&0x0000_0001u32.to_be_bytes());
        assert_eq!(filter.run(&pkt), 0);

        // Truncated packet -> out-of-bounds load drops cleanly.
        assert_eq!(filter.run(&pkt[..10]), 0);
    }

    #[test]
    fn byte_half_ind_msh_and_mod() {
        let insns = [
            Insn::stmt(LDX | B | MSH, 0),   // X = (pkt[0] & 0xf) * 4 = 8
            Insn::stmt(LD | H | IND, 2),    // A = u16::be(pkt[10..12])
            Insn::stmt(ALU | MOD | K, 100), // A %= 100
            Insn::stmt(RET | A, 0),
        ];
        let filter = SocketFilter::new(&insns).unwrap();
        let mut pkt = [0u8; 16];
        pkt[0] = 0x42; // low nibble 2 -> X = 8
        pkt[10..12].copy_from_slice(&0x0109u16.to_be_bytes()); // 265 % 100 = 65
        assert_eq!(filter.run(&pkt), 65);
    }
}
