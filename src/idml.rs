// SPDX-License-Identifier: MPL-2.0
//! IDML (InDesign Markup Language) writer.
//!
//! Each Publisher page becomes a one-page spread. Coordinates are points.
//! A spread's origin sits at the left edge of its page, vertically centred,
//! so a page point (x, y) is spread point (x, y - H/2).

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::io::Write as _;

use base64::Engine;
use zip::write::SimpleFileOptions;

use crate::model::{
    Align, Document, EMUS_PER_INCH, Fill, ImageKind, LineSpacing, Node, Paragraph, Rgb, Shape,
    VAlign,
};

const NS: &str = "http://ns.adobe.com/AdobeInDesign/idml/1.0/packaging";
const DOM: &str = "8.0";
const LAYER: &str = "uLayer1";

fn pt(emu: f64) -> f64 {
    emu / EMUS_PER_INCH * 72.0
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => o.push(c),
        }
    }
    o
}

fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn color_name(c: Rgb) -> String {
    format!("Color/R={} G={} B={}", c.0, c.1, c.2)
}

struct Writer<'a> {
    doc: &'a Document,
    next_id: u32,
    colors: BTreeSet<(u8, u8, u8)>,
    fonts: BTreeSet<String>,
    stories: Vec<(String, String)>,
    page_w: f64,
}

impl Writer<'_> {
    fn id(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{:x}", self.next_id)
    }

    fn color(&mut self, c: Rgb) -> String {
        self.colors.insert((c.0, c.1, c.2));
        color_name(c)
    }

    /// Transform for an item whose local origin is its centre.
    fn transform(&self, s: &Shape) -> Option<(String, f64, f64)> {
        let b = s.bounds?;
        let w = pt(b.width() as f64);
        let h = pt(b.height() as f64);
        let cx = self.page_w / 2.0 + pt(b.xs as f64) + w / 2.0;
        let cy = pt(b.ys as f64) + h / 2.0; // page centre is spread y = 0
        let r = s.rotation.to_radians();
        let (sin, cos) = r.sin_cos();
        let fx = if s.flip_h { -1.0 } else { 1.0 };
        let fy = if s.flip_v { -1.0 } else { 1.0 };
        // Clockwise rotation in a y-down space, applied after flips.
        let m = [cos * fx, sin * fx, -sin * fy, cos * fy, cx, cy];
        let t = m.iter().map(|v| num(*v)).collect::<Vec<_>>().join(" ");
        Some((t, w, h))
    }

    /// A group's rotation/flip applies to its contents, about the group's
    /// centre. Children keep their own spread coordinates.
    fn group_transform(&self, g: &Shape) -> String {
        let Some((t, _, _)) = self.transform(g) else {
            return "1 0 0 1 0 0".into();
        };
        let m: Vec<f64> = t.split(' ').map(|v| v.parse().unwrap_or(0.0)).collect();
        let (cx, cy) = (m[4], m[5]);
        let tx = cx - (m[0] * cx + m[2] * cy);
        let ty = cy - (m[1] * cx + m[3] * cy);
        [m[0], m[1], m[2], m[3], tx, ty]
            .iter()
            .map(|v| num(*v))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn path(w: f64, h: f64) -> String {
        let (l, t, r, b) = (-w / 2.0, -h / 2.0, w / 2.0, h / 2.0);
        let mut s = String::from(
            "<Properties><PathGeometry><GeometryPathType PathOpen=\"false\"><PathPointArray>",
        );
        for (x, y) in [(l, t), (l, b), (r, b), (r, t)] {
            let a = format!("{} {}", num(x), num(y));
            let _ = write!(
                s,
                "<PathPointType Anchor=\"{a}\" LeftDirection=\"{a}\" RightDirection=\"{a}\"/>"
            );
        }
        s.push_str("</PathPointArray></GeometryPathType></PathGeometry></Properties>");
        s
    }

    fn fill_attrs(&mut self, s: &Shape) -> String {
        let mut a = String::new();
        match &s.fill {
            Some(Fill::Solid { color, opacity }) => {
                let c = self.color(color.resolve(&self.doc.palette));
                let _ = write!(a, " FillColor=\"{}\"", esc(&c));
                let _ = opacity; // written by fill_transparency()
            }
            Some(Fill::Gradient { stops, .. }) => {
                // Gradients are approximated by their first colour for now.
                if let Some((c, _)) = stops.first() {
                    let c = self.color(c.resolve(&self.doc.palette));
                    let _ = write!(a, " FillColor=\"{}\"", esc(&c));
                }
            }
            _ => a.push_str(" FillColor=\"Swatch/None\""),
        }
        match s.lines.first().filter(|l| l.exists) {
            Some(l) => {
                let c = self.color(l.color.resolve(&self.doc.palette));
                let _ = write!(
                    a,
                    " StrokeColor=\"{}\" StrokeWeight=\"{}\"",
                    esc(&c),
                    num(pt(l.width_emu as f64))
                );
            }
            None => a.push_str(" StrokeColor=\"Swatch/None\" StrokeWeight=\"0\""),
        }
        a
    }

    /// Fill opacity, as a child element of the page item.
    fn fill_transparency(s: &Shape) -> String {
        match s.fill {
            Some(Fill::Solid { opacity, .. }) if opacity < 0.999 => format!(
                "<FillTransparencySetting><BlendingSetting BlendMode=\"Normal\" Opacity=\"{}\"/></FillTransparencySetting>",
                num((opacity * 100.0).clamp(0.0, 100.0))
            ),
            _ => String::new(),
        }
    }

    /// A picture scaled so its uncropped part exactly fills the frame.
    fn image_xml(&mut self, index: usize, w: f64, h: f64, crop: [f64; 4]) -> String {
        let Some(img) = self.doc.image(index) else {
            return String::new();
        };
        let (pw, ph) = image_size(img.kind, &img.data).unwrap_or((w, h));
        let [top, bottom, left, right] = crop;
        let vis_w = (1.0 - left - right).max(0.01);
        let vis_h = (1.0 - top - bottom).max(0.01);
        let (sx, sy) = (w / (pw * vis_w), h / (ph * vis_h));
        let tx = -w / 2.0 - pw * left * sx;
        let ty = -h / 2.0 - ph * top * sy;
        let t = format!("{} 0 0 {} {} {}", num(sx), num(sy), num(tx), num(ty));
        let id = self.id("img");
        let link = self.id("lnk");
        let fmt = match img.kind {
            ImageKind::Jpeg | ImageKind::JpegCmyk => "$ID/JPEG",
            ImageKind::Png => "$ID/Portable Network Graphics (PNG)",
            ImageKind::Tiff => "$ID/TIFF",
            ImageKind::Dib => "$ID/Windows Bitmap",
            ImageKind::Wmf | ImageKind::Emf => "$ID/Windows Metafile",
            ImageKind::Pict => "$ID/PICT",
        };
        let name = format!("picture{index}.{}", img.kind.extension());
        let data = base64::engine::general_purpose::STANDARD.encode(&img.data);
        format!(
            "<Image Self=\"{id}\" ItemTransform=\"{t}\" Visible=\"true\">\
<Properties><Profile type=\"string\">$ID/Embedded</Profile>\
<GraphicBounds Left=\"0\" Top=\"0\" Right=\"{}\" Bottom=\"{}\"/>\
<Contents><![CDATA[{data}]]></Contents></Properties>\
<Link Self=\"{link}\" LinkResourceURI=\"file:{name}\" LinkResourceFormat=\"{fmt}\" StoredState=\"Embedded\" LinkImportStopped=\"false\"/>\
</Image>",
            num(pw),
            num(ph)
        )
    }

    fn shape_xml(&mut self, s: &Shape, out: &mut String) {
        let Some((t, w, h)) = self.transform(s) else {
            return;
        };
        if w <= 0.0 && h <= 0.0 {
            return;
        }
        let id = self.id("u");
        let attrs = self.fill_attrs(s);
        let transparency = Self::fill_transparency(s);
        let picture = s.image.or(match s.fill {
            Some(Fill::Image { index, .. }) => Some(index),
            _ => None,
        });
        let text = s.text_id.and_then(|tid| self.doc.texts.get(&tid)).cloned();
        let kind = s.kind();

        // Picture (or picture fill) first, so any text sits on top of it.
        if let Some(i) = picture {
            let crop = if s.image.is_some() { s.crop } else { [0.0; 4] };
            let img = self.image_xml(i, w, h, crop);
            let _ = write!(
                out,
                "<Rectangle Self=\"{id}\" ContentType=\"GraphicType\" ItemLayer=\"{LAYER}\" ItemTransform=\"{t}\"{attrs}>{}{transparency}{img}</Rectangle>",
                Self::path(w, h)
            );
            if text.is_none() {
                return;
            }
        }
        if let Some(paras) = text {
            let story = self.id("story");
            let body = self.story_xml(&paras);
            self.stories.push((story.clone(), body));
            let m = s.margins.map(|v| num(pt(v as f64)));
            let vj = match s.valign {
                VAlign::Top => "TopAlign",
                VAlign::Middle => "CenterAlign",
                VAlign::Bottom => "BottomAlign",
            };
            let cols = s.columns.unwrap_or(1).max(1);
            let gap = num(pt(s.column_gap.unwrap_or(73_152) as f64));
            let fid = if picture.is_some() { self.id("u") } else { id };
            let (attrs, transparency) = if picture.is_some() {
                (
                    " FillColor=\"Swatch/None\" StrokeColor=\"Swatch/None\" StrokeWeight=\"0\""
                        .to_string(),
                    String::new(),
                )
            } else {
                (attrs, transparency)
            };
            let _ = write!(
                out,
                "<TextFrame Self=\"{fid}\" ParentStory=\"{story}\" PreviousTextFrame=\"n\" NextTextFrame=\"n\" ContentType=\"TextType\" ItemLayer=\"{LAYER}\" ItemTransform=\"{t}\"{attrs}>{}{transparency}\
<TextFramePreference TextColumnCount=\"{cols}\" TextColumnGutter=\"{gap}\" VerticalJustification=\"{vj}\" InsetSpacing=\"{} {} {} {}\"/></TextFrame>",
                Self::path(w, h),
                m[1],
                m[0],
                m[3],
                m[2]
            );
            return;
        }
        let element = match kind {
            3 => "Oval",
            20 => {
                // Straight line: corner to corner of the anchor box.
                let (l, tp, r, b) = (-w / 2.0, -h / 2.0, w / 2.0, h / 2.0);
                let _ = write!(
                    out,
                    "<GraphicLine Self=\"{id}\" ItemLayer=\"{LAYER}\" ItemTransform=\"{t}\"{attrs}><Properties><PathGeometry><GeometryPathType PathOpen=\"true\"><PathPointArray>\
<PathPointType Anchor=\"{0} {1}\" LeftDirection=\"{0} {1}\" RightDirection=\"{0} {1}\"/>\
<PathPointType Anchor=\"{2} {3}\" LeftDirection=\"{2} {3}\" RightDirection=\"{2} {3}\"/>\
</PathPointArray></GeometryPathType></PathGeometry></Properties></GraphicLine>",
                    num(l),
                    num(tp),
                    num(r),
                    num(b)
                );
                return;
            }
            _ => "Rectangle",
        };
        let corner = if kind == 2 {
            format!(
                " CornerOption=\"RoundedCorner\" CornerRadius=\"{}\"",
                num(w.min(h) * 3600.0 / 21600.0)
            )
        } else {
            String::new()
        };
        let _ = write!(
            out,
            "<{element} Self=\"{id}\" ContentType=\"Unassigned\" ItemLayer=\"{LAYER}\" ItemTransform=\"{t}\"{attrs}{corner}>{}{transparency}</{element}>",
            Self::path(w, h)
        );
    }

    fn node_xml(&mut self, n: &Node, out: &mut String) {
        match n {
            Node::Shape(seq) => {
                if let Some(s) = self.doc.shapes.get(seq) {
                    self.shape_xml(s, out);
                }
            }
            Node::Group { seq, children } => {
                let id = self.id("u");
                let t = seq
                    .and_then(|s| self.doc.shapes.get(&s))
                    .map(|g| self.group_transform(g))
                    .unwrap_or_else(|| "1 0 0 1 0 0".into());
                let _ = write!(
                    out,
                    "<Group Self=\"{id}\" ItemLayer=\"{LAYER}\" ItemTransform=\"{t}\">"
                );
                for c in children {
                    self.node_xml(c, out);
                }
                out.push_str("</Group>");
            }
        }
    }

    fn background_xml(&mut self, page: u32, out: &mut String) {
        let Some(bg) = self.doc.pages.get(&page).and_then(|p| p.background_shape) else {
            return;
        };
        let Some(mut s) = self.doc.shapes.get(&bg).cloned() else {
            return;
        };
        if s.fill.is_none() && s.image.is_none() {
            return;
        }
        let (w, h) = (
            self.doc.width_emu.unwrap_or(0) as i64,
            self.doc.height_emu.unwrap_or(0) as i64,
        );
        s.bounds = Some(crate::model::Rect::new(-w / 2, -h / 2, w / 2, h / 2));
        s.rotation = 0.0;
        s.lines.clear();
        s.text_id = None;
        self.shape_xml(&s, out);
    }

    fn story_xml(&mut self, paras: &[Paragraph]) -> String {
        let mut s = String::new();
        let count = paras.len();
        for (pi, p) in paras.iter().enumerate() {
            let ps = self.doc.resolve_para(&p.style);
            let just = match ps.align.unwrap_or_default() {
                Align::Left => "LeftAlign",
                Align::Center => "CenterAlign",
                Align::Right => "RightAlign",
                Align::Justify => "LeftJustified",
            };
            let mut pa = format!(" Justification=\"{just}\"");
            let e = |v: Option<u32>| v.map(|x| num(pt(x as f64)));
            if let Some(v) = e(ps.space_before) {
                let _ = write!(pa, " SpaceBefore=\"{v}\"");
            }
            if let Some(v) = e(ps.space_after) {
                let _ = write!(pa, " SpaceAfter=\"{v}\"");
            }
            if let Some(v) = e(ps.left_indent) {
                let _ = write!(pa, " LeftIndent=\"{v}\"");
            }
            if let Some(v) = e(ps.right_indent) {
                let _ = write!(pa, " RightIndent=\"{v}\"");
            }
            if let Some(v) = ps.first_indent {
                let _ = write!(pa, " FirstLineIndent=\"{}\"", num(pt(v as f64)));
            }
            if ps.bullet.is_some() {
                pa.push_str(" BulletsAndNumberingListType=\"BulletList\"");
            }
            let _ = write!(
                s,
                "<ParagraphStyleRange AppliedParagraphStyle=\"ParagraphStyle/$ID/NormalParagraphStyle\"{pa}>"
            );
            let mut props = String::new();
            if !ps.tabs.is_empty() {
                props.push_str("<TabList type=\"list\">");
                for t in &ps.tabs {
                    let _ = write!(
                        props,
                        "<ListItem type=\"record\"><Alignment type=\"enumeration\">LeftAlign</Alignment>\
<AlignmentCharacter type=\"string\">.</AlignmentCharacter><Leader type=\"string\"></Leader>\
<Position type=\"unit\">{}</Position></ListItem>",
                        num(pt(*t as f64))
                    );
                }
                props.push_str("</TabList>");
            }
            if let Some(b) = ps
                .bullet
                .filter(|&b| char::from_u32(b).is_some_and(|c| !c.is_control()))
            {
                let _ = write!(
                    props,
                    "<BulletChar BulletCharacterType=\"UnicodeOnly\" BulletCharacterValue=\"{b}\"/>"
                );
            }
            if !props.is_empty() {
                let _ = write!(s, "<Properties>{props}</Properties>");
            }
            let last_span = p.spans.len().saturating_sub(1);
            for (si, span) in p.spans.iter().enumerate() {
                let r = self.doc.resolve_char(&span.style, &p.style);
                let style = match (r.bold, r.italic) {
                    (true, true) => "Bold Italic",
                    (true, false) => "Bold",
                    (false, true) => "Italic",
                    _ => "Regular",
                };
                let fill = self.color(r.color);
                let mut ca = format!(
                    " PointSize=\"{}\" FontStyle=\"{style}\" FillColor=\"{}\"",
                    num(r.size_pt),
                    esc(&fill)
                );
                if r.underline {
                    ca.push_str(" Underline=\"true\"");
                }
                if r.small_caps {
                    ca.push_str(" Capitalization=\"SmallCaps\"");
                } else if r.all_caps {
                    ca.push_str(" Capitalization=\"AllCaps\"");
                }
                if r.superscript {
                    ca.push_str(" Position=\"Superscript\"");
                } else if r.subscript {
                    ca.push_str(" Position=\"Subscript\"");
                }
                if let Some(sc) = r.scale_pct {
                    let _ = write!(ca, " HorizontalScale=\"{}\"", num(sc));
                }
                let leading = match ps.line_spacing {
                    Some(LineSpacing::Points(v)) => Some(v),
                    Some(LineSpacing::Lines(m)) if (m - 1.0).abs() > 1e-6 => {
                        Some(m * r.size_pt * 1.2)
                    }
                    _ => None,
                };
                let _ = write!(
                    s,
                    "<CharacterStyleRange AppliedCharacterStyle=\"CharacterStyle/$ID/[No character style]\"{ca}><Properties>"
                );
                if let Some(f) = &r.font {
                    self.fonts.insert(f.clone());
                    let _ = write!(s, "<AppliedFont type=\"string\">{}</AppliedFont>", esc(f));
                }
                if let Some(l) = leading {
                    let _ = write!(s, "<Leading type=\"unit\">{}</Leading>", num(l));
                }
                s.push_str("</Properties>");
                let text = clean_text(&span.text);
                if !text.is_empty() {
                    let _ = write!(s, "<Content>{}</Content>", esc(&text));
                }
                if si == last_span && pi + 1 < count {
                    s.push_str("<Br/>");
                }
                s.push_str("</CharacterStyleRange>");
            }
            s.push_str("</ParagraphStyleRange>");
        }
        s
    }
}

/// Paragraph ends become `<Br/>`; line breaks become U+2028.
fn clean_text(t: &str) -> String {
    t.chars()
        .filter_map(|c| match c {
            '\r' => None,
            '\u{0b}' => Some('\u{2028}'),
            '\t' => Some('\t'),
            c if (c as u32) < 0x20 => None,
            c => Some(c),
        })
        .collect()
}

/// Natural size of a picture in points (pixels at its stated DPI, or 72).
fn image_size(kind: ImageKind, d: &[u8]) -> Option<(f64, f64)> {
    match kind {
        ImageKind::Png => {
            if d.len() < 24 || &d[1..4] != b"PNG" {
                return None;
            }
            let w = u32::from_be_bytes(d[16..20].try_into().ok()?) as f64;
            let h = u32::from_be_bytes(d[20..24].try_into().ok()?) as f64;
            let dpi = png_dpi(d).unwrap_or(72.0);
            Some((w * 72.0 / dpi, h * 72.0 / dpi))
        }
        ImageKind::Jpeg | ImageKind::JpegCmyk => {
            let (w, h, dpi) = jpeg_info(d)?;
            let dpi = dpi.unwrap_or(72.0);
            Some((w * 72.0 / dpi, h * 72.0 / dpi))
        }
        _ => None,
    }
}

fn png_dpi(d: &[u8]) -> Option<f64> {
    let mut i = 8;
    while i + 12 <= d.len() {
        let len = u32::from_be_bytes(d[i..i + 4].try_into().ok()?) as usize;
        let kind = &d[i + 4..i + 8];
        if kind == b"pHYs" && len >= 9 && i + 17 <= d.len() {
            let ppm = u32::from_be_bytes(d[i + 8..i + 12].try_into().ok()?) as f64;
            if d[i + 16] == 1 && ppm > 0.0 {
                return Some(ppm * 0.0254);
            }
            return None;
        }
        if kind == b"IDAT" {
            return None;
        }
        i += 12 + len;
    }
    None
}

fn jpeg_info(d: &[u8]) -> Option<(f64, f64, Option<f64>)> {
    if d.len() < 4 || d[0] != 0xff || d[1] != 0xd8 {
        return None;
    }
    let mut dpi = None;
    let mut i = 2;
    while i + 4 <= d.len() {
        if d[i] != 0xff {
            i += 1;
            continue;
        }
        let m = d[i + 1];
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        if m == 0xe0 && i + 16 <= d.len() && &d[i + 4..i + 9] == b"JFIF\0" {
            let unit = d[i + 11];
            let x = u16::from_be_bytes([d[i + 12], d[i + 13]]) as f64;
            if x > 1.0 {
                dpi = match unit {
                    1 => Some(x),
                    2 => Some(x * 2.54),
                    _ => None,
                };
            }
        }
        if matches!(m, 0xc0..=0xcf) && !matches!(m, 0xc4 | 0xc8 | 0xcc) && i + 9 <= d.len() {
            let h = u16::from_be_bytes([d[i + 5], d[i + 6]]) as f64;
            let w = u16::from_be_bytes([d[i + 7], d[i + 8]]) as f64;
            return Some((w, h, dpi));
        }
        i += 2 + len;
    }
    None
}

fn wrap(root: &str, body: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<idPkg:{root} xmlns:idPkg=\"{NS}\" DOMVersion=\"{DOM}\">{body}</idPkg:{root}>"
    )
}

/// Build the IDML package for a decoded document.
pub fn write(doc: &Document) -> Result<Vec<u8>, crate::Error> {
    write_inner(doc).map_err(crate::Error::Write)
}

fn write_inner(doc: &Document) -> Result<Vec<u8>, String> {
    let page_w = pt(doc.width_emu.ok_or("document has no page size")? as f64);
    let page_h = pt(doc.height_emu.ok_or("document has no page size")? as f64);
    let mut w = Writer {
        doc,
        next_id: 0x100,
        colors: BTreeSet::new(),
        fonts: BTreeSet::new(),
        stories: Vec::new(),
        page_w,
    };
    w.colors.insert((0, 0, 0));

    let mut spreads = Vec::new();
    for (n, page) in doc.output_pages().into_iter().enumerate() {
        let sid = w.id("sp");
        let pid = w.id("pg");
        let mut items = String::new();
        let master = doc.pages[&page]
            .master
            .filter(|m| doc.pages.contains_key(m) && doc.master_pages.contains(m));
        if let Some(m) = master {
            w.background_xml(m, &mut items);
        }
        w.background_xml(page, &mut items);
        let mut nodes = Vec::new();
        if let Some(m) = master {
            nodes.extend(doc.pages[&m].nodes.iter().cloned());
        }
        nodes.extend(doc.pages[&page].nodes.iter().cloned());
        for node in &nodes {
            w.node_xml(node, &mut items);
        }
        let body = format!(
            "<Spread Self=\"{sid}\" PageCount=\"1\" BindingLocation=\"0\" AllowPageShuffle=\"true\" ShowMasterItems=\"true\" ItemTransform=\"1 0 0 1 0 0\">\
<Page Self=\"{pid}\" Name=\"{}\" AppliedMaster=\"n\" GeometricBounds=\"0 0 {} {}\" ItemTransform=\"1 0 0 1 0 {}\"/>{items}</Spread>",
            n + 1,
            num(page_h),
            num(page_w),
            num(-page_h / 2.0)
        );
        spreads.push((sid, wrap("Spread", &body)));
    }
    if spreads.is_empty() {
        return Err("no pages found".into());
    }

    // Resources
    let mut graphic = String::from(
        "<Color Self=\"Color/Black\" Model=\"Process\" Space=\"CMYK\" ColorValue=\"0 0 0 100\" Name=\"Black\"/>\
<Color Self=\"Color/Paper\" Model=\"Process\" Space=\"CMYK\" ColorValue=\"0 0 0 0\" Name=\"Paper\"/>\
<Color Self=\"Color/Registration\" Model=\"Registration\" Space=\"CMYK\" ColorValue=\"100 100 100 100\" Name=\"Registration\"/>\
<Swatch Self=\"Swatch/None\" Name=\"None\"/>",
    );
    for &(r, g, b) in &w.colors {
        let name = format!("R={r} G={g} B={b}");
        let _ = write!(
            graphic,
            "<Color Self=\"Color/{name}\" Model=\"Process\" Space=\"RGB\" ColorValue=\"{r} {g} {b}\" Name=\"{name}\"/>"
        );
    }
    let mut fonts = String::new();
    for (i, f) in w.fonts.iter().enumerate() {
        let _ = write!(
            fonts,
            "<FontFamily Self=\"di{i:x}\" Name=\"{0}\"><Font Self=\"di{i:x}Font\" FontFamily=\"{0}\" Name=\"{0}\" PostScriptName=\"{0}\" FontStyleName=\"Regular\"/></FontFamily>",
            esc(f)
        );
    }
    let styles = "<RootCharacterStyleGroup Self=\"rcsg\"><CharacterStyle Self=\"CharacterStyle/$ID/[No character style]\" Name=\"$ID/[No character style]\"/></RootCharacterStyleGroup>\
<RootParagraphStyleGroup Self=\"rpsg\"><ParagraphStyle Self=\"ParagraphStyle/$ID/[No paragraph style]\" Name=\"$ID/[No paragraph style]\"/>\
<ParagraphStyle Self=\"ParagraphStyle/$ID/NormalParagraphStyle\" Name=\"$ID/NormalParagraphStyle\"><Properties><BasedOn type=\"string\">$ID/[No paragraph style]</BasedOn></Properties></ParagraphStyle></RootParagraphStyleGroup>\
<RootObjectStyleGroup Self=\"rosg\"><ObjectStyle Self=\"ObjectStyle/$ID/[None]\" Name=\"$ID/[None]\"/>\
<ObjectStyle Self=\"ObjectStyle/$ID/[Normal Graphics Frame]\" Name=\"$ID/[Normal Graphics Frame]\"/>\
<ObjectStyle Self=\"ObjectStyle/$ID/[Normal Text Frame]\" Name=\"$ID/[Normal Text Frame]\"/></RootObjectStyleGroup>";
    let prefs = format!(
        "<DocumentPreference PageHeight=\"{}\" PageWidth=\"{}\" PagesPerDocument=\"{}\" FacingPages=\"false\" DocumentBleedTopOffset=\"0\" DocumentBleedBottomOffset=\"0\" DocumentBleedInsideOrLeftOffset=\"0\" DocumentBleedOutsideOrRightOffset=\"0\"/>\
<ViewPreference HorizontalMeasurementUnits=\"Inches\" VerticalMeasurementUnits=\"Inches\"/>",
        num(page_h),
        num(page_w),
        spreads.len()
    );

    let mut design = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<?aid style=\"50\" type=\"document\" readerVersion=\"6.0\" featureSet=\"257\" product=\"8.0(370)\" ?>\n\
<Document xmlns:idPkg=\"{NS}\" DOMVersion=\"{DOM}\" Self=\"d\" StoryList=\"{}\" ZeroPoint=\"0 0\" ActiveLayer=\"{LAYER}\">\
<idPkg:Graphic src=\"Resources/Graphic.xml\"/><idPkg:Fonts src=\"Resources/Fonts.xml\"/>\
<idPkg:Styles src=\"Resources/Styles.xml\"/><idPkg:Preferences src=\"Resources/Preferences.xml\"/>\
<Layer Self=\"{LAYER}\" Name=\"Layer 1\" Visible=\"true\" Locked=\"false\" Printable=\"true\"/>",
        w.stories
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    );
    for (id, _) in &spreads {
        let _ = write!(design, "<idPkg:Spread src=\"Spreads/Spread_{id}.xml\"/>");
    }
    design.push_str("<idPkg:BackingStory src=\"XML/BackingStory.xml\"/>");
    for (id, _) in &w.stories {
        let _ = write!(design, "<idPkg:Story src=\"Stories/Story_{id}.xml\"/>");
    }
    design.push_str("</Document>");

    let mut buf = Vec::new();
    {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let stored =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let deflated =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut add = |name: &str, data: &str, opts: SimpleFileOptions| -> Result<(), String> {
            z.start_file(name, opts).map_err(|e| e.to_string())?;
            z.write_all(data.as_bytes()).map_err(|e| e.to_string())
        };
        add(
            "mimetype",
            "application/vnd.adobe.indesign-idml-package",
            stored,
        )?;
        add(
            "META-INF/container.xml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\"><rootfiles><rootfile full-path=\"designmap.xml\" media-type=\"text/xml\"/></rootfiles></container>",
            deflated,
        )?;
        add("designmap.xml", &design, deflated)?;
        add(
            "Resources/Graphic.xml",
            &wrap("Graphic", &graphic),
            deflated,
        )?;
        add("Resources/Fonts.xml", &wrap("Fonts", &fonts), deflated)?;
        add("Resources/Styles.xml", &wrap("Styles", styles), deflated)?;
        add(
            "Resources/Preferences.xml",
            &wrap("Preferences", &prefs),
            deflated,
        )?;
        add(
            "XML/BackingStory.xml",
            &wrap("BackingStory", "<XmlStory Self=\"bs\"/>"),
            deflated,
        )?;
        for (id, body) in &spreads {
            add(&format!("Spreads/Spread_{id}.xml"), body, deflated)?;
        }
        for (id, body) in &w.stories {
            let story = format!(
                "<Story Self=\"{id}\" AppliedTOCStyle=\"n\" TrackChanges=\"false\" StoryTitle=\"$ID/\">{body}</Story>"
            );
            add(
                &format!("Stories/Story_{id}.xml"),
                &wrap("Story", &story),
                deflated,
            )?;
        }
        z.finish().map_err(|e| e.to_string())?;
    }
    Ok(buf)
}
