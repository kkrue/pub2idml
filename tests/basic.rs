// SPDX-License-Identifier: MPL-2.0
use std::io::Read;

use pub2idml::model::{
    CharStyle, ColorRef, Document, Fill, Image, ImageKind, Node, Page, ParaStyle, Paragraph, Rect,
    Rgb, Shape, Span,
};

#[test]
fn color_references() {
    let palette = vec![Rgb(0, 0, 0), Rgb(10, 20, 30)];
    assert_eq!(
        ColorRef::new(0x0030_2010).resolve(&palette),
        Rgb(0x10, 0x20, 0x30)
    );
    assert_eq!(
        ColorRef::new(0x0800_0001).resolve(&palette),
        Rgb(10, 20, 30)
    );
    assert_eq!(ColorRef::new(0x0800_0009).resolve(&palette), Rgb(0, 0, 0)); // out of range
    // 50% tint of pure red toward white
    let tint = ColorRef {
        base: 0x0000_00ff,
        modified: 0x1080_0200,
    };
    let c = tint.resolve(&palette);
    assert_eq!(c.0, 255);
    assert!(c.1 > 120 && c.1 < 135);
}

#[test]
fn rejects_non_publisher_files() {
    use pub2idml::Error;
    assert!(matches!(
        pub2idml::load(b"hello"),
        Err(Error::NotPublisher(_))
    ));
    // An OLE signature followed by garbage
    let mut junk = vec![0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
    junk.extend((0..4096u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8));
    assert!(matches!(pub2idml::load(&junk), Err(Error::NotPublisher(_))));
    let old = std::fs::read("tests/fixtures/publisher2000.pub").unwrap();
    assert_eq!(pub2idml::load(&old).unwrap_err(), Error::UnsupportedVersion);
}

/// A one-page document with a rotated picture and a text box.
fn sample() -> Document {
    let mut d = Document {
        width_emu: Some(2_800_000),
        height_emu: Some(1_676_400),
        palette: vec![Rgb(0, 0, 0)],
        fonts: vec!["Times New Roman".into()],
        ..Default::default()
    };
    // 1x1 PNG
    let png = vec![
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0,
        0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89,
    ];
    d.images.push(Some(Image {
        kind: ImageKind::Png,
        data: png,
    }));
    d.shapes.insert(
        1,
        Shape {
            bounds: Some(Rect::new(-500_000, -800_000, 500_000, 800_000)),
            rotation: 270.0,
            image: Some(1),
            crop: [0.0, 0.25, 0.0, 0.0],
            ..Default::default()
        },
    );
    d.shapes.insert(
        2,
        Shape {
            bounds: Some(Rect::new(-1_000_000, -400_000, 1_000_000, 400_000)),
            text_id: Some(7),
            fill: Some(Fill::Solid {
                color: ColorRef::new(0x00ff_ffff),
                opacity: 1.0,
            }),
            ..Default::default()
        },
    );
    d.texts.insert(
        7,
        vec![
            Paragraph {
                spans: vec![Span {
                    text: "Fish & <chips>\r".into(),
                    style: CharStyle {
                        bold: true,
                        ..Default::default()
                    },
                }],
                style: ParaStyle::default(),
            },
            Paragraph {
                spans: vec![Span {
                    text: "line\u{b}break".into(),
                    style: CharStyle::default(),
                }],
                style: ParaStyle::default(),
            },
        ],
    );
    d.pages.insert(
        0x10a,
        Page {
            nodes: vec![Node::Shape(1), Node::Shape(2)],
            ..Default::default()
        },
    );
    d
}

fn package(d: &Document) -> zip::ZipArchive<std::io::Cursor<Vec<u8>>> {
    let bytes = pub2idml::idml::write(d).unwrap();
    zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap()
}

fn names(z: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>) -> Vec<String> {
    (0..z.len())
        .map(|i| z.by_index(i).unwrap().name().unwrap().to_string())
        .collect()
}

fn part(z: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>, name: &str) -> String {
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

#[test]
fn idml_package_layout() {
    let mut z = package(&sample());
    // mimetype must be first and stored
    let first = z.by_index(0).unwrap();
    assert_eq!(first.name().unwrap(), "mimetype");
    assert_eq!(first.compression(), zip::CompressionMethod::Stored);
    drop(first);
    assert_eq!(
        part(&mut z, "mimetype"),
        "application/vnd.adobe.indesign-idml-package"
    );
    let names = names(&mut z);
    for n in [
        "designmap.xml",
        "Resources/Graphic.xml",
        "Resources/Styles.xml",
        "Resources/Preferences.xml",
    ] {
        assert!(names.iter().any(|x| x == n), "missing {n}");
    }
    assert_eq!(
        names.iter().filter(|n| n.starts_with("Spreads/")).count(),
        1
    );
    assert_eq!(
        names.iter().filter(|n| n.starts_with("Stories/")).count(),
        1
    );
}

#[test]
fn idml_geometry_and_text() {
    let mut z = package(&sample());
    let spread_name = names(&mut z)
        .into_iter()
        .find(|n| n.starts_with("Spreads/"))
        .unwrap();
    let spread = part(&mut z, &spread_name);
    // 270 degrees clockwise: a=cos=0, b=sin=-1, c=-sin=1, d=0; centred on the page.
    assert!(
        spread.contains("ItemTransform=\"0 -1 1 0 110.2362 0\""),
        "{spread}"
    );
    // Picture scaled so the uncropped 75% fills the frame height.
    assert!(spread.contains("<Image "));
    assert!(spread.contains("<TextFrame "));
    let story_name = names(&mut z)
        .into_iter()
        .find(|n| n.starts_with("Stories/"))
        .unwrap();
    let story = part(&mut z, &story_name);
    assert!(story.contains("<Content>Fish &amp; &lt;chips&gt;</Content><Br/>"));
    assert!(story.contains("FontStyle=\"Bold\""));
    assert!(story.contains("line\u{2028}break"));
    assert!(story.contains("<AppliedFont type=\"string\">Times New Roman</AppliedFont>"));
}

#[test]
fn font_map_replaces_names() {
    let mut d = sample();
    pub2idml::remap_fonts(
        &mut d,
        &[("times new roman".into(), "Thames-Regular".into())],
    );
    let mut z = package(&d);
    let story_name = names(&mut z)
        .into_iter()
        .find(|n| n.starts_with("Stories/"))
        .unwrap();
    let story = part(&mut z, &story_name);
    assert!(story.contains("<AppliedFont type=\"string\">Thames-Regular</AppliedFont>"));
    assert!(!story.contains("Times New Roman"));
}

#[test]
fn transparency_and_tabs() {
    let mut d = sample();
    if let Some(Shape { fill, .. }) = d.shapes.get_mut(&2) {
        *fill = Some(Fill::Solid {
            color: ColorRef::new(0x0000_ff00),
            opacity: 0.5,
        });
    }
    d.texts.get_mut(&7).unwrap()[0].style.tabs = vec![914_400]; // 1 inch
    let mut z = package(&d);
    let n = names(&mut z);
    let spread = part(
        &mut z,
        n.iter().find(|n| n.starts_with("Spreads/")).unwrap(),
    );
    assert!(spread.contains(
        "<FillTransparencySetting><BlendingSetting BlendMode=\"Normal\" Opacity=\"50\"/>"
    ));
    assert!(!spread.contains("FillTint"));
    let story = part(
        &mut z,
        n.iter().find(|n| n.starts_with("Stories/")).unwrap(),
    );
    assert!(story.contains("<Position type=\"unit\">72</Position>"));
}
