# Changelog

## 0.1.0

First release.

- Reads Publisher 2002 and later (.pub) files: pages, master pages, text
  frames, pictures, shapes, groups, rotation, flips, picture cropping, text
  formatting, tab stops and fill transparency.
- Writes IDML packages with embedded pictures.
- Unwraps bitmaps stored inside Windows metafiles to PNG.
- `pub2idml` command-line tool: converts files and whole folders, skips
  existing results unless `--overwrite`, substitutes fonts with `--font-map`.
- `pub2idml-gui` drag-and-drop app for macOS, Windows and Linux
  (ready-made downloads for macOS and Windows; Linux builds from source).
