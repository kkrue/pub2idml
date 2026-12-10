// SPDX-License-Identifier: MPL-2.0
//! Publisher's generic "block" record, used by both the Contents stream and
//! the Quill text stream. Ported from libmspub's `MSPUBParser::parseBlock`.
//!
//! A block is `id: u8`, `type: u8`, then data whose size depends on `type`:
//! fixed (0, 2, 4, 8, 16 or 24 bytes) or variable, where the first u32 is the
//! data length including itself.

use crate::reader::Cursor;

pub const TRAILER_DIRECTORY: u8 = 0x90;
pub const GENERAL_CONTAINER: u8 = 0x88;
pub const STRING_CONTAINER: u8 = 0xc0;
pub const DUMMY: u8 = 0x78;
pub const SHAPE_SEQNUM: u8 = 0x70;

#[derive(Debug, Clone, Default)]
pub struct Block {
    pub id: u8,
    pub kind: u8,
    pub data_offset: usize,
    pub data_length: usize,
    pub data: u32,
    pub string_data: Vec<u8>,
}

impl Block {
    pub fn end(&self) -> usize {
        self.data_offset + self.data_length
    }
}

/// Byte length of a block's data, or `None` for variable-length blocks.
fn data_length(kind: u8) -> Option<usize> {
    match kind {
        DUMMY | 0x05 | 0x08 | 0x0a => Some(0),
        0x10 | 0x12 | 0x18 | 0x1a | 0x07 => Some(2),
        0x20 | 0x22 | 0x58 | 0x68 | 0x70 | 0xb8 => Some(4),
        0x28 => Some(8),
        0x38 => Some(16),
        0x48 => Some(24),
        STRING_CONTAINER | 0x80 | 0x82 | GENERAL_CONTAINER | 0x8a | 0x90 | 0x98 | 0xa0 => None,
        _ => Some(0),
    }
}

/// Read one block. With `skip_children`, a variable-length container is
/// skipped entirely; otherwise the cursor is left just past its length field,
/// at the first child block.
pub fn parse(c: &mut Cursor, skip_children: bool) -> Block {
    let mut b = Block {
        id: c.u8(),
        kind: c.u8(),
        data_offset: c.pos(),
        ..Default::default()
    };
    match data_length(b.kind) {
        None => {
            b.data_length = c.u32() as usize;
            if b.kind == STRING_CONTAINER {
                b.string_data = c.bytes(b.data_length.saturating_sub(4));
            } else if skip_children {
                c.seek(b.end());
            }
        }
        Some(len) => {
            b.data_length = len;
            b.data = match len {
                1 => c.u8() as u32,
                2 => c.u16() as u32,
                4 => c.u32(),
                _ => {
                    c.seek(b.end());
                    0
                }
            };
        }
    }
    b
}

pub fn skip(c: &mut Cursor, b: &Block) {
    c.seek(b.end());
}

#[cfg(test)]
mod tests {
    use crate::reader::Cursor;

    #[test]
    fn fixed_and_variable_blocks() {
        // id 7, type 0x20 (4-byte data) = 0x01020304; then a container (0x88)
        // of length 8 (including itself) holding one 2-byte block.
        let data = [
            7, 0x20, 4, 3, 2, 1, 9, 0x88, 8, 0, 0, 0, 1, 0x10, 0x34, 0x12,
        ];
        let mut c = Cursor::new(&data);
        let b = super::parse(&mut c, true);
        assert_eq!((b.id, b.kind, b.data), (7, 0x20, 0x0102_0304));
        let b = super::parse(&mut c, false);
        assert_eq!((b.id, b.kind, b.data_length), (9, 0x88, 8));
        let child = super::parse(&mut c, true);
        assert_eq!((child.id, child.data), (1, 0x1234));
        assert_eq!(c.pos(), b.end());
    }
}
