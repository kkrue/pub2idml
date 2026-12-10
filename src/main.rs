// SPDX-License-Identifier: MPL-2.0
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pub2idml::batch::{self, Options, Outcome};
use pub2idml::model::{Document, Node};

const USAGE: &str = "\
pub2idml - convert Microsoft Publisher (.pub) files to IDML

USAGE:
    pub2idml [OPTIONS] <FILE.pub | FOLDER>...

Each .idml is written next to its .pub unless -o is given. Folders are
searched for .pub files, including subfolders. Existing .idml files are
left alone unless --overwrite is given.

OPTIONS:
    -o, --output <PATH>   Output folder (or output file, for a single input file)
        --overwrite       Replace existing .idml files
        --images          Also save each file's pictures next to its .idml
        --font-map <A=B>  Use font B wherever a file uses font A (repeatable),
                          e.g. --font-map \"Tekton Pro=Architects Daughter\"
        --dump            Print what was decoded instead of converting
    -q, --quiet           Only print problems
    -V, --version         Show the version
    -h, --help            Show this help
";

fn main() -> ExitCode {
    let mut inputs = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut opts = Options::default();
    let (mut dump, mut quiet) = (false, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-V" | "--version" => {
                println!("pub2idml {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "-o" | "--output" => match args.next() {
                Some(o) => output = Some(PathBuf::from(o)),
                None => return usage_error("-o needs a path"),
            },
            "--overwrite" => opts.overwrite = true,
            "--images" => opts.save_pictures = true,
            "--dump" => dump = true,
            "-q" | "--quiet" => quiet = true,
            "--font-map" => match args.next().as_deref().and_then(pub2idml::parse_font_map) {
                Some(pair) => opts.font_map.push(pair),
                None => {
                    return usage_error(
                        "--font-map needs FROM=TO, e.g. \"Tekton Pro=Architects Daughter\"",
                    );
                }
            },
            "--" => inputs.extend(args.by_ref().map(PathBuf::from)),
            s if s.starts_with('-') && s.len() > 1 => {
                return usage_error(&format!("unknown option {s}"));
            }
            _ => inputs.push(PathBuf::from(a)),
        }
    }
    if inputs.is_empty() {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    }

    if dump {
        let mut failed = false;
        for job in batch::plan(&inputs, &opts) {
            match std::fs::read(&job.input)
                .map_err(|e| e.to_string())
                .and_then(|b| pub2idml::load(&b).map_err(|e| e.to_string()))
            {
                Ok(doc) => print_dump(&job.input, &doc),
                Err(e) => {
                    eprintln!("{}: {e}", job.input.display());
                    failed = true;
                }
            }
        }
        return if failed {
            ExitCode::FAILURE
        } else {
            ExitCode::SUCCESS
        };
    }

    // A single input file with -o naming a file (not an existing folder)
    // writes exactly there; otherwise -o is a folder.
    let single_file_output = match &output {
        Some(o)
            if inputs.len() == 1
                && inputs[0].is_file()
                && !o.is_dir()
                && !ends_with_separator(o) =>
        {
            Some(o.clone())
        }
        _ => None,
    };
    if single_file_output.is_none() {
        opts.output_dir = output;
    }
    let mut jobs = batch::plan(&inputs, &opts);
    if let Some(o) = single_file_output {
        jobs[0].output = o;
    }
    if jobs.is_empty() {
        eprintln!("no .pub files found");
        return ExitCode::FAILURE;
    }

    let (mut converted, mut skipped, mut failed) = (0, 0, 0);
    for job in &jobs {
        match batch::run(job, &opts) {
            Outcome::Converted { warnings } => {
                converted += 1;
                for w in warnings {
                    eprintln!("{}: warning: {w}", job.input.display());
                }
                if !quiet {
                    println!("{} -> {}", job.input.display(), job.output.display());
                }
            }
            Outcome::Skipped => {
                skipped += 1;
                if !quiet {
                    println!(
                        "{}: skipped, {} already exists",
                        job.input.display(),
                        job.output.display()
                    );
                }
            }
            Outcome::Failed(e) => {
                failed += 1;
                eprintln!("{}: {e}", job.input.display());
            }
        }
    }
    if !quiet && jobs.len() > 1 {
        println!("{converted} converted, {skipped} skipped, {failed} failed");
    }
    if skipped > 0 && !quiet {
        println!("(use --overwrite to replace existing .idml files)");
    }
    if failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn usage_error(msg: &str) -> ExitCode {
    eprintln!("{msg}\n\n{USAGE}");
    ExitCode::from(2)
}

fn ends_with_separator(p: &Path) -> bool {
    p.as_os_str().to_string_lossy().ends_with(['/', '\\'])
}

fn print_dump(input: &Path, doc: &Document) {
    println!("{}", input.display());
    println!("  page {:.4}in x {:.4}in", doc.width_in(), doc.height_in());
    println!(
        "  palette {} colors, {} text colors, fonts {:?}",
        doc.palette.len(),
        doc.text_colors.len(),
        doc.fonts
    );
    for (i, img) in doc.images.iter().enumerate() {
        if let Some(img) = img {
            println!(
                "  picture {} {:?} {} bytes",
                i + 1,
                img.kind,
                img.data.len()
            );
        }
    }
    for p in doc.output_pages() {
        let page = &doc.pages[&p];
        println!(
            "  page seq {p:#x} master {:?} bg {:?}",
            page.master, page.background_shape
        );
        for n in &page.nodes {
            print_node(doc, n, 2);
        }
    }
    for w in &doc.warnings {
        println!("  warning: {w}");
    }
}

fn print_node(doc: &Document, n: &Node, depth: usize) {
    let pad = "  ".repeat(depth);
    match n {
        Node::Group { seq, children } => {
            println!("{pad}group {seq:?}");
            for c in children {
                print_node(doc, c, depth + 1);
            }
        }
        Node::Shape(seq) => {
            let Some(s) = doc.shapes.get(seq) else { return };
            let (w, h) = (doc.width_in(), doc.height_in());
            let b = s.bounds.unwrap_or_default();
            let e = pub2idml::model::EMUS_PER_INCH;
            println!(
                "{pad}shape {seq:#x} type {} x={:.4} y={:.4} w={:.4} h={:.4} rot={} img={:?} fill={:?} lines={}",
                s.kind(),
                w / 2.0 + b.xs as f64 / e,
                h / 2.0 + b.ys as f64 / e,
                b.width() as f64 / e,
                b.height() as f64 / e,
                s.rotation,
                s.image,
                s.fill,
                s.lines.len()
            );
            if let Some(t) = s.text_id.and_then(|id| doc.texts.get(&id)) {
                for p in t {
                    let ps = doc.resolve_para(&p.style);
                    print!("{pad}  [{:?}] ", ps.align.unwrap_or_default());
                    for sp in &p.spans {
                        let r = doc.resolve_char(&sp.style, &p.style);
                        print!(
                            "<{} {}pt {}{}{}>{:?} ",
                            r.font.as_deref().unwrap_or("?"),
                            r.size_pt,
                            r.color.hex(),
                            if r.bold { " B" } else { "" },
                            if r.italic { " I" } else { "" },
                            sp.text
                        );
                    }
                    println!();
                }
            }
        }
    }
}
