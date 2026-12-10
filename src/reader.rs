// SPDX-License-Identifier: MPL-2.0
//! Little-endian cursor over a byte slice.
//!
//! Reads past the end return zero rather than failing, which mirrors how
//! libmspub tolerates truncated records. Callers bound every loop with
//! [`Cursor::still_reading`] so a damaged file can never spin forever.

#[derive(Clone)]
pub struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Cursor { data, pos: 0 }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn seek(&mut self, pos: usize) {
        self.pos = pos;
    }

    pub fn skip(&mut self, n: usize) {
        self.pos = self.pos.saturating_add(n);
    }

    /// True while the cursor is before `end` and still inside the data.
    pub fn still_reading(&self, end: usize) -> bool {
        self.pos < end && self.pos < self.data.len()
    }

    pub fn u8(&mut self) -> u8 {
        let v = self.data.get(self.pos).copied().unwrap_or(0);
        self.pos = self.pos.saturating_add(1);
        v
    }

    pub fn u16(&mut self) -> u16 {
        let lo = self.u8() as u16;
        let hi = self.u8() as u16;
        lo | (hi << 8)
    }

    pub fn u32(&mut self) -> u32 {
        let lo = self.u16() as u32;
        let hi = self.u16() as u32;
        lo | (hi << 16)
    }

    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        let start = self.pos.min(self.data.len());
        let end = self.pos.saturating_add(n).min(self.data.len());
        self.pos = self.pos.saturating_add(n);
        self.data[start..end].to_vec()
    }

    pub fn slice(&self, start: usize, end: usize) -> &'a [u8] {
        let s = start.min(self.data.len());
        let e = end.min(self.data.len()).max(s);
        &self.data[s..e]
    }
}

/// Decode UTF-16LE bytes, replacing unpaired surrogates.
pub fn utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_past_end_are_zero() {
        let mut c = super::Cursor::new(&[1]);
        assert_eq!(c.u32(), 1);
        assert_eq!(c.u32(), 0);
        assert!(!c.still_reading(usize::MAX));
    }
}
