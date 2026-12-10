// SPDX-License-Identifier: MPL-2.0
//! The Quill stream (`Quill/QuillSub/CONTENTS`): text, character and
//! paragraph formatting, text colors and font names.
//! Ported from libmspub's `MSPUBParser::parseQuill` and helpers.

use crate::block::{self, Block, GENERAL_CONTAINER};
use crate::model::{
    Align, CharStyle, ColorRef, Document, EMUS_PER_INCH, LineSpacing, ParaStyle, Paragraph, Span,
};
use crate::reader::{Cursor, utf16le};

struct ChunkRef {
    name: String,
    offset: usize,
}

/// A run of text sharing one style; `last` is an absolute stream offset.
struct StyleRun<S> {
    last: usize,
    style: S,
}

pub fn parse(data: &[u8], doc: &mut Document) {
    let mut c = Cursor::new(data);
    let mut refs: Vec<ChunkRef> = Vec::new();
    let mut list_offset: usize = 0x18;
    let mut seen = std::collections::HashSet::new();
    while list_offset != 0xffff_ffff {
        c.seek(list_offset + 2);
        let n = c.u16();
        list_offset = c.u32() as usize;
        if !seen.insert(list_offset) {
            break; // cycle: broken file
        }
        for _ in 0..n {
            c.u16();
            let name = String::from_utf8_lossy(&c.bytes(4)).into_owned();
            let _id = c.u16();
            c.skip(4);
            let _name2 = c.bytes(4);
            let offset = c.u32() as usize;
            let _length = c.u32();
            refs.push(ChunkRef { name, offset });
        }
    }

    let mut text_lengths = Vec::new();
    let mut text_ids = Vec::new();
    let mut spans: Vec<StyleRun<CharStyle>> = Vec::new();
    let mut paras: Vec<StyleRun<ParaStyle>> = Vec::new();
    let mut text_chunk = None;
    let mut stsh_count = 0;

    for r in &refs {
        c.seek(r.offset);
        match r.name.as_str() {
            "TEXT" => text_chunk = Some(r.offset),
            "STRS" => {
                let n = c.u32();
                let skip = c.u32() as usize;
                c.seek(4 + r.offset + skip);
                for _ in 0..n {
                    text_lengths.push(c.u32() as usize);
                }
            }
            "SYID" => {
                c.u32();
                let n = c.u32();
                for _ in 0..n {
                    text_ids.push(c.u32());
                }
            }
            "PL  " => parse_colors(&mut c, doc),
            "FDPC" => spans.extend(parse_runs(&mut c, r.offset, char_style)),
            "FDPP" => paras.extend(parse_runs(&mut c, r.offset, para_style)),
            "STSH" => {
                if stsh_count == 1 {
                    parse_default_styles(&mut c, r.offset, doc);
                }
                stsh_count += 1;
            }
            "FONT" => parse_fonts(&mut c, doc),
            _ => {}
        }
    }

    let Some(text_offset) = text_chunk else {
        return;
    };
    if spans.is_empty() || paras.is_empty() {
        return;
    }
    c.seek(text_offset);
    let mut bytes_read = 0usize;
    let (mut si, mut pi) = (0usize, 0usize);
    for (j, &id) in text_ids.iter().enumerate() {
        let Some(&len) = text_lengths.get(j) else {
            break;
        };
        let mut out: Vec<Paragraph> = Vec::new();
        let mut cur_spans: Vec<Span> = Vec::new();
        let mut text: Vec<u8> = Vec::new();
        let mut k = 0;
        while k < len && pi < paras.len() && si < spans.len() {
            text.push(c.u8());
            text.push(c.u8());
            bytes_read += 2;
            if bytes_read >= spans[si].last.saturating_sub(text_offset) {
                if !text.is_empty() {
                    cur_spans.push(Span {
                        text: utf16le(&text),
                        style: spans[si].style.clone(),
                    });
                }
                si += 1;
                text.clear();
            }
            if bytes_read >= paras[pi].last.saturating_sub(text_offset) {
                if !text.is_empty() {
                    let st = spans.get(si).map(|s| s.style.clone()).unwrap_or_default();
                    cur_spans.push(Span {
                        text: utf16le(&text),
                        style: st,
                    });
                }
                text.clear();
                if !cur_spans.is_empty() {
                    out.push(Paragraph {
                        spans: std::mem::take(&mut cur_spans),
                        style: paras[pi].style.clone(),
                    });
                }
                pi += 1;
            }
            k += 1;
        }
        if !text.is_empty() && si < spans.len() {
            cur_spans.push(Span {
                text: utf16le(&text),
                style: spans[si].style.clone(),
            });
        }
        if !cur_spans.is_empty() && pi < paras.len() {
            out.push(Paragraph {
                spans: cur_spans,
                style: paras[pi].style.clone(),
            });
        }
        doc.texts.insert(id, out);
    }
}

fn parse_runs<S>(
    c: &mut Cursor,
    chunk: usize,
    read: impl Fn(&mut Cursor) -> S,
) -> Vec<StyleRun<S>> {
    let n = c.u16() as usize;
    c.skip(6);
    let ends: Vec<usize> = (0..n).map(|_| c.u32() as usize).collect();
    let offs: Vec<usize> = (0..n).map(|_| c.u16() as usize).collect();
    ends.into_iter()
        .zip(offs)
        .map(|(last, off)| {
            c.seek(chunk + off);
            StyleRun {
                last,
                style: read(c),
            }
        })
        .collect()
}

fn parse_colors(c: &mut Cursor, doc: &mut Document) {
    let n = c.u32();
    c.skip(8);
    for _ in 0..n {
        let start = c.pos();
        let len = c.u32() as usize;
        if len == 0 {
            break;
        }
        while c.still_reading(start + len) {
            let b = block::parse(c, true);
            if b.id == 0x01 {
                doc.text_colors.push(ColorRef::new(b.data));
            }
        }
        c.seek(start + len);
    }
}

fn parse_fonts(c: &mut Cursor, doc: &mut Document) {
    c.u32();
    let n = c.u32() as usize;
    c.skip(12 + 4 * n);
    for _ in 0..n {
        let len = c.u16() as usize;
        if len > 0 {
            let name = utf16le(&c.bytes(len * 2));
            doc.fonts.push(name.trim_end_matches('\0').to_string());
        }
        c.u32();
    }
}

fn parse_default_styles(c: &mut Cursor, chunk: usize, doc: &mut Document) {
    c.u32();
    let n = (c.u32() as usize).min(c.len());
    c.skip(12);
    let offsets: Vec<usize> = (0..n).map(|_| c.u32() as usize).collect();
    for (i, off) in offsets.into_iter().enumerate() {
        c.seek(chunk + 20 + off);
        c.u16();
        if i % 2 == 0 {
            doc.default_char_styles.push(char_style(c));
        } else {
            doc.default_para_styles.push(para_style(c));
        }
    }
}

fn first_child_value(c: &mut Cursor, info: &Block, want_id: Option<u8>) -> Option<u32> {
    c.seek(info.data_offset + 4);
    while c.still_reading(info.end()) {
        let sub = block::parse(c, true);
        match want_id {
            Some(id) if sub.id == id => {
                c.seek(info.end());
                return Some(sub.data);
            }
            None if sub.kind == GENERAL_CONTAINER => {
                c.seek(sub.data_offset + 4);
                if c.still_reading(sub.end()) {
                    let v = block::parse(c, true);
                    c.seek(info.end());
                    return Some(v.data);
                }
            }
            _ => {}
        }
    }
    None
}

fn char_style(c: &mut Cursor) -> CharStyle {
    let mut s = CharStyle::default();
    let start = c.pos();
    let len = c.u32() as usize;
    while c.still_reading(start + len) {
        let b = block::parse(c, true);
        match b.id {
            0x02 => s.bold = true,
            0x03 => s.italic = true,
            0x1e => s.underline = b.data & 0xff != 0,
            0x0c => s.size_pt = Some(b.data as f64 * 72.0 / EMUS_PER_INCH),
            0x2e => s.color_index = Some(b.data as usize),
            0x44 => {
                let end = b.end();
                s.color_index = first_child_value(c, &b, Some(0x00)).map(|v| v as usize);
                c.seek(end);
            }
            0x24 => {
                let end = b.end();
                s.font_index = first_child_value(c, &b, None).map(|v| v as usize);
                c.seek(end);
            }
            0x0f => match b.data {
                1 => s.superscript = true,
                2 => s.subscript = true,
                _ => {}
            },
            0x13 => s.small_caps = true,
            0x14 => s.all_caps = true,
            0x20 => s.scale_pct = Some(b.data as f64 / 10.0),
            _ => {}
        }
    }
    s
}

fn para_style(c: &mut Cursor) -> ParaStyle {
    let mut s = ParaStyle::default();
    let start = c.pos();
    let len = c.u32() as usize;
    while c.still_reading(start + len) {
        let b = block::parse(c, true);
        match b.id {
            0x04 => {
                s.align = Some(match b.data & 0xff {
                    2 => Align::Center,
                    1 => Align::Right,
                    6 => Align::Justify,
                    _ => Align::Left,
                })
            }
            0x19 => s.default_char_style = Some(b.data),
            0x34 => {
                if b.data & 1 != 0 {
                    s.line_spacing = Some(LineSpacing::Points(
                        (b.data - 1) as f64 / 8.0 * 72.0 / EMUS_PER_INCH,
                    ));
                } else if b.data & 2 != 0 {
                    s.line_spacing = Some(LineSpacing::Lines(
                        (b.data - 2) as f64 / EMUS_PER_INCH * 72.0 / 96.0,
                    ));
                }
            }
            0x12 => s.space_before = Some(b.data),
            0x13 => s.space_after = Some(b.data),
            0x0c => s.first_indent = Some(b.data as i32),
            0x0d => s.left_indent = Some(b.data),
            0x0e => s.right_indent = Some(b.data),
            0x32 => {
                let end = b.end();
                c.seek(b.data_offset + 4);
                while c.still_reading(end) {
                    let arr = block::parse(c, true);
                    if arr.id == 0x28 {
                        c.seek(arr.data_offset + 4);
                        while c.still_reading(arr.end()) {
                            let e = block::parse(c, true);
                            if e.kind == GENERAL_CONTAINER {
                                c.seek(e.data_offset + 4);
                                let t = block::parse(c, true);
                                if t.id == 0x00 {
                                    s.tabs.push(t.data);
                                }
                                c.seek(e.end());
                            }
                        }
                    }
                }
                c.seek(end);
            }
            0x57 => {
                let end = b.end();
                c.seek(b.data_offset + 4);
                while c.still_reading(end) {
                    let sub = block::parse(c, true);
                    if sub.id == 0x01 && sub.data != 0 {
                        s.bullet = Some(sub.data);
                    }
                }
                c.seek(end);
            }
            _ => {}
        }
    }
    s
}
