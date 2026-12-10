// SPDX-License-Identifier: MPL-2.0
//! The Escher (Office Drawing) streams: pictures, and the shape tree that
//! gives each shape its position, rotation, fill and outline.
//! Ported from libmspub's `MSPUBParser::parseEscher*` and `getNewFill`.

use std::collections::HashMap;

use crate::model::{ColorRef, Document, Fill, Image, ImageKind, Line, Node, Rect};
use crate::reader::Cursor;

const DGG_CONTAINER: u16 = 0xf000;
const BSTORE_CONTAINER: u16 = 0xf001;
const DG_CONTAINER: u16 = 0xf002;
const BSE: u16 = 0xf007;
const SPGR_CONTAINER: u16 = 0xf003;
const SP_CONTAINER: u16 = 0xf004;
const FSPGR: u16 = 0xf009;
const FSP: u16 = 0xf00a;
const FOPT: u16 = 0xf00b;
const CHILD_ANCHOR: u16 = 0xf00f;
const CLIENT_ANCHOR: u16 = 0xf010;
const CLIENT_DATA: u16 = 0xf011;
const TERTIARY_FOPT: u16 = 0xf122;

// Property ids (with their flag bits, as libmspub keys them)
const PXID: u16 = 0x4104;
const BG_PXID: u16 = 0x4186;
const CROP_FROM_TOP: u16 = 0x0100; // then bottom, left, right; signed 16.16 fractions
const ROTATION: u16 = 0x0004;
const FILL_TYPE: u16 = 0x0180;
const FILL_COLOR: u16 = 0x0181;
const FILL_OPACITY: u16 = 0x0182;
const FILL_BACK_COLOR: u16 = 0x0183;
const FIELD_STYLE_BOOL_PROPS: u16 = 0x01bf;
const LINE_COLOR: u16 = 0x01c0;
const LINE_WIDTH: u16 = 0x01cb;
const LINE_STYLE_BOOL_PROPS: u16 = 0x01ff;
const GEOM_BOOL_PROPS: u16 = 0x017f;
const DX_TEXT_LEFT: u16 = 0x0081;
const DY_TEXT_TOP: u16 = 0x0082;
const DX_TEXT_RIGHT: u16 = 0x0083;
const DY_TEXT_BOTTOM: u16 = 0x0084;
const NUM_COLUMNS: u16 = 0x008c;
const COLUMN_SPACING: u16 = 0x008d;
const SHAPE_ID: u16 = 0x6801;
const XS: u16 = 0x2001;
const YS: u16 = 0x2002;
const XE: u16 = 0x2003;
const YE: u16 = 0x2004;

const SF_GROUP: u32 = 0x1;
const SF_FLIP_H: u32 = 0x40;
const SF_FLIP_V: u32 = 0x80;

const FLAG_USE_LINE: u32 = 1 << 19;
const FLAG_LINE: u32 = 1 << 3;
const FLAG_GEOM_USE_LINE_OK: u32 = 1 << 12;
const FLAG_GEOM_LINE_OK: u32 = 1 << 28;

#[derive(Clone, Copy)]
struct Rec {
    initial: u16,
    kind: u16,
    off: usize,
    len: usize,
}

impl Rec {
    fn end(&self) -> usize {
        self.off + self.len
    }
    fn instance(&self) -> u16 {
        self.initial >> 4
    }
}

fn read_rec(c: &mut Cursor) -> Rec {
    let initial = c.u16();
    let kind = c.u16();
    let len = c.u32() as usize;
    Rec {
        initial,
        kind,
        off: c.pos(),
        len,
    }
}

/// DGG and DG containers are followed by 4 bytes of padding in .pub files.
fn tail(kind: u16) -> usize {
    if matches!(kind, DGG_CONTAINER | DG_CONTAINER) {
        4
    } else {
        0
    }
}

/// Client anchor and client data repeat their length at the start.
fn extra_header(kind: u16) -> usize {
    if matches!(kind, CLIENT_ANCHOR | CLIENT_DATA) {
        4
    } else {
        0
    }
}

fn find(c: &mut Cursor, end: usize, kinds: &[u16]) -> Option<Rec> {
    while c.still_reading(end) {
        let r = read_rec(c);
        if kinds.contains(&r.kind) {
            return Some(r);
        }
        c.seek(r.end() + tail(r.kind));
    }
    None
}

fn find_in(c: &mut Cursor, parent: &Rec, kind: u16) -> Option<Rec> {
    c.seek(parent.off);
    find(c, parent.end(), &[kind])
}

/// Simple id/value pairs (anchor, client data).
fn values(c: &mut Cursor, r: &Rec) -> HashMap<u16, u32> {
    let mut m = HashMap::new();
    c.seek(r.off + extra_header(r.kind));
    while c.still_reading(r.end()) {
        let id = c.u16();
        if id == 0 && !c.still_reading(r.end()) {
            break;
        }
        m.insert(id, c.u32());
    }
    m
}

/// FOPT property table; complex values are skipped (not needed yet).
fn fopt(c: &mut Cursor, r: &Rec) -> HashMap<u16, u32> {
    let mut m = HashMap::new();
    c.seek(r.off);
    for _ in 0..r.instance() {
        if !c.still_reading(r.end()) {
            break;
        }
        let id = c.u16();
        m.insert(id, c.u32());
    }
    m
}

fn blip_kind(kind: u16) -> Option<ImageKind> {
    Some(match kind {
        0xf01a => ImageKind::Emf,
        0xf01b => ImageKind::Wmf,
        0xf01c => ImageKind::Pict,
        0xf01d => ImageKind::Jpeg,
        0xf01e => ImageKind::Png,
        0xf01f => ImageKind::Dib,
        0xf029 => ImageKind::Tiff,
        0xf02a => ImageKind::JpegCmyk,
        _ => return None,
    })
}

fn blip_header_len(kind: ImageKind, instance: u16) -> usize {
    let (one_uid, off) = match kind {
        ImageKind::Wmf => (instance == 0x216, 0x34),
        ImageKind::Emf => (instance == 0x3d4, 0x34),
        ImageKind::Png => (instance == 0x6e0, 0x11),
        ImageKind::Jpeg => (instance == 0x46a || instance == 0x6e2, 0x11),
        ImageKind::JpegCmyk => (instance == 0x46b || instance == 0x6e3, 33),
        ImageKind::Dib => (instance == 0x7a8, 0x11),
        ImageKind::Tiff => (instance == 0x6e4, 0x11),
        ImageKind::Pict => (true, 0x11),
    };
    off + if one_uid { 0 } else { 0x10 }
}

/// Read every picture from `Escher/EscherDelayStm`, numbered from 1.
pub fn parse_pictures(data: &[u8], doc: &mut Document) {
    let mut c = Cursor::new(data);
    while c.still_reading(c.len()) {
        let r = read_rec(&mut c);
        match blip_kind(r.kind) {
            Some(kind) => {
                let start = r.off + blip_header_len(kind, r.instance());
                let mut bytes = c.slice(start, r.end()).to_vec();
                let mut kind = kind;
                if matches!(kind, ImageKind::Wmf | ImageKind::Emf) {
                    bytes = inflate_metafile(&bytes).unwrap_or(bytes);
                    // Many metafiles just wrap one pasted bitmap; unwrap those.
                    if kind == ImageKind::Emf
                        && let Some(png) = emf_single_bitmap(&bytes).and_then(|bmp| to_png(&bmp))
                    {
                        bytes = png;
                        kind = ImageKind::Png;
                    }
                    if kind != ImageKind::Png {
                        doc.warn(format!(
                            "picture {} is a Windows metafile; most layout apps cannot show it",
                            doc.images.len() + 1
                        ));
                    }
                } else if kind == ImageKind::Dib {
                    if let Some(png) = to_png(&dib_to_bmp(&bytes)) {
                        bytes = png;
                        kind = ImageKind::Png;
                    } else {
                        bytes = dib_to_bmp(&bytes);
                    }
                }
                doc.images.push(Some(Image { kind, data: bytes }));
            }
            None => doc.images.push(None),
        }
        c.seek(r.end());
    }
}

fn inflate_metafile(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    // The 2-byte zlib header is already skipped; this is a raw deflate stream.
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(bytes)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

/// If an EMF consists of a single EMR_STRETCHDIBITS bitmap, return it as BMP.
fn emf_single_bitmap(emf: &[u8]) -> Option<Vec<u8>> {
    const EMR_STRETCHDIBITS: u32 = 81;
    const EMR_EOF: u32 = 14;
    let rd =
        |o: usize| -> Option<u32> { Some(u32::from_le_bytes(emf.get(o..o + 4)?.try_into().ok()?)) };
    let (mut i, mut found) = (0usize, None);
    while i + 8 <= emf.len() {
        let (t, size) = (rd(i)?, rd(i + 4)? as usize);
        if size < 8 {
            break;
        }
        match t {
            EMR_STRETCHDIBITS if found.is_none() => found = Some(i),
            EMR_STRETCHDIBITS => return None, // several bitmaps: a real drawing
            2..=8 | 42 | 43 | 54 | 86..=88 | 96 => return None, // vector drawing records
            EMR_EOF => break,
            _ => {}
        }
        i += size;
    }
    let r = found?;
    let (off_bmi, cb_bmi) = (rd(r + 48)? as usize, rd(r + 52)? as usize);
    let (off_bits, cb_bits) = (rd(r + 56)? as usize, rd(r + 60)? as usize);
    let bmi = emf.get(r + off_bmi..r + off_bmi + cb_bmi)?;
    let bits = emf.get(r + off_bits..r + off_bits + cb_bits)?;
    let mut out = Vec::with_capacity(14 + cb_bmi + cb_bits);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((14 + cb_bmi + cb_bits) as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&((14 + cb_bmi) as u32).to_le_bytes());
    out.extend_from_slice(bmi);
    out.extend_from_slice(bits);
    Some(out)
}

fn to_png(bmp: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory_with_format(bmp, image::ImageFormat::Bmp).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn dib_to_bmp(dib: &[u8]) -> Vec<u8> {
    if dib.len() < 0x32 {
        return dib.to_vec();
    }
    let bpp = u16::from_le_bytes([dib[0x0e], dib[0x0f]]) as u32;
    let mut colors = u32::from_le_bytes([dib[0x20], dib[0x21], dib[0x22], dib[0x23]]);
    if colors == 0 && bpp <= 8 {
        colors = 1 << bpp;
    }
    let mut out = Vec::with_capacity(dib.len() + 14);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((dib.len() + 14) as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(0x36 + 4 * colors).to_le_bytes());
    out.extend_from_slice(dib);
    out
}

/// Parse `Escher/EscherStm`: picture slots, then every drawing's shape tree.
pub fn parse_shapes(data: &[u8], doc: &mut Document) {
    let mut c = Cursor::new(data);
    let end = c.len();
    // Map picture ids (pxId) to picture indices. Each BSE record is one
    // picture slot; a slot whose UID is all zeros is empty (a deleted
    // picture) and has no entry in the delay stream.
    let mut slots: Vec<Option<usize>> = Vec::new();
    if let Some(dgg) = find(&mut c, end, &[DGG_CONTAINER]) {
        if let Some(bsc) = find(&mut c, dgg.end(), &[BSTORE_CONTAINER]) {
            let mut next = 1usize;
            while c.still_reading(bsc.end()) {
                let bse = read_rec(&mut c);
                if bse.kind != BSE {
                    c.seek(bse.end());
                    continue;
                }
                c.seek(bse.off + 2); // after btWin32 and btMacOS
                let empty = (0..4).all(|_| c.u32() == 0);
                slots.push(if empty {
                    None
                } else {
                    next += 1;
                    Some(next - 1)
                });
                c.seek(bse.end());
            }
        }
        c.seek(dgg.end() + tail(DGG_CONTAINER));
    }
    let mut p = Parser { c, slots };
    while let Some(dg) = find(&mut p.c, end, &[DG_CONTAINER]) {
        while let Some(spgr) = find(&mut p.c, dg.end(), &[SPGR_CONTAINER]) {
            let nodes = p.group(doc, &spgr, Coord::default(), Rect::default(), 0);
            doc.top_level
                .extend(nodes.into_iter().filter(|n| !is_placeholder(n)));
            p.c.seek(spgr.end());
        }
        p.c.seek(dg.end() + tail(DG_CONTAINER));
    }
}

#[derive(Clone, Copy, Default)]
struct Coord {
    xs: i64,
    ys: i64,
    xe: i64,
    ye: i64,
}

struct Parser<'a> {
    c: Cursor<'a>,
    slots: Vec<Option<usize>>,
}

impl Parser<'_> {
    fn picture(&self, pxid: u32) -> Option<usize> {
        (pxid as usize)
            .checked_sub(1)
            .and_then(|i| self.slots.get(i).copied().flatten())
    }

    /// Returns the nodes of a group. The first shape in a group container is
    /// its "group leader", which carries the group's own seq/anchor.
    fn group(
        &mut self,
        doc: &mut Document,
        spgr: &Rec,
        mut sys: Coord,
        mut abs: Rect,
        depth: u32,
    ) -> Vec<Node> {
        let mut out = Vec::new();
        if depth > 32 {
            return out;
        }
        while let Some(r) = find(&mut self.c, spgr.end(), &[SPGR_CONTAINER, SP_CONTAINER]) {
            if r.kind == SPGR_CONTAINER {
                let children = self.group(doc, &r, sys, abs, depth + 1);
                out.push(lift_leader(children));
            } else if let Some(n) = self.shape(doc, &r, &mut sys, &mut abs) {
                out.push(n);
            }
            let next = r.end() + tail(r.kind);
            self.c.seek(next);
        }
        out
    }

    fn shape(
        &mut self,
        doc: &mut Document,
        sp: &Rec,
        sys: &mut Coord,
        abs: &mut Rect,
    ) -> Option<Node> {
        let parent_sys = *sys;
        let mut defines_coords = false;
        if let Some(r) = find_in(&mut self.c, sp, FSPGR) {
            self.c.seek(r.off);
            let (a, b, cc, d) = (
                self.c.u32() as i32,
                self.c.u32() as i32,
                self.c.u32() as i32,
                self.c.u32() as i32,
            );
            *sys = Coord {
                xs: a.min(cc) as i64,
                ys: b.min(d) as i64,
                xe: a.max(cc) as i64,
                ye: b.max(d) as i64,
            };
            defines_coords = true;
        }
        let mut st = 1u32;
        let mut flags = 0u32;
        if let Some(r) = find_in(&mut self.c, sp, FSP) {
            st = r.instance() as u32;
            self.c.seek(r.off + 4);
            flags = self.c.u32();
        }
        let is_leader = flags & SF_GROUP != 0;
        let data = find_in(&mut self.c, sp, CLIENT_DATA)?;
        let seq = *values(&mut self.c, &data).get(&SHAPE_ID)?;

        {
            let s = doc.shape_mut(seq);
            s.escher_type = Some(st);
            s.flip_v = flags & SF_FLIP_V != 0;
            s.flip_h = flags & SF_FLIP_H != 0;
        }
        self.c.seek(sp.off);
        let anchor = find(&mut self.c, sp.end(), &[CLIENT_ANCHOR, CHILD_ANCHOR]);
        if anchor.is_none() && !is_leader {
            return Some(Node::Shape(seq));
        }
        let tert = find_in(&mut self.c, sp, TERTIARY_FOPT)
            .map(|r| fopt(&mut self.c, &r))
            .unwrap_or_default();
        let mut rotated90 = false;
        if let Some(r) = find_in(&mut self.c, sp, FOPT) {
            let v = fopt(&mut self.c, &r);
            self.apply_fopt(doc, seq, &v, &tert, &mut rotated90);
        }
        if let Some(a) = anchor {
            let mut rect = if a.kind == CLIENT_ANCHOR {
                let v = values(&mut self.c, &a);
                let g = |k| *v.get(&k).unwrap_or(&0) as i32 as i64;
                Rect::new(g(XS), g(YS), g(XE), g(YE))
            } else {
                self.c.seek(a.off);
                let sw = (parent_sys.xe - parent_sys.xs).max(1) as f64;
                let sh = (parent_sys.ye - parent_sys.ys).max(1) as f64;
                let wx = abs.width() as f64 / sw;
                let hy = abs.height() as f64 / sh;
                let mut rd = || self.c.u32() as i32 as i64;
                let (x0, y0, x1, y1) = (rd(), rd(), rd(), rd());
                Rect::new(
                    ((x0 - parent_sys.xs) as f64 * wx) as i64 + abs.xs,
                    ((y0 - parent_sys.ys) as f64 * hy) as i64 + abs.ys,
                    ((x1 - parent_sys.xs) as f64 * wx) as i64 + abs.xs,
                    ((y1 - parent_sys.ys) as f64 * hy) as i64 + abs.ys,
                )
            };
            if rotated90 {
                // The anchor holds the rotated outline; recover the frame.
                let (w, h) = (rect.width(), rect.height());
                let (cx, cy) = (rect.xs + w / 2, rect.ys + h / 2);
                let (xs, ys) = (cx - h / 2, cy - w / 2);
                rect = Rect::new(xs, ys, xs + h, ys + w);
            }
            doc.shape_mut(seq).bounds = Some(rect);
            if defines_coords {
                *abs = rect;
            }
        }
        if is_leader {
            // Placeholder: the enclosing group() call lifts this seq.
            return Some(Node::Group {
                seq: Some(seq),
                children: Vec::new(),
            });
        }
        Some(Node::Shape(seq))
    }

    fn apply_fopt(
        &self,
        doc: &mut Document,
        seq: u32,
        v: &HashMap<u16, u32>,
        tert: &HashMap<u16, u32>,
        rotated90: &mut bool,
    ) {
        let img = v.get(&PXID).and_then(|&px| self.picture(px));
        let fill = self.fill(v);
        let s = doc.shape_mut(seq);
        if let Some(i) = img {
            s.image = Some(i);
        }
        for k in 0..4u16 {
            if let Some(&v) = v.get(&(CROP_FROM_TOP + k)) {
                s.crop[k as usize] = v as i32 as f64 / 65536.0;
            }
        }
        if let Some(f) = fill {
            s.fill = Some(f);
        }
        let line_flags = v.get(&LINE_STYLE_BOOL_PROPS);
        let geom_flags = v.get(&GEOM_BOOL_PROPS);
        if line_exists(line_flags, geom_flags)
            && let Some(&col) = v.get(&LINE_COLOR)
        {
            let w = v.get(&LINE_WIDTH).copied().unwrap_or(9525);
            s.lines = vec![Line {
                color: ColorRef::new(col),
                width_emu: w,
                exists: true,
            }];
        }
        if let Some(&r) = v.get(&ROTATION) {
            let deg = (r as i32 as f64 / 65536.0).rem_euclid(360.0);
            s.rotation = deg.trunc();
            *rotated90 = (45.0..135.0).contains(&deg) || (225.0..315.0).contains(&deg);
        }
        let m = |k| {
            v.get(&k)
                .copied()
                .unwrap_or(crate::model::DEFAULT_MARGIN_EMU)
        };
        s.margins = [
            m(DX_TEXT_LEFT),
            m(DY_TEXT_TOP),
            m(DX_TEXT_RIGHT),
            m(DY_TEXT_BOTTOM),
        ];
        s.columns = tert.get(&NUM_COLUMNS).copied();
        s.column_gap = tert.get(&COLUMN_SPACING).copied();
    }

    fn fill(&self, v: &HashMap<u16, u32>) -> Option<Fill> {
        match v.get(&FILL_TYPE).copied().unwrap_or(0) {
            0 => {
                let style = v.get(&FIELD_STYLE_BOOL_PROPS);
                let skip = style.is_some_and(|s| s & 0xf0 == 0);
                let color = v.get(&FILL_COLOR)?;
                if skip {
                    return None;
                }
                let opacity = v.get(&FILL_OPACITY).map_or(1.0, |&o| o as f64 / 65535.0);
                Some(Fill::Solid {
                    color: ColorRef::new(*color),
                    opacity,
                })
            }
            4..=7 => {
                let a = v.get(&FILL_COLOR).copied().unwrap_or(0x00ff_ffff);
                let b = v.get(&FILL_BACK_COLOR).copied().unwrap_or(0x00ff_ffff);
                let angle = (v.get(&0x018b).copied().unwrap_or(0) as i32) >> 16;
                Some(Fill::Gradient {
                    stops: vec![
                        (ColorRef::new(a), 0.0),
                        (
                            ColorRef {
                                base: a,
                                modified: b,
                            },
                            100.0,
                        ),
                    ],
                    angle,
                })
            }
            t @ (2 | 3) => {
                let i = v.get(&BG_PXID).and_then(|&px| self.picture(px))?;
                Some(Fill::Image {
                    index: i,
                    tiled: t == 2,
                })
            }
            _ => None,
        }
    }
}

fn line_exists(flags: Option<&u32>, geom: Option<&u32>) -> bool {
    let Some(&f) = flags else { return false };
    !((f & FLAG_USE_LINE != 0) && (f & FLAG_LINE == 0))
        && geom.is_none_or(|&g| (g & FLAG_GEOM_USE_LINE_OK == 0) || (g & FLAG_GEOM_LINE_OK != 0))
}

fn is_placeholder(n: &Node) -> bool {
    matches!(n, Node::Group { children, .. } if children.is_empty())
}

/// Turn a group container's nodes into one group node, taking its seq from
/// the group-leader placeholder.
fn lift_leader(children: Vec<Node>) -> Node {
    let mut seq = None;
    let mut rest = Vec::new();
    for n in children {
        match n {
            Node::Group {
                seq: s,
                ref children,
            } if children.is_empty() => seq = seq.or(s),
            other => rest.push(other),
        }
    }
    Node::Group {
        seq,
        children: rest,
    }
}
