// SPDX-License-Identifier: MPL-2.0
//! Converting files and folders: the logic shared by the command-line tool
//! and the drag-and-drop app.

use std::path::{Path, PathBuf};

/// How to convert.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Where to put the results. `None` writes each .idml next to its .pub.
    /// With a folder input, the folder's layout is mirrored inside it.
    pub output_dir: Option<PathBuf>,
    /// Replace existing .idml files instead of skipping them.
    pub overwrite: bool,
    /// Also save each file's pictures next to its .idml.
    pub save_pictures: bool,
    /// Font substitutions: (font in the .pub, font to use instead).
    pub font_map: Vec<(String, String)>,
}

/// One planned conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub input: PathBuf,
    pub output: PathBuf,
}

/// What happened to one file.
#[derive(Debug, Clone)]
pub enum Outcome {
    Converted {
        warnings: Vec<String>,
    },
    /// The output already existed and `overwrite` was off.
    Skipped,
    Failed(String),
}

fn is_pub(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pub"))
}

/// All .pub files under `dir`, sorted. Hidden files and folders are skipped,
/// as are macOS "._" resource-fork files.
pub fn find_pub_files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(t) if t.is_file() && is_pub(&p) => found.push(p),
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// Turn dropped or named paths (files and folders) into conversion jobs.
pub fn plan(inputs: &[PathBuf], opts: &Options) -> Vec<Job> {
    let mut jobs = Vec::new();
    for input in inputs {
        if input.is_dir() {
            let base = input.file_name().map(PathBuf::from).unwrap_or_default();
            for f in find_pub_files(input) {
                let rel = f.strip_prefix(input).unwrap_or(&f);
                let output = match &opts.output_dir {
                    Some(o) => o.join(&base).join(rel).with_extension("idml"),
                    None => f.with_extension("idml"),
                };
                jobs.push(Job { input: f, output });
            }
        } else {
            let output = match &opts.output_dir {
                Some(o) => o.join(input.with_extension("idml").file_name().unwrap_or_default()),
                None => input.with_extension("idml"),
            };
            jobs.push(Job {
                input: input.clone(),
                output,
            });
        }
    }
    jobs.dedup();
    jobs
}

/// Convert one file.
pub fn run(job: &Job, opts: &Options) -> Outcome {
    if job.output.exists() && !opts.overwrite {
        return Outcome::Skipped;
    }
    match convert(job, opts) {
        Ok(warnings) => Outcome::Converted { warnings },
        Err(e) => Outcome::Failed(e),
    }
}

fn convert(job: &Job, opts: &Options) -> Result<Vec<String>, String> {
    let bytes = std::fs::read(&job.input).map_err(|e| e.to_string())?;
    let mut doc = crate::load(&bytes).map_err(|e| e.to_string())?;
    crate::remap_fonts(&mut doc, &opts.font_map);
    let idml = crate::idml::write(&doc).map_err(|e| e.to_string())?;
    if let Some(parent) = job.output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&job.output, idml).map_err(|e| format!("{}: {e}", job.output.display()))?;
    if opts.save_pictures {
        let stem = job.output.file_stem().unwrap_or_default().to_string_lossy();
        for (i, img) in doc.images.iter().enumerate() {
            if let Some(img) = img {
                let p = job.output.with_file_name(format!(
                    "{stem}_picture{}.{}",
                    i + 1,
                    img.kind.extension()
                ));
                std::fs::write(&p, &img.data).map_err(|e| format!("{}: {e}", p.display()))?;
            }
        }
    }
    Ok(doc.warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_files_and_folders() {
        let tmp = std::env::temp_dir().join(format!("pub2idml-plan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("in/sub")).unwrap();
        std::fs::create_dir_all(tmp.join("in/.hidden")).unwrap();
        for f in [
            "in/a.pub",
            "in/sub/b.PUB",
            "in/sub/notes.txt",
            "in/._a.pub",
            "in/.hidden/c.pub",
        ] {
            std::fs::write(tmp.join(f), b"x").unwrap();
        }
        let next_to = plan(&[tmp.join("in")], &Options::default());
        assert_eq!(next_to.len(), 2);
        assert_eq!(next_to[0].output, tmp.join("in/a.idml"));
        assert_eq!(next_to[1].output, tmp.join("in/sub/b.idml"));

        let opts = Options {
            output_dir: Some(tmp.join("out")),
            ..Default::default()
        };
        let mirrored = plan(&[tmp.join("in"), tmp.join("in/a.pub")], &opts);
        assert_eq!(mirrored[1].output, tmp.join("out/in/sub/b.idml"));
        assert_eq!(mirrored[2].output, tmp.join("out/a.idml"));

        // Existing output is skipped unless overwriting.
        std::fs::write(tmp.join("in/a.idml"), b"old").unwrap();
        assert!(matches!(
            run(&next_to[0], &Options::default()),
            Outcome::Skipped
        ));
        assert!(matches!(
            run(
                &next_to[0],
                &Options {
                    overwrite: true,
                    ..Default::default()
                }
            ),
            Outcome::Failed(_) // "x" is not a real .pub
        ));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
