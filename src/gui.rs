// SPDX-License-Identifier: MPL-2.0
//! pub2idml's drag-and-drop app: drop Publisher files or folders on the
//! window and they are converted to IDML.

#![cfg_attr(windows, windows_subsystem = "windows")] // no console window on Windows

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use pub2idml::batch::{self, Job, Options, Outcome};

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("pub2idml - Publisher to IDML")
            .with_inner_size([640.0, 560.0])
            .with_min_inner_size([420.0, 380.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    // Files given on the command line (e.g. dropped onto the app's icon on
    // Windows or Linux) are converted as soon as the window opens.
    let pending: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    eframe::run_native(
        "pub2idml",
        options,
        Box::new(|_cc| {
            Ok(Box::new(App {
                pending,
                ..Default::default()
            }))
        }),
    )
}

#[derive(PartialEq)]
enum Destination {
    NextToOriginals,
    Folder,
}

enum Status {
    Waiting,
    Converted(Vec<String>),
    Skipped,
    Failed(String),
}

struct Row {
    job: Job,
    status: Status,
}

struct App {
    destination: Destination,
    folder: Option<PathBuf>,
    overwrite: bool,
    save_pictures: bool,
    font_map_text: String,
    rows: Vec<Row>,
    progress: Option<Receiver<(usize, Outcome)>>,
    message: Option<String>,
    pending: Vec<PathBuf>,
}

impl Default for App {
    fn default() -> Self {
        App {
            destination: Destination::NextToOriginals,
            folder: None,
            overwrite: false,
            save_pictures: false,
            font_map_text: String::new(),
            rows: Vec::new(),
            progress: None,
            message: None,
            pending: Vec::new(),
        }
    }
}

impl App {
    fn busy(&self) -> bool {
        self.progress.is_some()
    }

    fn options(&self) -> Options {
        Options {
            output_dir: match self.destination {
                Destination::Folder => self.folder.clone(),
                Destination::NextToOriginals => None,
            },
            overwrite: self.overwrite,
            save_pictures: self.save_pictures,
            font_map: self
                .font_map_text
                .lines()
                .filter_map(pub2idml::parse_font_map)
                .collect(),
        }
    }

    fn start(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        if self.busy() || paths.is_empty() {
            return;
        }
        if self.destination == Destination::Folder && self.folder.is_none() {
            self.message = Some("Choose an output folder first.".into());
            return;
        }
        let opts = self.options();
        let jobs = batch::plan(&paths, &opts);
        if jobs.is_empty() {
            self.message = Some("No Publisher (.pub) files found in what you dropped.".into());
            return;
        }
        self.message = None;
        self.rows = jobs
            .iter()
            .map(|j| Row {
                job: j.clone(),
                status: Status::Waiting,
            })
            .collect();
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (i, job) in jobs.iter().enumerate() {
                let outcome = batch::run(job, &opts);
                if tx.send((i, outcome)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        self.progress = Some(rx);
    }

    fn poll(&mut self) {
        let Some(rx) = &self.progress else { return };
        loop {
            match rx.try_recv() {
                Ok((i, outcome)) => {
                    if let Some(row) = self.rows.get_mut(i) {
                        row.status = match outcome {
                            Outcome::Converted { warnings } => Status::Converted(warnings),
                            Outcome::Skipped => Status::Skipped,
                            Outcome::Failed(e) => Status::Failed(e),
                        };
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.progress = None;
                    break;
                }
            }
        }
    }

    fn counts(&self) -> (usize, usize, usize, usize) {
        let mut c = (0, 0, 0, 0);
        for r in &self.rows {
            match r.status {
                Status::Converted(_) => c.0 += 1,
                Status::Skipped => c.1 += 1,
                Status::Failed(_) => c.2 += 1,
                Status::Waiting => c.3 += 1,
            }
        }
        c
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        self.poll();
        let mut dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        dropped.append(&mut self.pending);
        if !dropped.is_empty() {
            self.start(dropped, ctx);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());

        egui::Panel::bottom("options").show(ui, |ui| {
            ui.add_space(6.0);
            ui.add_enabled_ui(!self.busy(), |ui| {
                ui.horizontal(|ui| {
                    ui.label("Save .idml files:");
                    ui.radio_value(
                        &mut self.destination,
                        Destination::NextToOriginals,
                        "next to the originals",
                    );
                    ui.radio_value(&mut self.destination, Destination::Folder, "in a folder");
                });
                if self.destination == Destination::Folder {
                    ui.horizontal(|ui| {
                        if ui.button("Choose folder…").clicked()
                            && let Some(f) = rfd::FileDialog::new().pick_folder()
                        {
                            self.folder = Some(f);
                        }
                        match &self.folder {
                            Some(f) => ui.label(f.display().to_string()),
                            None => ui.weak("no folder chosen"),
                        };
                    });
                }
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.overwrite, "Replace existing .idml files");
                    ui.checkbox(&mut self.save_pictures, "Also save pictures as files");
                });
                ui.collapsing("Font substitutions", |ui| {
                    ui.weak("One per line, e.g.  Tekton Pro = Architects Daughter");
                    ui.add(
                        egui::TextEdit::multiline(&mut self.font_map_text)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .hint_text("Missing font = Installed font"),
                    );
                });
            });
            ui.add_space(6.0);
        });

        egui::CentralPanel::default().show(ui, |ui| {
            let zone_height = if self.rows.is_empty() {
                ui.available_height()
            } else {
                120.0
            };
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), zone_height),
                egui::Sense::click(),
            );
            let visuals = ui.visuals();
            let highlight = hovering || response.hovered();
            let stroke_color = if highlight {
                visuals.selection.stroke.color
            } else {
                visuals.weak_text_color()
            };
            ui.painter().rect(
                rect.shrink(4.0),
                12.0,
                if hovering {
                    visuals.selection.bg_fill.gamma_multiply(0.25)
                } else {
                    visuals.extreme_bg_color
                },
                egui::Stroke::new(if highlight { 2.5 } else { 1.5 }, stroke_color),
                egui::StrokeKind::Inside,
            );
            let text = if self.busy() {
                "Converting…".to_string()
            } else if hovering {
                "Drop to convert".to_string()
            } else {
                "Drop Publisher files or folders here\nor click to choose files".to_string()
            };
            let lines: Vec<&str> = text.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let dy = (i as f32 - (lines.len() as f32 - 1.0) / 2.0) * 28.0;
                ui.painter().text(
                    rect.center() + egui::vec2(0.0, dy),
                    egui::Align2::CENTER_CENTER,
                    line,
                    egui::FontId::proportional(if i == 0 { 20.0 } else { 15.0 }),
                    if i == 0 {
                        visuals.text_color()
                    } else {
                        visuals.weak_text_color()
                    },
                );
            }
            if response.clicked()
                && !self.busy()
                && let Some(files) = rfd::FileDialog::new()
                    .add_filter("Publisher files", &["pub", "PUB"])
                    .pick_files()
            {
                self.start(files, ctx);
            }

            if let Some(m) = &self.message {
                ui.colored_label(ui.visuals().warn_fg_color, m);
            }
            if self.rows.is_empty() {
                return;
            }
            let (ok, skipped, failed, waiting) = self.counts();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.strong(format!("{ok} converted"));
                if skipped > 0 {
                    ui.label(format!("· {skipped} skipped (already converted)"));
                }
                if failed > 0 {
                    ui.colored_label(ui.visuals().error_fg_color, format!("· {failed} failed"));
                }
                if waiting > 0 {
                    ui.spinner();
                }
            });
            ui.separator();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let green = egui::Color32::from_rgb(40, 170, 90);
                    let red = ui.visuals().error_fg_color;
                    let grey = ui.visuals().weak_text_color();
                    for row in &self.rows {
                        let name = row
                            .job
                            .input
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .to_string();
                        let (dot, note) = match &row.status {
                            Status::Waiting => (grey, None),
                            Status::Converted(_) => (green, None),
                            Status::Skipped => (grey, Some("already converted")),
                            Status::Failed(_) => (red, None),
                        };
                        ui.horizontal(|ui| {
                            let (r, _) = ui
                                .allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                            ui.painter().circle_filled(r.center(), 5.0, dot);
                            ui.label(&name);
                            if let Some(n) = note {
                                ui.weak(format!("({n})"));
                            }
                            if matches!(row.status, Status::Converted(_))
                                && ui
                                    .small_button("Show")
                                    .on_hover_text(row.job.output.display().to_string())
                                    .clicked()
                            {
                                reveal(&row.job.output);
                            }
                        });
                        let detail: Vec<(String, egui::Color32)> = match &row.status {
                            Status::Failed(e) => vec![(e.clone(), red)],
                            Status::Converted(w) => w
                                .iter()
                                .map(|w| (w.clone(), ui.visuals().warn_fg_color))
                                .collect(),
                            _ => Vec::new(),
                        };
                        for (text, color) in detail {
                            ui.horizontal_wrapped(|ui| {
                                ui.add_space(20.0);
                                ui.add(
                                    egui::Label::new(egui::RichText::new(text).color(color)).wrap(),
                                );
                            });
                        }
                    }
                });
        });
    }
}

/// Show a file in Finder / Explorer / the file manager.
fn reveal(path: &Path) {
    use std::process::Command;
    let _ = if cfg!(target_os = "macos") {
        Command::new("open").arg("-R").arg(path).spawn()
    } else if cfg!(windows) {
        Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()
    } else {
        Command::new("xdg-open")
            .arg(path.parent().unwrap_or(Path::new(".")))
            .spawn()
    };
}
