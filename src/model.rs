// SPDX-License-Identifier: MPL-2.0
//! The decoded publication: pages, shapes, pictures, text and styles.
//! Plays the role of libmspub's `MSPUBCollector`, minus the drawing.

use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const EMUS_PER_INCH: f64 = 914_400.0;
pub const DEFAULT_MARGIN_EMU: u32 = 36_576;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0, self.1, self.2)
    }
}

/// A color as stored in the file: either direct RGB, a palette index, or a
/// tint/shade of another color. Resolved against the palette at output time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorRef {
    pub base: u32,
    pub modified: u32,
}

impl ColorRef {
    pub fn new(c: u32) -> Self {
        ColorRef {
            base: c,
            modified: c,
        }
    }

    fn real(c: u32, palette: &[Rgb]) -> Rgb {
        if (c >> 24) & 0xff == 0x08 {
            return palette
                .get((c & 0xff_ffff) as usize)
                .copied()
                .unwrap_or_default();
        }
        Rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8)
    }

    pub fn resolve(&self, palette: &[Rgb]) -> Rgb {
        const CHANGE_INTENSITY: u32 = 0x10;
        if (self.modified >> 24) & 0xff == CHANGE_INTENSITY {
            let c = Self::real(self.base, palette);
            let base = (self.modified >> 8) & 0xff;
            let k = ((self.modified >> 16) & 0xff) as f64 / 255.0;
            let f = |v: u8| -> u8 {
                match base {
                    1 => (v as f64 * k) as u8,                              // toward black
                    2 => (v as f64 + (255.0 - v as f64) * (1.0 - k)) as u8, // toward white
                    _ => 0,
                }
            };
            return Rgb(f(c.0), f(c.1), f(c.2));
        }
        Self::real(self.modified, palette)
    }
}

/// Shape bounds in EMUs, relative to the page centre (Publisher's convention).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub xs: i64,
    pub ys: i64,
    pub xe: i64,
    pub ye: i64,
}

impl Rect {
    pub fn new(xs: i64, ys: i64, xe: i64, ye: i64) -> Self {
        Rect {
            xs: xs.min(xe),
            ys: ys.min(ye),
            xe: xs.max(xe),
            ye: ys.max(ye),
        }
    }
    pub fn width(&self) -> i64 {
        self.xe - self.xs
    }
    pub fn height(&self) -> i64 {
        self.ye - self.ys
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    JpegCmyk,
    Wmf,
    Emf,
    Dib,
    Tiff,
    Pict,
}

impl ImageKind {
    pub fn extension(self) -> &'static str {
        match self {
            ImageKind::Png => "png",
            ImageKind::Jpeg | ImageKind::JpegCmyk => "jpg",
            ImageKind::Wmf => "wmf",
            ImageKind::Emf => "emf",
            ImageKind::Dib => "bmp",
            ImageKind::Tiff => "tif",
            ImageKind::Pict => "pict",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Image {
    pub kind: ImageKind,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum Fill {
    Solid {
        color: ColorRef,
        opacity: f64,
    },
    /// Picture stretched over the shape (or tiled, for textures).
    Image {
        index: usize,
        tiled: bool,
    },
    Gradient {
        stops: Vec<(ColorRef, f64)>,
        angle: i32,
    },
}

#[derive(Debug, Clone)]
pub struct Line {
    pub color: ColorRef,
    pub width_emu: u32,
    pub exists: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Debug, Clone, Default)]
pub struct Shape {
    pub escher_type: Option<u32>,
    pub crop_type: Option<u32>,
    pub page: Option<u32>,
    pub bounds: Option<Rect>,
    /// Clockwise degrees.
    pub rotation: f64,
    pub flip_h: bool,
    pub flip_v: bool,
    pub image: Option<usize>,
    /// Picture crop as fractions of the picture: top, bottom, left, right.
    pub crop: [f64; 4],
    pub fill: Option<Fill>,
    pub lines: Vec<Line>,
    pub text_id: Option<u32>,
    pub margins: [u32; 4], // left, top, right, bottom (EMU)
    pub valign: VAlign,
    pub columns: Option<u32>,
    pub column_gap: Option<u32>,
}

impl Shape {
    pub fn kind(&self) -> u32 {
        self.crop_type.or(self.escher_type).unwrap_or(1)
    }
}

/// A shape or a group of shapes, in drawing order.
#[derive(Debug, Clone)]
pub enum Node {
    Shape(u32),
    Group {
        seq: Option<u32>,
        children: Vec<Node>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineSpacing {
    /// Multiple of single spacing.
    Lines(f64),
    Points(f64),
}

#[derive(Debug, Clone, Default)]
pub struct ParaStyle {
    pub align: Option<Align>,
    pub line_spacing: Option<LineSpacing>,
    pub space_before: Option<u32>,
    pub space_after: Option<u32>,
    pub first_indent: Option<i32>,
    pub left_indent: Option<u32>,
    pub right_indent: Option<u32>,
    pub default_char_style: Option<u32>,
    pub bullet: Option<u32>,
    pub tabs: Vec<u32>,
}

#[derive(Debug, Clone, Default)]
pub struct CharStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub small_caps: bool,
    pub all_caps: bool,
    pub superscript: bool,
    pub subscript: bool,
    pub size_pt: Option<f64>,
    pub color_index: Option<usize>,
    pub font_index: Option<usize>,
    pub scale_pct: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Span {
    pub text: String,
    pub style: CharStyle,
}

#[derive(Debug, Clone)]
pub struct Paragraph {
    pub spans: Vec<Span>,
    pub style: ParaStyle,
}

#[derive(Debug, Default)]
pub struct Page {
    pub nodes: Vec<Node>,
    pub background_shape: Option<u32>,
    pub master: Option<u32>,
}

#[derive(Debug, Default)]
pub struct Document {
    pub width_emu: Option<u32>,
    pub height_emu: Option<u32>,
    pub pages: BTreeMap<u32, Page>,
    pub page_order: Vec<u32>,
    pub master_pages: BTreeSet<u32>,
    pub shapes: HashMap<u32, Shape>,
    pub top_level: Vec<Node>,
    pub images: Vec<Option<Image>>,
    pub palette: Vec<Rgb>,
    pub text_colors: Vec<ColorRef>,
    pub fonts: Vec<String>,
    pub default_char_styles: Vec<CharStyle>,
    pub default_para_styles: Vec<ParaStyle>,
    pub texts: HashMap<u32, Vec<Paragraph>>,
    pub creator: Option<String>,
    pub warnings: Vec<String>,
}

impl Document {
    pub fn width_in(&self) -> f64 {
        self.width_emu.unwrap_or(0) as f64 / EMUS_PER_INCH
    }
    pub fn height_in(&self) -> f64 {
        self.height_emu.unwrap_or(0) as f64 / EMUS_PER_INCH
    }

    pub fn shape_mut(&mut self, seq: u32) -> &mut Shape {
        self.shapes.entry(seq).or_insert_with(|| Shape {
            margins: [DEFAULT_MARGIN_EMU; 4],
            ..Default::default()
        })
    }

    pub fn image(&self, index: usize) -> Option<&Image> {
        index
            .checked_sub(1)
            .and_then(|i| self.images.get(i))
            .and_then(|o| o.as_ref())
    }

    /// Pages to output, in reading order, excluding master pages.
    pub fn output_pages(&self) -> Vec<u32> {
        let order: Vec<u32> = if self.page_order.is_empty() {
            self.pages.keys().copied().collect()
        } else {
            self.page_order.clone()
        };
        order
            .into_iter()
            .filter(|p| self.pages.contains_key(p) && !self.master_pages.contains(p))
            .collect()
    }

    pub fn warn(&mut self, msg: impl Into<String>) {
        self.warnings.push(msg.into());
    }

    /// Effective character style, falling back to the paragraph's default
    /// character style the way libmspub's `getCharStyleProps` does.
    pub fn resolve_char(&self, s: &CharStyle, para: &ParaStyle) -> ResolvedChar {
        let def_idx = para.default_char_style.unwrap_or(0) as usize;
        let none = CharStyle::default();
        let d = self.default_char_styles.get(def_idx).unwrap_or(&none);
        let color = s
            .color_index
            .filter(|&i| i < self.text_colors.len())
            .or(d.color_index.filter(|&i| i < self.text_colors.len()))
            .map(|i| self.text_colors[i].resolve(&self.palette))
            .unwrap_or(Rgb(0, 0, 0));
        let font = s
            .font_index
            .filter(|&i| i < self.fonts.len())
            .or(d.font_index.filter(|&i| i < self.fonts.len()))
            .map(|i| self.fonts[i].clone())
            .or_else(|| self.fonts.first().cloned());
        ResolvedChar {
            bold: s.bold ^ d.bold,
            italic: s.italic ^ d.italic,
            underline: s.underline || d.underline,
            small_caps: s.small_caps ^ d.small_caps,
            all_caps: s.all_caps ^ d.all_caps,
            superscript: s.superscript,
            subscript: s.subscript,
            size_pt: s.size_pt.or(d.size_pt).unwrap_or(10.0),
            color,
            font,
            scale_pct: s.scale_pct.or(d.scale_pct),
        }
    }

    /// Effective paragraph style. libmspub indexes the default paragraph
    /// styles by the paragraph's default *character* style index; we keep
    /// that behaviour so our output matches LibreOffice's import.
    pub fn resolve_para(&self, p: &ParaStyle) -> ParaStyle {
        let none = ParaStyle::default();
        let d = p
            .default_char_style
            .and_then(|i| self.default_para_styles.get(i as usize))
            .unwrap_or(&none);
        ParaStyle {
            align: p.align.or(d.align),
            line_spacing: p.line_spacing.or(d.line_spacing),
            space_before: p.space_before.or(d.space_before),
            space_after: p.space_after.or(d.space_after),
            first_indent: p.first_indent.or(d.first_indent),
            left_indent: p.left_indent.or(d.left_indent),
            right_indent: p.right_indent.or(d.right_indent),
            default_char_style: p.default_char_style,
            bullet: p.bullet.or(d.bullet),
            tabs: if p.tabs.is_empty() {
                d.tabs.clone()
            } else {
                p.tabs.clone()
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedChar {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub small_caps: bool,
    pub all_caps: bool,
    pub superscript: bool,
    pub subscript: bool,
    pub size_pt: f64,
    pub color: Rgb,
    pub font: Option<String>,
    pub scale_pct: Option<f64>,
}
