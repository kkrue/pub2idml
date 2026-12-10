// SPDX-License-Identifier: MPL-2.0
//! Read Microsoft Publisher (`.pub`) files and write IDML, the open layout
//! format read by InDesign, Affinity, DesignCraft, Scribus and others.
//!
//! ```no_run
//! let bytes = std::fs::read("flyer.pub")?;
//! let doc = pub2idml::load(&bytes)?;
//! std::fs::write("flyer.idml", pub2idml::idml::write(&doc)?)?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`load`] decodes a file into a [`model::Document`]: pages, shapes,
//! pictures and text with their formatting. [`idml::write`] turns that into
//! an IDML package. The document can be inspected or adjusted in between,
//! for example with [`remap_fonts`].
//!
//! The reader is a Rust port of the relevant parts of
//! [libmspub](https://git.libreoffice.org/libmspub) (MPL-2.0), the library
//! LibreOffice uses to import Publisher files. It handles Publisher 2002 and
//! later (the formats used by Publisher 2002 through 2021 and Microsoft 365).

pub mod batch;
mod block;
mod contents;
mod escher;
pub mod idml;
pub mod model;
mod quill;
mod reader;

use std::fmt;
use std::io::{Read, Seek};

use model::{Document, Node};

/// Why a file could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Not an OLE compound file, so not a Publisher file at all.
    NotPublisher(String),
    /// A Publisher 97, 98 or 2000 file. These use an older layout that is
    /// not supported yet.
    UnsupportedVersion,
    /// A Publisher file that is missing a required part or is damaged.
    Damaged(String),
    /// The decoded document cannot be written (for example, it has no pages).
    Write(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotPublisher(why) => write!(f, "not a Publisher file ({why})"),
            Error::UnsupportedVersion => write!(
                f,
                "Publisher 97/98/2000 files are not supported yet; \
                 opening and re-saving the file in Publisher 2002 or later would convert it"
            ),
            Error::Damaged(why) => write!(f, "damaged or incomplete Publisher file: {why}"),
            Error::Write(why) => write!(f, "cannot write IDML: {why}"),
        }
    }
}

impl std::error::Error for Error {}

fn stream<F: Read + Seek>(ole: &mut cfb::CompoundFile<F>, path: &str) -> Option<Vec<u8>> {
    let mut s = ole.open_stream(path).ok()?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Decode a Publisher 2002-or-later file from its bytes.
///
/// Damaged files are read as far as possible; problems that do not stop the
/// conversion are listed in [`Document::warnings`].
pub fn load(bytes: &[u8]) -> Result<Document, Error> {
    let mut ole = cfb::CompoundFile::open(std::io::Cursor::new(bytes))
        .map_err(|e| Error::NotPublisher(e.to_string()))?;
    let mut doc = Document::default();

    let quill = match stream(&mut ole, "/Quill/QuillSub/CONTENTS") {
        Some(q) => q,
        None if stream(&mut ole, "/Contents").is_some() => return Err(Error::UnsupportedVersion),
        None => return Err(Error::NotPublisher("no Publisher text stream".into())),
    };
    quill::parse(&quill, &mut doc);

    let contents = stream(&mut ole, "/Contents")
        .ok_or_else(|| Error::Damaged("missing Contents stream".into()))?;
    contents::parse(&contents, &mut doc).map_err(Error::Damaged)?;

    if let Some(delay) = stream(&mut ole, "/Escher/EscherDelayStm") {
        escher::parse_pictures(&delay, &mut doc);
    }
    let esc = stream(&mut ole, "/Escher/EscherStm")
        .ok_or_else(|| Error::Damaged("missing Escher stream".into()))?;
    escher::parse_shapes(&esc, &mut doc);

    assign_to_pages(&mut doc);
    Ok(doc)
}

/// Replace font names, e.g. a missing font with an installed stand-in.
///
/// Each pair is (font named in the .pub, font to use instead). Names are
/// compared case-insensitively.
pub fn remap_fonts(doc: &mut Document, map: &[(String, String)]) {
    for f in doc.fonts.iter_mut() {
        if let Some((_, to)) = map.iter().find(|(from, _)| from.eq_ignore_ascii_case(f)) {
            *f = to.clone();
        }
    }
}

/// Parse `FROM=TO` into a font-map pair.
pub fn parse_font_map(s: &str) -> Option<(String, String)> {
    let (a, b) = s.split_once('=')?;
    let (a, b) = (a.trim(), b.trim());
    (!a.is_empty() && !b.is_empty()).then(|| (a.to_string(), b.to_string()))
}

/// Put each top-level shape or group on the page that lists it.
fn assign_to_pages(doc: &mut Document) {
    let nodes = std::mem::take(&mut doc.top_level);
    for n in nodes {
        let seq = match &n {
            Node::Shape(s) => Some(*s),
            Node::Group { seq, .. } => *seq,
        };
        let page = seq.and_then(|s| doc.shapes.get(&s)).and_then(|s| s.page);
        match page.and_then(|p| doc.pages.get_mut(&p)) {
            Some(p) => p.nodes.push(n),
            None => doc.top_level.push(n),
        }
    }
}
