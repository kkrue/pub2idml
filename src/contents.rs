// SPDX-License-Identifier: MPL-2.0
//! The `Contents` stream: document size, pages, shapes and the palette.
//! Ported from libmspub's `MSPUBParser::parseContents` and friends
//! (Publisher 2002 and later).

use crate::block::{self, Block, GENERAL_CONTAINER, SHAPE_SEQNUM, TRAILER_DIRECTORY};
use crate::model::{Document, Rgb, VAlign};
use crate::reader::Cursor;

// Chunk types
const SHAPE: u32 = 0x01;
const ALTSHAPE: u32 = 0x20;
const DOCUMENT: u32 = 0x44;
const PAGE: u32 = 0x43;
const PALETTE: u32 = 0x5c;
const GROUP: u32 = 0x30;
const LOGO: u32 = 0x31;
const TABLE: u32 = 0x10;

// Block ids
const CHUNK_TYPE: u8 = 0x2;
const CHUNK_OFFSET: u8 = 0x4;
const CHUNK_PARENT_SEQNUM: u8 = 0x5;
const DOCUMENT_SIZE: u8 = 0x12;
const DOCUMENT_WIDTH: u8 = 0x1;
const DOCUMENT_HEIGHT: u8 = 0x2;
const DOCUMENT_PAGE_LIST: u8 = 0x2;
const PAGE_BG_SHAPE: u8 = 0xa;
const PAGE_SHAPES: u8 = 0x2;
const THIS_MASTER_NAME: u8 = 0xe;
const APPLIED_MASTER_NAME: u8 = 0xd;
const SHAPE_TEXT_ID: u8 = 0x27;
const SHAPE_VALIGN: u8 = 0x35;
const SHAPE_CROP: u8 = 0xb7;

#[derive(Debug, Clone)]
struct Chunk {
    kind: u32,
    offset: usize,
    seq: u32,
}

/// Pages with these sequence numbers are placeholders Publisher always writes.
fn is_dummy_page(seq: u32) -> bool {
    matches!(seq, 0x10d | 0x110 | 0x113 | 0x117)
}

pub fn parse(data: &[u8], doc: &mut Document) -> Result<(), String> {
    let mut c = Cursor::new(data);
    c.seek(0x1a);
    let trailer_offset = c.u32() as usize;
    c.seek(trailer_offset);
    let _trailer_length = c.u32();

    let mut chunks: Vec<Chunk> = Vec::new();
    let mut seq: i64 = -1;
    let mut found_directory = false;
    for _ in 0..3 {
        let part = block::parse(&mut c, false);
        if part.kind != TRAILER_DIRECTORY {
            continue;
        }
        found_directory = true;
        while c.still_reading(part.end()) {
            let b = block::parse(&mut c, false);
            seq += 1;
            if b.kind == GENERAL_CONTAINER {
                if let Some(ch) = parse_chunk_reference(&mut c, &b, seq as u32) {
                    chunks.push(ch);
                }
            } else {
                block::skip(&mut c, &b);
            }
        }
        break;
    }
    if !found_directory {
        return Err("no trailer directory in Contents stream".into());
    }
    let document = chunks
        .iter()
        .find(|ch| ch.kind == DOCUMENT)
        .cloned()
        .ok_or("no document chunk")?;

    for ch in chunks.iter().filter(|ch| ch.kind == PALETTE) {
        c.seek(ch.offset);
        parse_palette(&mut c, ch, doc);
    }
    for ch in chunks
        .iter()
        .filter(|ch| matches!(ch.kind, SHAPE | ALTSHAPE | GROUP | TABLE | LOGO))
    {
        c.seek(ch.offset);
        parse_shape(&mut c, ch, doc);
    }
    c.seek(document.offset);
    parse_document(&mut c, doc);
    for ch in chunks.iter().filter(|ch| ch.kind == PAGE) {
        c.seek(ch.offset);
        parse_page(&mut c, ch, doc);
    }
    // libmspub: make sure index 0 is black when the palette is short.
    if doc.palette.len() < 8 {
        doc.palette.insert(0, Rgb(0, 0, 0));
    }
    Ok(())
}

fn parse_chunk_reference(c: &mut Cursor, b: &Block, seq: u32) -> Option<Chunk> {
    let (mut kind, mut offset) = (None, None);
    while c.still_reading(b.end()) {
        let sb = block::parse(c, true);
        match sb.id {
            CHUNK_TYPE => kind = Some(sb.data),
            CHUNK_OFFSET => offset = Some(sb.data as usize),
            CHUNK_PARENT_SEQNUM => {}
            _ => {}
        }
    }
    Some(Chunk {
        kind: kind?,
        offset: offset?,
        seq,
    })
}

fn parse_document(c: &mut Cursor, doc: &mut Document) {
    let begin = c.pos();
    let len = c.u32() as usize;
    while c.still_reading(begin + len) {
        let info = block::parse(c, false);
        if info.id == DOCUMENT_SIZE {
            while c.still_reading(info.end()) {
                let sub = block::parse(c, true);
                match sub.id {
                    DOCUMENT_WIDTH => doc.width_emu = Some(sub.data),
                    DOCUMENT_HEIGHT => doc.height_emu = Some(sub.data),
                    _ => {}
                }
            }
        } else if info.id == DOCUMENT_PAGE_LIST {
            c.seek(info.data_offset + 4);
            while c.still_reading(info.end()) {
                let sub = block::parse(c, true);
                if sub.id == 0 {
                    doc.page_order.push(sub.data);
                }
            }
        } else {
            block::skip(c, &info);
        }
    }
}

fn parse_page(c: &mut Cursor, ch: &Chunk, doc: &mut Document) {
    let length = c.u32() as usize;
    if !is_dummy_page(ch.seq) {
        doc.pages.entry(ch.seq).or_default();
    }
    while c.still_reading(ch.offset + length) {
        let info = block::parse(c, false);
        match info.id {
            PAGE_BG_SHAPE => {
                if let Some(p) = doc.pages.get_mut(&ch.seq) {
                    p.background_shape = Some(info.data);
                }
            }
            PAGE_SHAPES => {
                while c.still_reading(info.end()) {
                    let sub = block::parse(c, true);
                    if sub.kind == SHAPE_SEQNUM {
                        doc.shape_mut(sub.data).page = Some(ch.seq);
                    }
                }
            }
            THIS_MASTER_NAME => {
                if info.string_data.iter().any(|&b| b != 0) {
                    doc.master_pages.insert(ch.seq);
                }
            }
            APPLIED_MASTER_NAME => {
                if let Some(p) = doc.pages.get_mut(&ch.seq) {
                    p.master = Some(info.data);
                }
            }
            _ => block::skip(c, &info),
        }
    }
}

fn parse_shape(c: &mut Cursor, ch: &Chunk, doc: &mut Document) {
    let pos = c.pos();
    let length = c.u32() as usize;
    if ch.kind == TABLE {
        doc.warn(format!("table shape {:#x} is not converted yet", ch.seq));
    }
    while c.still_reading(pos + length) {
        let info = block::parse(c, true);
        match info.id {
            SHAPE_TEXT_ID => doc.shape_mut(ch.seq).text_id = Some(info.data),
            SHAPE_VALIGN => {
                doc.shape_mut(ch.seq).valign = match info.data {
                    1 => VAlign::Middle,
                    2 => VAlign::Bottom,
                    _ => VAlign::Top,
                }
            }
            SHAPE_CROP if info.data != 0 => doc.shape_mut(ch.seq).crop_type = Some(info.data),
            _ => {}
        }
    }
}

fn parse_palette(c: &mut Cursor, ch: &Chunk, doc: &mut Document) {
    let length = c.u32() as usize;
    while c.still_reading(ch.offset + length) {
        let info = block::parse(c, false);
        if info.kind == 0xa0 {
            while c.still_reading(info.end()) {
                let sub = block::parse(c, false);
                if sub.kind == GENERAL_CONTAINER {
                    while c.still_reading(sub.end()) {
                        let e = block::parse(c, true);
                        if e.id == 0x01 {
                            doc.palette.push(Rgb(
                                e.data as u8,
                                (e.data >> 8) as u8,
                                (e.data >> 16) as u8,
                            ));
                        }
                    }
                } else if sub.kind == block::DUMMY {
                    doc.palette.push(Rgb(0, 0, 0));
                }
                block::skip(c, &sub);
            }
        }
        block::skip(c, &info);
    }
}
