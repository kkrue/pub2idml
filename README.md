# pub2idml

Get your Microsoft Publisher files back.

Microsoft retired Publisher in October 2026. Microsoft 365 no longer opens
`.pub` files, and nothing else opens them well, so years of flyers,
newsletters, labels and signs were stranded. pub2idml converts them to
**IDML**, the open layout format read by Adobe InDesign, Affinity,
DesignCraft, QuarkXPress, Scribus and others.

It comes as a drag-and-drop app and a command-line tool for macOS, Windows
and Linux. Everything runs on your own computer; nothing is uploaded.

## Download

Get the latest version for your computer from the
[Releases page](https://github.com/kkrue/pub2idml/releases): Mac (Apple Silicon or Intel) or Windows.

- **Mac:** unzip and drag `pub2idml.app` to Applications. The app isn't
  notarized by Apple, so the first time, right-click it and choose **Open**.
- **Windows:** unzip and run `pub2idml-gui.exe`. If SmartScreen warns you,
  choose **More info → Run anyway**.
- **Linux:** build it from source (see [Building](#building)); it takes a
  minute with Rust installed and works on any architecture Rust supports.

## Using the app

Drop `.pub` files, or whole folders of them, onto the window. Each one is
converted to an `.idml` file next to the original. You can also choose
an output folder instead, and pick a few options:

- **Replace existing .idml files.** Off by default, so converting a folder
  again never overwrites files you've already opened and edited.
- **Also save pictures as files.** Saves every picture from each
  publication at full resolution, alongside its `.idml`.
- **Font substitutions.** See [Fonts](#fonts).

## Using the command line

```
pub2idml flyer.pub                        # writes flyer.idml
pub2idml "My Documents/Publisher"         # every .pub in a folder, and its subfolders
pub2idml -o converted/ *.pub              # put the results in another folder
pub2idml --images flyer.pub               # also save the pictures as files
pub2idml --font-map "Tekton Pro=Architects Daughter" flyer.pub
pub2idml --dump flyer.pub                 # show what was read, without converting
```

Run `pub2idml --help` for everything.

## What comes across

- Every page at its exact size, with master-page items
- Pictures (JPEG, PNG, TIFF, BMP) at full resolution, embedded in the IDML,
  with Publisher's cropping applied. Pictures pasted into Publisher as
  Windows metafiles are unwrapped to PNG.
- Text frames with their margins, columns and vertical alignment
- Text with fonts, sizes, bold and italic, underline, small and all caps,
  superscript and subscript, colors, alignment, indents, spacing, line
  spacing and tab stops
- Frame positions, sizes, rotation and flips, including rotated groups
- Solid fills (with transparency) and outlines; rectangles, rounded
  rectangles, ovals and lines

## Not yet

- **Publisher 97, 98 and 2000 files.** These use an older format. pub2idml
  says so clearly instead of producing a broken file.
- **Tables.** Skipped, with a warning.
- **Gradient fills** use their first color; **border art** and
  **custom shapes** (stars, arrows and so on) come out as rectangles.
- Pictures that are real vector drawings in **Windows metafiles** are kept
  as metafiles, which some layout apps can't show. You get a warning.

If a file doesn't convert well, please [open an issue](https://github.com/kkrue/pub2idml/issues) with
the output of `pub2idml --dump yourfile.pub`, and attach the file if you
can share it. Real-world files are how this gets better.

## Fonts

IDML stores font *names*, not the fonts themselves, so a converted file
needs the same fonts installed that the original used. Publisher users
often had fonts that came with Office, CorelDRAW or older Adobe software.

- `pub2idml --dump file.pub` lists the fonts a file uses.
- InDesign and DesignCraft also load fonts from a folder named
  `Document Fonts` placed next to the `.idml` file.
- If a font is gone for good, substitute one you have:
  `--font-map "Old Font=New Font"` on the command line, or one
  `Old Font = New Font` per line under **Font substitutions** in the app.

## Building

pub2idml is written entirely in Rust, with no C libraries, so it builds the
same way everywhere. Install Rust from [rustup.rs](https://rustup.rs), then:

```
cargo build --release                  # the command-line tool
cargo build --release --features gui   # also the drag-and-drop app
```

The programs are in `target/release/`. On macOS,
`packaging/macos/make-app.sh` wraps the app in a `.app` bundle.

## Using it as a library

```rust
let bytes = std::fs::read("flyer.pub")?;
let doc = pub2idml::load(&bytes)?;          // pages, shapes, pictures, text
std::fs::write("flyer.idml", pub2idml::idml::write(&doc)?)?;
```

## How it works

A `.pub` file is an OLE compound file (the container format of older Office
files) with three main parts:

| Stream                                       | Holds                                    | Module        |
|----------------------------------------------|------------------------------------------|---------------|
| `Contents`                                   | page size, pages, shapes, color palette  | `contents.rs` |
| `Quill/QuillSub/CONTENTS`                    | text, character and paragraph formatting | `quill.rs`    |
| `Escher/EscherStm`, `Escher/EscherDelayStm`  | shape geometry, fills, pictures          | `escher.rs`   |

The reader is a port of the relevant parts of
[libmspub](https://git.libreoffice.org/libmspub), the library LibreOffice
uses to import Publisher files, and was checked against it. It also handles
things libmspub skips: picture cropping, bitmaps inside metafiles, and
rotated groups.

`idml.rs` writes one IDML spread per page; `batch.rs` handles files and
folders for both programs.

## Testing

```
cargo test
cargo run --release --example robustness -- some/*.pub
```

The robustness example truncates and corrupts every part of real files and
checks that pub2idml never crashes or hangs on damaged input.

## License

[MPL-2.0](LICENSE), the same license as libmspub, from which the knowledge
of the file format comes. The test file in `tests/fixtures` is from
LibreOffice's test suite (MPL-2.0).
