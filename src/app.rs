//! The window.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, RichText, Sense, TextureHandle};

use crate::engine::{self, Choice, Event, Options, Outcome, Report, Risk, Trial, BASE};
use crate::gcode::Metrics;
use crate::hold::SHAKY;
use crate::notes::{self, About, Notes, Print, Went};
use crate::orient::{Axis, Source, Turning, AXIS_STEP, AXIS_TURNS};
use crate::preset::{self, Gap, Preset};
use crate::preview::{self, Camera, Preview, Show};
use crate::project::Project;
use crate::store::{self, Run};

const GOOD: Color32 = Color32::from_rgb(70, 170, 105);
const BAD: Color32 = Color32::from_rgb(215, 95, 80);
const WARN: Color32 = Color32::from_rgb(205, 145, 45);
/// Rotations shown side by side.
const TILES: usize = 5;
/// Height of the pinned pictures: a share of the window, so the rotations below stay in view.
const PINNED_SHARE: f32 = 0.34;
const PINNED_HEIGHT: std::ops::RangeInclusive<f32> = 130.0..=420.0;
/// Room for warnings above the buttons before they scroll. About four lines.
const NOTES_HEIGHT: f32 = 76.0;
/// Size of the window a print is noted in. Small enough for the smallest app window, 900 by 600.
const NOTE_WIDTH: f32 = 380.0;
/// Earlier notes and a long text scroll beyond these, so that the buttons stay on screen.
const EARLIER_HEIGHT: f32 = 180.0;
const TEXT_HEIGHT: f32 = 90.0;

pub fn duration(seconds: f64) -> String {
    let minutes = (seconds / 60.0).round() as i64;
    if minutes >= 60 { format!("{}h{:02}m", minutes / 60, minutes % 60) } else { format!("{minutes}m") }
}

fn change(new: f64, old: f64) -> String {
    let minutes = ((new - old) / 60.0).round() as i64;
    match minutes {
        0 => "same".into(),
        m if m < 0 => format!("-{}", duration(-m as f64 * 60.0)),
        m => format!("+{}", duration(m as f64 * 60.0)),
    }
}

fn area(mm2: f64) -> String {
    format!("{mm2:.0} mm\u{b2}")
}

fn plate_list(plates: &[u32]) -> String {
    let list = plates.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
    format!("plate{} {list}", if plates.len() == 1 { "" } else { "s" })
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Work going on in the background.
struct Busy {
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    done: usize,
    total: usize,
    text: String,
    job: Job,
}

/// What the background work is for.
#[derive(Clone, PartialEq)]
enum Job {
    /// Trying rotations of a project.
    Test,
    /// Making options for one rotation of a plate.
    Options { plate: u32, rotation: String },
    /// Writing G-code.
    Export,
}

#[derive(PartialEq)]
enum Tab {
    Plates,
    Options,
    Runs,
}

type View = (PathBuf, Camera, Show, [usize; 2]);

type NoteCache = HashMap<PathBuf, Result<Notes, String>>;

/// A note being written. It remembers what it is about, so work that finishes meanwhile cannot move it.
struct Editor {
    folder: PathBuf,
    about: About,
    /// The note being changed. None writes a new one.
    changing: Option<Print>,
    went: Option<Went>,
    text: String,
    /// The note to remove, once the user confirms.
    removing: Option<Print>,
    error: Option<String>,
}

/// What the user asked for in that window.
enum Step {
    Save,
    Change(Print),
    Remove(Print),
    Close,
}

impl Editor {
    fn new(folder: PathBuf, about: About) -> Self {
        Self { folder, about, changing: None, went: None, text: String::new(), removing: None, error: None }
    }

    /// Whether nothing typed or picked would be lost by leaving the form.
    fn untouched(&self) -> bool {
        match &self.changing {
            None => self.went.is_none() && self.text.trim().is_empty(),
            Some(old) => self.went == Some(old.went) && self.text == old.text,
        }
    }

    fn change(&mut self, old: Print) {
        (self.went, self.text, self.changing) = (Some(old.went), old.text.clone(), Some(old));
        (self.removing, self.error) = (None, None);
    }

    fn removed(&mut self, note: &Print) {
        if self.changing.as_ref().is_some_and(|c| c.same(note)) {
            (self.went, self.text, self.changing) = (None, String::new(), None);
        }
        (self.removing, self.error) = (None, None);
    }

    /// The note to store, once it is known how the print went. A changed note keeps its date, and
    /// what was predicted when it was first written.
    fn print(&self, now: String) -> Option<Print> {
        let (went, text) = (self.went?, self.text.trim_end().to_string());
        Some(match &self.changing {
            Some(old) => Print { went, text, ..old.clone() },
            None => Print { made: now, went, text, about: self.about.clone() },
        })
    }
}

/// Loaded previews and the pictures drawn from them.
#[derive(Default)]
struct Pictures {
    previews: HashMap<PathBuf, Option<Arc<Preview>>>,
    drawn: HashMap<String, (View, TextureHandle)>,
}

impl Pictures {
    /// Draw a preview into the named slot, reusing the last picture if nothing changed.
    fn get(
        &mut self, ctx: &egui::Context, slot: String, file: PathBuf, camera: Camera, show: Show, size: [usize; 2],
    ) -> Option<TextureHandle> {
        let preview = self
            .previews
            .entry(file.clone())
            .or_insert_with_key(|f| Preview::load(f).map(Arc::new))
            .clone()?;
        let view = (file, camera, show, size);
        if let Some((old, texture)) = self.drawn.get(&slot) {
            if *old == view {
                return Some(texture.clone());
            }
        }
        let pixels = preview::render(&preview, camera, show, size[0], size[1]);
        let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
        let texture = match self.drawn.remove(&slot) {
            Some((_, mut texture)) => {
                texture.set(image, Default::default());
                texture
            }
            None => ctx.load_texture(&slot, image, Default::default()),
        };
        self.drawn.insert(slot, (view, texture.clone()));
        Some(texture)
    }
}

pub struct App {
    tab: Tab,
    project: Option<Project>,
    /// The copy of the project that the shown run was made with.
    tested: Option<Project>,
    selected: BTreeSet<u32>,
    plate_icons: BTreeMap<u32, TextureHandle>,
    orca: Option<PathBuf>,
    threads: usize,
    /// Which rotations the next test tries.
    turning: Turning,
    /// Settings the next test uses everywhere.
    preset: Preset,
    busy: Option<Busy>,
    /// The run on screen, which may still be in progress.
    run: Option<Run>,
    runs: Vec<Run>,
    run_icons: HashMap<PathBuf, Option<TextureHandle>>,
    /// Each run's notes, read when first shown.
    noted: NoteCache,
    /// The note being written, while its window is open.
    editor: Option<Editor>,
    confirm_delete: Option<PathBuf>,
    /// None shows all plates together.
    view: Option<u32>,
    preview_plate: u32,
    choice: String,
    /// The rotation picked for each plate: a trial, or `BASE`.
    picks: BTreeMap<u32, String>,
    camera: Camera,
    show: Show,
    pictures: Pictures,
    saved: BTreeMap<String, PathBuf>,
    message: Option<(Color32, String)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, file: Option<PathBuf>, orca: Option<PathBuf>, start: bool) -> Self {
        load_system_font(&cc.egui_ctx);
        let remembered = cc.storage.and_then(|s| s.get_string("orca")).map(PathBuf::from).filter(|p| p.is_file());
        let mut app = Self::with(store::list(), orca.or(remembered).or_else(engine::find_orca));
        if let Some(file) = file {
            app.open(&cc.egui_ctx, &file);
            if start {
                app.start();
            }
        }
        app
    }

    fn with(runs: Vec<Run>, orca: Option<PathBuf>) -> Self {
        Self {
            tab: if !runs.is_empty() { Tab::Runs } else { Tab::Plates },
            project: None,
            tested: None,
            selected: BTreeSet::new(),
            plate_icons: BTreeMap::new(),
            orca,
            threads: engine::default_threads(),
            turning: Turning::default(),
            preset: Preset::default(),
            busy: None,
            run: None,
            runs,
            run_icons: HashMap::new(),
            noted: NoteCache::new(),
            editor: None,
            confirm_delete: None,
            view: None,
            preview_plate: 0,
            choice: BASE.into(),
            picks: BTreeMap::new(),
            camera: Camera::default(),
            show: Show::default(),
            pictures: Pictures::default(),
            saved: BTreeMap::new(),
            message: None,
        }
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.message = Some((BAD, text.into()));
    }

    fn clear_results(&mut self) {
        self.run = None;
        self.tested = None;
        self.view = None;
        self.preview_plate = 0;
        self.choice = BASE.into();
        self.picks.clear();
        self.pictures = Pictures::default();
        self.saved.clear();
        self.noted.clear(); // read again, so that a file repaired by hand is seen
        self.message = None;
    }

    fn set_project(&mut self, ctx: &egui::Context, project: Project) {
        self.selected = project.plates.iter().map(|p| p.number).collect();
        self.plate_icons = project
            .plates
            .iter()
            .filter_map(|p| {
                let image = image::load_from_memory(p.thumbnail.as_ref()?).ok()?.thumbnail(128, 128);
                Some((p.number, texture(ctx, &format!("plate{}", p.number), image)))
            })
            .collect();
        self.project = Some(project);
    }

    fn open(&mut self, ctx: &egui::Context, path: &Path) {
        match Project::load(path) {
            Ok(project) => {
                self.clear_results();
                self.set_project(ctx, project);
                // Filament 2 can be something else entirely in another project.
                self.preset = Preset::default();
                self.tab = Tab::Plates;
            }
            Err(e) => self.fail(e),
        }
    }

    /// Bring back a stored run.
    fn recall(&mut self, ctx: &egui::Context, run: Run) {
        self.clear_results();
        let original = &run.info.project;
        let copy = run.project_copy();
        let note = match (std::fs::read(original), std::fs::read(&copy)) {
            (Ok(a), Ok(b)) if a == b => None,
            (Ok(_), Ok(_)) => Some("The project has changed since this run. Options here still use the version that was tested."),
            (Err(_), Ok(_)) => Some("The original project has moved or been deleted. The stored copy is used instead."),
            (_, Err(_)) => Some("This run's copy of the project is missing, so its options cannot be saved or sliced."),
        };
        match Project::load(original).or_else(|_| Project::load(&copy)) {
            Ok(project) => {
                self.set_project(ctx, project);
                self.selected.retain(|p| run.info.plates.contains(p));
            }
            Err(_) => self.project = None,
        }
        self.message = note.map(|n| (WARN, n.to_string()));
        self.show_first_plate(&run.info.report);
        self.preset = run.info.report.preset;
        self.set_run(run);
    }

    /// Show this run, with the project it was made with.
    fn set_run(&mut self, run: Run) {
        let copy = run.project_copy();
        if self.tested.as_ref().is_none_or(|p| p.path != copy) {
            self.tested = Project::load(&copy).ok();
        }
        self.run = Some(run);
    }

    fn show_first_plate(&mut self, report: &Report) {
        let first = report.base().and_then(|b| b.results.keys().next().copied());
        self.choice.clear();
        self.show_plate(report, first.unwrap_or(0));
    }

    /// Preview a plate, starting with the best that was made for it.
    fn show_plate(&mut self, report: &Report, plate: u32) {
        self.preview_plate = plate;
        let pick = self.rotation(report);
        let made = self.made(report);
        if report.made_together() && made.is_none() {
            // Options for all plates stay selected when another plate is shown.
            if report.plate_of(&self.choice).is_some() || report.choice(&self.choice).is_none() {
                self.choice = best_choice(&report.choices, report.base()).unwrap_or(BASE.into());
            }
            return;
        }
        self.choice = made.and_then(|o| best_choice(&o.choices, report.base())).unwrap_or(pick);
    }

    /// The rotation whose options are shown for this plate: the user's pick, or a good one to start with.
    fn rotation(&self, report: &Report) -> String {
        self.picks.get(&self.preview_plate).cloned().unwrap_or_else(|| first_pick(report, self.preview_plate))
    }

    /// The options made for that rotation, if there are any yet.
    fn made<'a>(&self, report: &'a Report) -> Option<&'a Options> {
        report.options(self.preview_plate, &self.rotation(report))
    }

    /// The plate that numbers are for. None is all plates, which only older runs have options for.
    fn plate_shown(&self, report: &Report) -> Option<u32> {
        let all = report.made_together() && self.made(report).is_none() && report.plate_of(&self.choice).is_none();
        if all { self.view } else { Some(self.preview_plate) }
    }

    fn pick_rotation(&mut self, rotation: &str) {
        self.picks.insert(self.preview_plate, rotation.into());
        self.choice = rotation.into();
    }

    fn make_options(&mut self, run: &Run, rotation: &str) {
        let Some(orca) = self.orca.clone() else { return self.fail("Orca was not found.") };
        self.pick_rotation(rotation);
        self.message = None;
        let (run, plate, threads) = (run.clone(), self.preview_plate, self.threads);
        let job = Job::Options { plate, rotation: rotation.into() };
        let rotation = rotation.to_string();
        self.work(job, |cancel, events| engine::options(run, plate, rotation, orca, threads, cancel, events));
    }

    fn start(&mut self) {
        let (Some(project), Some(orca)) = (&self.project, self.orca.clone()) else { return };
        let file = project.path.clone();
        // Pick up anything saved in Orca since the project was opened.
        let plates: Vec<u32> = match Project::load(&file) {
            Ok(p) => p.plates.iter().map(|p| p.number).filter(|n| self.selected.contains(n)).collect(),
            Err(e) => return self.fail(e),
        };
        if plates.is_empty() {
            return self.fail("The selected plates are no longer in this project. Open it again.");
        }
        self.clear_results();
        let (threads, turning, preset) = (self.threads, self.turning, self.preset);
        self.work(Job::Test, |cancel, events| engine::start(file, plates, turning, preset, orca, threads, cancel, events));
    }

    fn work(&mut self, job: Job, begin: impl FnOnce(Arc<AtomicBool>, std::sync::mpsc::Sender<Event>)) {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        begin(cancel.clone(), tx);
        self.busy = Some(Busy { events: rx, cancel, done: 0, total: 1, text: String::new(), job });
    }

    fn poll(&mut self) {
        let Some(busy) = &mut self.busy else { return };
        let (mut finished, mut updated) = (None, None);
        for event in busy.events.try_iter() {
            match event {
                Event::Progress { done, total, text } => (busy.done, busy.total, busy.text) = (done, total, text),
                Event::Update(run) => updated = Some(*run),
                Event::Finished(result) => finished = Some(result),
            }
        }
        let job = busy.job.clone();
        if let Some(run) = updated {
            self.set_run(run);
        }
        let Some(result) = finished else { return };
        self.busy = None;
        match result {
            Ok(text) => {
                self.message = (!text.is_empty()).then_some((if job == Job::Test { WARN } else { GOOD }, text));
                self.finished(job);
            }
            Err(e) => {
                if job == Job::Test {
                    self.clear_results(); // an unfinished run is not stored
                }
                self.message = Some((if e == "Stopped." { WARN } else { BAD }, e));
            }
        }
    }

    /// Show what the work gave, unless the user is looking at something else by now.
    fn finished(&mut self, job: Job) {
        if job == Job::Export {
            return;
        }
        self.runs = store::list();
        let Some(report) = self.run.as_ref().map(|r| r.info.report.clone()) else { return };
        match job {
            Job::Options { plate, rotation } => {
                if self.preview_plate == plate && self.choice == rotation {
                    self.show_plate(&report, plate);
                } else {
                    let name = report.choice(&rotation).map_or("", |c| &c.name);
                    self.message = Some((GOOD, format!("The options for plate {plate}, {name}, are ready.")));
                }
            }
            _ if self.choice == BASE => self.show_first_plate(&report),
            _ => {}
        }
    }

    fn save_project(&mut self, run: &Run, choice: &Choice) {
        let mut dialog = rfd::FileDialog::new().add_filter("Orca project", &["3mf"]).set_file_name(file_name(run, choice));
        if let Some(folder) = run.info.project.parent().filter(|f| f.is_dir()) {
            dialog = dialog.set_directory(folder);
        }
        let Some(target) = dialog.save_file() else { return };
        if same_file(&target, &run.info.project) {
            return self.fail("Choose a different name so the original project is kept.");
        }
        let placements = run.info.report.placements(choice);
        match Project::load(&run.project_copy()).and_then(|p| p.save_copy(&target, &choice.changes, &choice.support, &placements)) {
            Ok(()) => {
                self.message = Some((GOOD, format!("Saved {}", target.display())));
                self.saved.insert(choice.id.clone(), target);
            }
            Err(e) => self.fail(e),
        }
    }

    fn save_gcode(&mut self, run: &Run, choice: &Choice) {
        let Some(orca) = self.orca.clone() else { return self.fail("Orca was not found.") };
        let mut dialog = rfd::FileDialog::new().set_title("Folder for the G-code");
        if let Some(folder) = run.info.project.parent().filter(|f| f.is_dir()) {
            dialog = dialog.set_directory(folder);
        }
        let Some(target) = dialog.pick_folder() else { return };
        let plates = match self.plate_shown(&run.info.report) {
            Some(plate) => vec![plate],
            None => choice.results.keys().copied().collect(),
        };
        let (run, choice, threads) = (run.clone(), choice.clone(), self.threads);
        self.message = None;
        self.work(Job::Export, |cancel, events| engine::export(run, choice, plates, target, orca, threads, cancel, events));
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        let idle = self.busy.is_none();
        ui.horizontal(|ui| {
            if ui.add_enabled(idle, egui::Button::new("Open project...")).clicked() {
                if let Some(path) = rfd::FileDialog::new().add_filter("Orca project", &["3mf"]).pick_file() {
                    self.open(ui.ctx(), &path);
                }
            }
            match (&self.run, &self.project) {
                (Some(run), _) => {
                    ui.strong(run.name()).on_hover_text(run.info.project.display().to_string());
                    ui.weak(format!("tested {}", run.info.created));
                }
                (None, Some(p)) => {
                    ui.strong(p.path.file_name().unwrap_or_default().to_string_lossy())
                        .on_hover_text(p.path.display().to_string());
                }
                _ => {
                    ui.weak("or drop a .3mf file on this window");
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(idle, egui::Button::new("Change...")).clicked() {
                    if let Some(path) = rfd::FileDialog::new().set_title("Find the Orca program").pick_file() {
                        self.orca = Some(path);
                    }
                }
                match &self.orca {
                    Some(p) => ui.label(p.file_stem().unwrap_or_default().to_string_lossy())
                        .on_hover_text(p.display().to_string()),
                    None => ui.colored_label(BAD, "Orca not found"),
                };
                ui.weak("Slicer:");
            });
        });
    }

    fn side(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Plates, "Plates");
            ui.selectable_value(&mut self.tab, Tab::Options, "Options");
            ui.selectable_value(&mut self.tab, Tab::Runs, format!("Past runs ({})", self.runs.len()));
        });
        ui.separator();
        match self.tab {
            Tab::Plates => self.plates(ui),
            Tab::Options => self.presets(ui),
            Tab::Runs => self.past_runs(ui),
        }
    }

    fn plates(&mut self, ui: &mut egui::Ui) {
        let Some(project) = &self.project else {
            ui.weak("Open a project to see its plates.");
            return;
        };
        let idle = self.busy.is_none();
        ui.add_enabled_ui(idle, |ui| {
            ui.horizontal(|ui| {
                ui.weak("Include:");
                if ui.small_button("All").clicked() {
                    self.selected = project.plates.iter().map(|p| p.number).collect();
                }
                if ui.small_button("None").clicked() {
                    self.selected.clear();
                }
            });
        });
        ui.add_space(4.0);
        let footer = 138.0;
        egui::ScrollArea::vertical().max_height((ui.available_height() - footer).max(80.0)).show(ui, |ui| {
            for plate in &project.plates {
                ui.add_enabled_ui(idle, |ui| {
                    ui.horizontal(|ui| {
                        let mut on = self.selected.contains(&plate.number);
                        if ui.checkbox(&mut on, "").changed() {
                            if on { self.selected.insert(plate.number); } else { self.selected.remove(&plate.number); }
                        }
                        if let Some(texture) = self.plate_icons.get(&plate.number) {
                            ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(52.0, 52.0)));
                        }
                        ui.vertical(|ui| {
                            ui.label(if plate.name.is_empty() {
                                format!("Plate {}", plate.number)
                            } else {
                                format!("Plate {}: {}", plate.number, plate.name)
                            });
                            ui.spacing_mut().item_spacing.y = 1.0;
                            for name in plate.objects.iter().take(3) {
                                ui.add(egui::Label::new(RichText::new(name).small().weak()).truncate());
                            }
                            if plate.objects.len() > 3 {
                                ui.label(RichText::new(format!("+{} more", plate.objects.len() - 3)).small().weak())
                                    .on_hover_text(plate.objects.join("\n"));
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        });
        ui.separator();
        ui.add_enabled_ui(idle, |ui| {
            self.turning_choice(ui);
            ui.spacing_mut().slider_width = 80.0;
            ui.add(egui::Slider::new(&mut self.threads, 1..=8).text("slices at once"))
                .on_hover_text("Higher is faster but uses more processor and memory.");
        });
        if !self.preset.is_empty() {
            ui.add(egui::Label::new(RichText::new(format!("With {}", self.preset.text())).small().weak()).truncate())
                .on_hover_text("Picked under Options.");
        }
        self.start_button(ui);
    }

    /// The settings to use for everything in the next test.
    fn presets(&mut self, ui: &mut egui::Ui) {
        let Some(project) = &self.project else {
            ui.weak("Open a project to see its options.");
            return;
        };
        let (idle, picked) = (self.busy.is_none(), &mut self.preset);
        let other = self.run.as_ref().is_some_and(|r| r.info.report.preset != *picked);
        let footer = 48.0;
        egui::ScrollArea::vertical().max_height((ui.available_height() - footer).max(80.0)).show(ui, |ui| {
            if !idle {
                ui.disable();
            }
            ui.add(egui::Label::new(RichText::new("Used for every rotation and option in the next test, and never varied. \
                Your current settings stay as they are, to compare with.").small().weak()).wrap());
            ui.add_space(6.0);
            interface_choice(ui, project, picked);
            ui.add_space(8.0);
            gap_choice(ui, project, picked);
            ui.add_space(8.0);
            layer_choice(ui, project, picked);
            ui.add_space(8.0);
            let plates: Vec<u32> = self.selected.iter().copied().collect();
            let below = engine::bottom_notes(&picked.pinned(), &Default::default(), project, &plates);
            for note in picked.notes(project).into_iter().chain(below) {
                ui.colored_label(WARN, RichText::new(note).small());
            }
            if other {
                ui.add(egui::Label::new(RichText::new("The results shown were made with other options. Test again to use these.").small().weak()).wrap());
            }
        });
        ui.separator();
        self.start_button(ui);
    }

    /// Starts a test, or stops what is going on.
    fn start_button(&mut self, ui: &mut egui::Ui) {
        if let Some(busy) = &self.busy {
            if ui.add_sized([ui.available_width(), 32.0], egui::Button::new("Stop")).clicked() {
                busy.cancel.store(true, Ordering::Relaxed);
            }
        } else {
            let ready = self.orca.is_some() && !self.selected.is_empty();
            ui.add_enabled_ui(ready, |ui| {
                let text = if self.run.is_some() { "Test again" } else { "Try rotations" };
                let button = egui::Button::new(RichText::new(text).strong());
                if ui.add_sized([ui.available_width(), 32.0], button).clicked() {
                    self.start();
                }
            });
        }
    }

    /// Which axes to turn the parts around: any of them one at a time, or two at once.
    fn turning_choice(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Turn around");
            for axis in Axis::ALL {
                let mut picked = self.turning.is_around(axis);
                if ui.checkbox(&mut picked, axis.label()).on_hover_text(axis_help(axis)).clicked() {
                    self.turning = self.turning.toggled(axis);
                }
            }
        });
        ui.radio_value(&mut self.turning, Turning::Both, "or X and Y together").on_hover_text(TILT_HELP);
    }

    fn past_runs(&mut self, ui: &mut egui::Ui) {
        if self.runs.is_empty() {
            ui.weak("Finished runs are kept here.");
            return;
        }
        let idle = self.busy.is_none();
        let (mut open, mut delete) = (None, None);
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for run in &self.runs {
                let current = self.run.as_ref().is_some_and(|r| r.folder == run.folder);
                let icon = self.run_icons.entry(run.folder.clone()).or_insert_with(|| {
                    let image = image::open(run.thumbnail()).ok()?;
                    Some(texture(ui.ctx(), &run.folder.to_string_lossy(), image))
                });
                let fill = if current { ui.visuals().selection.bg_fill.gamma_multiply(0.45) } else { Color32::TRANSPARENT };
                let frame = egui::Frame::new().fill(fill).corner_radius(4.0).inner_margin(4.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if let Some(icon) = icon {
                            ui.add(egui::Image::new(&*icon).fit_to_exact_size(egui::vec2(72.0, 54.0)));
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.add(egui::Label::new(RichText::new(run.name()).strong()).truncate().selectable(false));
                            let small = |ui: &mut egui::Ui, t: String| {
                                ui.add(egui::Label::new(RichText::new(t).small().weak()).truncate().selectable(false));
                            };
                            small(ui, run.info.created.clone());
                            small(ui, tested(&run.info));
                            let gains = gains(&run.info.report);
                            if !gains.is_empty() {
                                small(ui, gains);
                            }
                            if let Some((line, color)) = noted_line(read(&mut self.noted, &run.folder)) {
                                let line = RichText::new(line).small();
                                let line = color.map_or_else(|| line.clone().weak(), |c| line.clone().color(c));
                                ui.add(egui::Label::new(line).truncate().selectable(false));
                            }
                        });
                    });
                });
                let area = ui.interact(frame.response.rect, ui.id().with(&run.folder), Sense::click());
                if idle && area.clicked() {
                    open = Some(run.clone());
                }
                area.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open this run");
                if current && idle {
                    ui.horizontal_wrapped(|ui| {
                        if self.confirm_delete.as_ref() == Some(&run.folder) {
                            ui.weak(delete_question(read(&mut self.noted, &run.folder)));
                            if ui.small_button("Delete").clicked() {
                                delete = Some(run.clone());
                            }
                            if ui.small_button("Keep").clicked() {
                                self.confirm_delete = None;
                            }
                        } else if ui.small_button(format!("Delete ({:.0} MB)", run.size() as f64 / 1e6)).clicked() {
                            self.confirm_delete = Some(run.folder.clone());
                        }
                    });
                }
                ui.add_space(4.0);
            }
        });
        if let Some(run) = open {
            self.confirm_delete = None;
            self.recall(ui.ctx(), run);
        }
        if let Some(run) = delete {
            self.confirm_delete = None;
            self.clear_results();
            if let Err(e) = run.delete() {
                self.fail(format!("Cannot delete the run: {e}"));
            }
            self.runs = store::list();
        }
    }

    fn results(&mut self, ui: &mut egui::Ui) {
        if let Some(busy) = &self.busy {
            ui.horizontal(|ui| {
                if ui.button("Stop").clicked() {
                    busy.cancel.store(true, Ordering::Relaxed);
                }
                ui.add(egui::ProgressBar::new(busy.done as f32 / busy.total.max(1) as f32)
                    .text(format!("{} of {}   {}", busy.done, busy.total, busy.text)));
            });
            ui.add_space(6.0);
        }
        if let Some((color, text)) = &self.message {
            ui.colored_label(*color, text);
            ui.add_space(6.0);
        }
        let Some(run) = self.run.clone() else {
            if self.busy.is_none() && self.message.is_none() {
                ui.centered_and_justified(|ui| {
                    ui.weak(if self.project.is_some() {
                        "Tick the plates to include, then press \"Try rotations\".\nYour original project is never changed."
                    } else {
                        "Open a project saved from Snapmaker Orca or OrcaSlicer, or pick a past run."
                    });
                });
            }
            return;
        };
        read(&mut self.noted, &run.folder);
        let report = &run.info.report;
        let Some(base) = report.base() else { return };
        for (plate, reason) in &report.skipped {
            ui.colored_label(BAD, format!("Plate {plate} was skipped: {reason}"));
        }
        for note in engine::misuse_notes(&base.results) {
            ui.colored_label(WARN, note);
        }
        if base.results.values().flatten().any(|m| m.air.is_none() || m.hold.is_empty()) {
            ui.colored_label(WARN, "This run is from before the app checked for parts printed over air or standing loosely, \
                so do not print its options. To check them, choose \"Test again\" under Plates.");
        }
        if report.tower_fix {
            ui.colored_label(WARN, "\"No sparse layers\" is on in this project. It can make the nozzle hit the print, \
                so every suggestion turns it off.");
        }
        if !report.no_rotation.is_empty() {
            ui.colored_label(WARN, format!("Rotation was not tested for {}: its parts could not be read or sliced.", plate_list(&report.no_rotation)));
        }
        if !base.results.contains_key(&self.preview_plate) {
            self.show_first_plate(report);
        }
        // A rotation belongs to one plate, so neither it nor its options stay selected on another.
        if report.plate_of(&self.choice).is_some_and(|p| p != self.preview_plate) {
            self.show_plate(report, self.preview_plate);
        }
        if base.results.len() > 1 && report.made_together() {
            ui.horizontal(|ui| {
                ui.label("Totals for:");
                ui.selectable_value(&mut self.view, None, "All plates");
                for plate in base.results.keys() {
                    if ui.selectable_value(&mut self.view, Some(*plate), format!("Plate {plate}")).clicked() {
                        self.preview_plate = *plate;
                    }
                }
            });
            ui.add_space(4.0);
        }
        let choice = report.choice(&self.choice).unwrap_or(base).clone();
        self.pinned(ui, &run, base, &choice);
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            self.rotations(ui, &run);
            self.table(ui, report);
            let noise = if report.noise >= 0.005 {
                format!("Slicing the same settings again varied by up to {:.0}%, so smaller gains were ignored. ", report.noise * 100.0)
            } else {
                String::new()
            };
            ui.add(egui::Label::new(RichText::new(format!(
                "Times are the slicer's estimates. {noise}Support filament includes what is purged in the prime tower. \
                 Always check overhangs and bed contact in Orca's preview before printing.",
            )).small().weak()).wrap());
        });
    }

    /// Everything about the selected choice. It stays in place while the rotations scroll.
    fn pinned(&mut self, ui: &mut egui::Ui, run: &Run, base: &Choice, choice: &Choice) {
        let height = (ui.available_height() * PINNED_SHARE).clamp(*PINNED_HEIGHT.start(), *PINNED_HEIGHT.end());
        self.view_controls(ui, &run.info.report, base);
        self.compare(ui, run, base, choice, height);
        self.cards(ui, run);
        self.changes(ui, &run.info.report.preset, choice);
        self.notes(ui, run, base, choice);
        self.actions(ui, run, base, choice);
    }

    fn pick(&self, report: &Report, choice: &Choice) -> Option<Outcome> {
        match self.plate_shown(report) {
            None => (!choice.results.is_empty()).then(|| engine::totals(&choice.results)),
            Some(plate) => choice.results.get(&plate).cloned(),
        }
    }

    /// The suggestions, side by side. The pictures above show the one that is selected.
    fn cards(&mut self, ui: &mut egui::Ui, run: &Run) {
        let report = &run.info.report;
        let made = self.made(report);
        let list: Vec<&Choice> = report.base().into_iter().chain(suggestions(report, made)).collect();
        if let Some(options) = made {
            let name = if options.rotation == BASE { "the plate as placed now" } else { report.choice(&options.rotation).map_or("", |c| &c.name) };
            let title = match list.len() {
                1 => format!("Nothing tested was a worthwhile improvement for {name}."),
                _ => format!("Options for {name}"),
            };
            ui.label(match self.loose_mark(run, &options.rotation, Some(self.preview_plate)) {
                Some(mark) => RichText::new(format!("{title}, which {mark}")).small().color(BAD),
                None => RichText::new(title).small().weak(),
            });
        }
        if list.len() < 2 {
            return;
        }
        let Some(Ok(base)) = self.pick(report, list[0]) else { return };
        ui.columns(list.len(), |columns| {
            for (ui, choice) in columns.iter_mut().zip(list) {
                let mut frame = egui::Frame::group(ui.style()).inner_margin(6.0);
                if self.choice == choice.id {
                    frame = frame.stroke(egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color));
                }
                let response = frame.show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.set_min_height(66.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let label = |ui: &mut egui::Ui, t: RichText| ui.add(egui::Label::new(t).selectable(false));
                    label(ui, RichText::new(if choice.id == BASE { "Current" } else { &choice.name }).strong());
                    if let Some(mark) = self.loose_mark(run, &choice.id, self.plate_shown(report)) {
                        label(ui, RichText::new(mark).small().strong().color(BAD));
                    }
                    let Some(Ok(m)) = self.pick(report, choice) else { return };
                    ui.horizontal(|ui| {
                        label(ui, RichText::new(duration(m.seconds)).size(18.0));
                        if choice.id != BASE {
                            let color = if m.seconds < base.seconds { GOOD } else { WARN };
                            label(ui, RichText::new(change(m.seconds, base.seconds)).color(color));
                        }
                    });
                    label(ui, RichText::new(format!("{:.1} g supports, {} swaps", m.support_g, m.swaps)).small());
                    let (text, color) = problems(&m);
                    if !text.is_empty() {
                        label(ui, RichText::new(text).small().color(color));
                    }
                }).response;
                let area = ui.interact(response.rect, ui.id().with(("card", &choice.id)), Sense::click());
                if area.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    self.choice = choice.id.clone();
                }
            }
        });
        ui.add_space(4.0);
    }

    /// Every rotation that was sliced for the current plate, grouped by how it was found.
    fn rotations(&mut self, ui: &mut egui::Ui, run: &Run) {
        let plate = self.preview_plate;
        let trials: Vec<&Trial> = run.info.report.trials.iter().filter(|t| t.plate == plate).collect();
        if trials.is_empty() {
            return;
        }
        let Some(base) = run.info.report.base() else { return };
        let title = format!("Rotations tried on plate {plate} ({}, click one to see it above)", trials.len());
        egui::CollapsingHeader::new(title).id_salt("rotations").default_open(true).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new("All of these have full support, to compare them fairly. Options leave out support \
                that is not needed, so there the same rotation can be much faster.").small().weak()).wrap());
            for (title, tiles) in tile_rows(&trials, &run.info.report.top(plate)) {
                ui.weak(title);
                for row in tiles.chunks(TILES) {
                    ui.columns(TILES, |columns| {
                        for (ui, tile) in columns.iter_mut().zip(row) {
                            match tile {
                                Some(t) => self.tile(ui, run, &t.choice, run.info.report.role(t), &trial_details(t)),
                                None => self.tile(ui, run, base, None, "How the parts stand in your project"),
                            }
                        }
                    });
                }
                ui.add_space(4.0);
            }
        });
        ui.add_space(6.0);
    }

    /// One rotation: how it stands on the bed, and what came out.
    fn tile(&mut self, ui: &mut egui::Ui, run: &Run, choice: &Choice, role: Option<&str>, details: &str) {
        let plate = self.preview_plate;
        let mut frame = egui::Frame::group(ui.style()).inner_margin(6.0);
        if self.choice == choice.id {
            frame = frame.stroke(egui::Stroke::new(2.0_f32, ui.visuals().selection.stroke.color));
        }
        let response = frame.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(148.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            let size = egui::vec2(ui.available_width(), 92.0);
            self.picture(ui, run, choice, "tile", Camera::default(), Show::default(), size, Sense::hover());
            let label = |ui: &mut egui::Ui, t: RichText| ui.add(egui::Label::new(t).selectable(false));
            let made = if run.info.report.options(plate, &choice.id).is_some() { " (has options)" } else { "" };
            label(ui, RichText::new(format!("{}{made}", choice.name)).small().strong());
            match choice.results.get(&plate) {
                Some(Ok(m)) => {
                    label(ui, RichText::new(format!("{}, {} swaps", duration(m.seconds), m.swaps)).small());
                    label(ui, trial_verdict(m, role));
                }
                _ => {
                    label(ui, RichText::new("could not be sliced").small().color(BAD));
                }
            }
            if let Some(mark) = self.loose_mark(run, &choice.id, Some(plate)) {
                label(ui, RichText::new(mark).small().strong().color(BAD));
            }
        }).response;
        let area = ui.interact(response.rect, ui.id().with(("tile", &choice.id)), Sense::click());
        if area.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(details).clicked() {
            self.pick_rotation(&choice.id);
        }
    }

    /// Draw a choice's preview for the current plate.
    #[allow(clippy::too_many_arguments)]
    fn picture(
        &mut self, ui: &mut egui::Ui, run: &Run, choice: &Choice, slot: &str,
        camera: Camera, show: Show, size: egui::Vec2, sense: Sense,
    ) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(size, sense);
        let scale = ui.ctx().pixels_per_point();
        let pixels = [(size.x * scale) as usize, (size.y * scale) as usize].map(|v| v.clamp(16, 1600));
        let picture = choice.previews.get(&self.preview_plate).filter(|_| ui.is_rect_visible(rect)).and_then(|key| {
            let file = store::preview_path(&run.folder, key);
            self.pictures.get(ui.ctx(), format!("{slot}-{}", if slot == "tile" { &choice.id } else { "" }), file, camera, show, pixels)
        });
        match picture {
            Some(texture) => {
                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
            }
            None => {
                ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "no preview",
                    egui::FontId::proportional(12.0), ui.visuals().weak_text_color());
            }
        }
        response
    }

    /// Which plate, from which side, and what to show.
    fn view_controls(&mut self, ui: &mut egui::Ui, report: &Report, base: &Choice) {
        ui.horizontal_wrapped(|ui| {
            if base.results.len() > 1 {
                ui.weak("Preview:");
                for plate in base.results.keys() {
                    if ui.selectable_label(self.preview_plate == *plate, format!("Plate {plate}")).clicked() {
                        self.show_plate(report, *plate);
                    }
                }
                ui.separator();
            }
            for (name, yaw, pitch) in [
                ("Front", 0.0, 0.0), ("Back", 180.0, 0.0), ("Left", -90.0, 0.0), ("Right", 90.0, 0.0),
                ("Top", 0.0, 89.0), ("Underside", 0.0, -89.0),
            ] {
                if ui.small_button(name).clicked() {
                    self.camera = Camera { yaw, pitch, ..self.camera };
                }
            }
            if ui.small_button("Reset").clicked() {
                self.camera = Camera::default();
            }
        });
        ui.horizontal_wrapped(|ui| {
            let colored = |text: &str, c: [u8; 3]| RichText::new(text).color(rgb(c));
            ui.checkbox(&mut self.show.interface, colored("Support interface", preview::INTERFACE_COLOR))
                .on_hover_text("Where supports touch the part. Expect marks here.");
            ui.checkbox(&mut self.show.supports, colored("Supports", preview::SUPPORT_COLOR));
            ui.checkbox(&mut self.show.air, colored("Over air", preview::AIR_COLOR))
                .on_hover_text("Printed with nothing underneath, so it may droop. Short bridges are left out.");
            ui.checkbox(&mut self.show.tower, colored("Prime tower", preview::TOWER_COLOR));
            ui.checkbox(&mut self.show.xray, "See interface through the part");
            ui.spacing_mut().slider_width = 110.0;
            let mut percent = self.show.cut * 100.0;
            ui.add(egui::Slider::new(&mut percent, 2.0..=100.0).suffix("%").fixed_decimals(0).text("height shown"));
            self.show.cut = percent / 100.0;
        });
    }

    /// Large pictures of the current settings and the chosen option, turned together.
    fn compare(&mut self, ui: &mut egui::Ui, run: &Run, base: &Choice, choice: &Choice, height: f32) {
        let same = choice.id == base.id;
        let count = if same { 1.0 } else { 2.0 };
        let gap = ui.spacing().item_spacing.x;
        let size = egui::vec2((ui.available_width() - gap * (count - 1.0)) / count, height);
        ui.horizontal(|ui| {
            for (slot, c) in [("left", base), ("right", choice)].into_iter().take(count as usize) {
                let area = self.picture(ui, run, c, slot, self.camera, self.show, size, Sense::drag());
                let painter = ui.painter_at(area.rect);
                painter.rect_stroke(area.rect, 4.0, ui.visuals().widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
                let turned = if c.rotate.contains(&self.preview_plate) { ", rotated" } else { "" };
                let title = format!("{}{turned}", if c.id == BASE { "Current" } else { &c.name });
                let facts = match c.results.get(&self.preview_plate) {
                    Some(Ok(m)) => format!("Plate {}: {}, {:.1} g supports", self.preview_plate, duration(m.seconds), m.support_g),
                    _ => String::new(),
                };
                painter.text(area.rect.left_top() + egui::vec2(8.0, 6.0), egui::Align2::LEFT_TOP, title,
                    egui::FontId::proportional(14.0), ui.visuals().strong_text_color());
                painter.text(area.rect.right_top() + egui::vec2(-8.0, 8.0), egui::Align2::RIGHT_TOP, facts,
                    egui::FontId::proportional(12.0), ui.visuals().text_color());
                if let Some(mark) = self.loose_mark(run, &c.id, Some(self.preview_plate)) {
                    painter.text(area.rect.left_top() + egui::vec2(8.0, 24.0), egui::Align2::LEFT_TOP, mark,
                        egui::FontId::proportional(14.0), BAD);
                }
                if area.dragged() {
                    let d = area.drag_delta();
                    self.camera.yaw = (self.camera.yaw - d.x * 0.5).rem_euclid(360.0);
                    self.camera.pitch = (self.camera.pitch + d.y * 0.5).clamp(-89.0, 89.0);
                }
                if area.hovered() {
                    let zoom = ui.input(|i| i.zoom_delta());
                    if zoom != 1.0 {
                        self.camera.zoom = (self.camera.zoom * zoom).clamp(0.5, 12.0);
                    }
                }
                area.on_hover_cursor(egui::CursorIcon::Grab).on_hover_text_at_pointer("Drag to turn, Ctrl + wheel to zoom");
            }
        });
        ui.add_space(4.0);
    }

    /// What the chosen option changes.
    fn changes(&mut self, ui: &mut egui::Ui, preset: &Preset, choice: &Choice) {
        ui.horizontal_wrapped(|ui| {
            ui.strong(if choice.id == BASE { "Current settings" } else { &choice.name });
            if choice.id != BASE && !preset.is_empty() {
                ui.label(format!("With {}.", preset.text())).on_hover_text("Picked under Options before this test.");
            }
            if !choice.rotate.is_empty() {
                ui.label(format!("Rotates {}.", plate_list(&choice.rotate)));
            }
            if !choice.own_filament.is_empty() {
                ui.label(format!("No support filament on {}, to save swaps.", plate_list(&choice.own_filament)))
                    .on_hover_text("Supports there use the part's own filament with a 0.2 mm gap. They are harder to remove \
                        and leave rougher undersides.");
            }
            for tweak in &choice.tweaks {
                let color = match tweak.risk {
                    Risk::Low => GOOD,
                    Risk::Medium => WARN,
                    Risk::High => BAD,
                };
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.colored_label(color, "\u{25CF}");
                ui.label(&tweak.name);
                ui.label(RichText::new(format!("{}  ", tweak.note)).small().weak());
            }
            let plates = choice.fuller_support();
            if !plates.is_empty() {
                ui.label(format!("Adds support on {}.", plate_list(&plates)))
                    .on_hover_text("Changed for the parts on these plates only, so nothing prints over air or stands loosely.");
            }
        });
    }

    /// What could go wrong with the chosen option, and what it was made for.
    fn notes(&mut self, ui: &mut egui::Ui, run: &Run, base: &Choice, choice: &Choice) {
        let report = &run.info.report;
        egui::ScrollArea::vertical().id_salt("notes").max_height(NOTES_HEIGHT).auto_shrink([false, true]).show(ui, |ui| {
            // First, so that what really happened is not scrolled out of sight by what was predicted.
            match self.noted.get(&run.folder) {
                Some(Ok(notes)) => print_lines(ui, notes, self.plate_shown(report), &choice.id),
                Some(Err(e)) => {
                    ui.colored_label(WARN, e);
                }
                None => {}
            }
            for (worse, text) in engine::hold_notes(choice, base) {
                ui.colored_label(if worse { BAD } else { WARN }, text);
            }
            for text in engine::support_notes(choice) {
                ui.colored_label(WARN, text);
            }
            let plates: Vec<u32> = choice.results.keys().copied().collect();
            match &self.tested {
                Some(project) => {
                    for text in engine::bottom_notes(&choice.changes, &choice.support, project, &plates) {
                        ui.colored_label(BAD, text);
                    }
                }
                None => {
                    ui.colored_label(WARN, "This run's copy of the project cannot be read, so it was not checked whether supports may fuse to the part.");
                }
            }
            for text in engine::ironing_notes(choice) {
                ui.colored_label(WARN, text);
            }
            for text in report.preset_notes.iter().filter(|_| choice.id != BASE) {
                ui.colored_label(WARN, text);
            }
            for (plate, worse, text) in engine::air_notes(choice, base) {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(if worse { BAD } else { WARN }, text);
                    if ui.small_button("Show").clicked() {
                        self.preview_plate = plate;
                        self.show.air = true;
                        self.camera = Camera { yaw: 0.0, pitch: -89.0, zoom: 1.0 };
                    }
                });
            }
            if report.trials.iter().any(|t| t.choice.id == choice.id) {
                let settings = if report.preset.is_empty() { "your own settings" } else { "the presets you picked" };
                ui.weak(format!("Sliced with {settings} and full support, to compare rotations."));
            } else if let Some(plate) = report.plate_of(&choice.id).filter(|_| self.has_other_plates(run)) {
                ui.weak(format!("Made for plate {plate} only. In a saved project its settings also apply to the other plates, which \
                    were not checked with them, so print only plate {plate} from it."));
            }
        });
    }

    fn has_other_plates(&self, run: &Run) -> bool {
        run.info.plates.len() > 1 || self.project.as_ref().is_some_and(|p| p.plates.len() > 1)
    }

    /// What can be done with the chosen option.
    fn actions(&mut self, ui: &mut egui::Ui, run: &Run, base: &Choice, choice: &Choice) {
        let report = &run.info.report;
        let ready = self.busy.is_none() && run.project_copy().is_file();
        let one = self.plate_shown(report);
        let sliced = match one {
            Some(plate) => choice.results.get(&plate).is_some_and(|o| o.is_ok()),
            None => engine::totals(&choice.results).is_ok(),
        };
        let hits = engine::collides(&choice.results);
        ui.horizontal_wrapped(|ui| {
            self.make_button(ui, run, choice, ready);
            if choice.id == BASE {
                if ui.add_enabled(ready, egui::Button::new("Open original in Orca")).clicked() {
                    self.open_in_orca(&run.info.project);
                }
            } else {
                if ui.add_enabled(ready && sliced && !hits, egui::Button::new("Save as new project..."))
                    .on_hover_text("Includes the rotation shown above.")
                    .on_disabled_hover_text(if hits { "A tool change could hit the print, so this cannot be saved." } else { "Not ready yet." })
                    .clicked()
                {
                    self.save_project(run, choice);
                }
                if let Some(path) = self.saved.get(&choice.id).cloned() {
                    if ui.button("Open in Orca").on_hover_text(path.display().to_string()).clicked() {
                        self.open_in_orca(&path);
                    }
                }
            }
            let which = match one {
                Some(plate) if base.results.len() > 1 => format!("Slice plate {plate} to G-code..."),
                _ if base.results.len() > 1 => "Slice all plates to G-code...".to_string(),
                _ => "Slice to G-code...".to_string(),
            };
            if ui.add_enabled(ready && sliced, egui::Button::new(which))
                .on_hover_text("Slices this option again and saves printable G-code. Nothing is sent to the printer.").clicked()
            {
                self.save_gcode(run, choice);
            }
            self.note_button(ui, run, choice);
        });
    }

    /// Opens the window for noting how a print of this result went, on the plate shown.
    fn note_button(&mut self, ui: &mut egui::Ui, run: &Run, choice: &Choice) {
        let plate = self.preview_plate;
        let stored = self.noted.get(&run.folder).and_then(|n| n.as_ref().ok());
        let count = stored.map(|n| n.on(Some(plate), &choice.id).count());
        // A run still being tested is removed if the test is stopped, and its notes with it.
        let testing = self.busy.as_ref().is_some_and(|b| b.job == Job::Test);
        let sliced = choice.results.get(&plate).is_some_and(|o| o.is_ok());
        let text = match count {
            None | Some(0) => "Note a print...".to_string(),
            Some(n) => format!("Prints noted ({n})..."),
        };
        let why_not = if testing {
            "Wait until the test has finished."
        } else if count.is_none() {
            "The notes of this run cannot be read."
        } else {
            "This could not be sliced, so there is nothing to note."
        };
        if ui.add_enabled(!testing && sliced && count.is_some(), egui::Button::new(text))
            .on_hover_text("Write down how a print of this went. It is kept with this run.")
            .on_disabled_hover_text(why_not)
            .clicked()
        {
            let about = about(&run.info.report, self.tested.as_ref(), choice, plate);
            self.editor = about.map(|a| Editor::new(run.folder.clone(), a));
        }
    }

    /// Marks a result that came loose when it was printed, on this plate or on any.
    fn loose_mark(&self, run: &Run, result: &str, plate: Option<u32>) -> Option<String> {
        loose_mark(self.noted.get(&run.folder)?.as_ref().ok()?, result, plate)
    }

    fn note_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.editor.take() else { return };
        let none = Notes::default();
        let stored = read(&mut self.noted, &editor.folder).as_ref().unwrap_or(&none);
        let step = editor_window(ctx, &mut editor, stored);
        self.editor = match step {
            Some(step) => self.take_step(editor, step),
            None => Some(editor),
        };
    }

    /// Does what was asked for. Gives the editor back if its window stays open.
    fn take_step(&mut self, mut editor: Editor, step: Step) -> Option<Editor> {
        let stored = match &step {
            Step::Close => return None,
            Step::Change(old) => {
                editor.change(old.clone());
                return Some(editor);
            }
            Step::Save => {
                let now = chrono::Local::now().format("%b %-d, %Y  %H:%M").to_string();
                let Some(note) = editor.print(now) else { return Some(editor) };
                self.store_note(&editor.folder, editor.changing.as_ref(), Some(&note))
            }
            Step::Remove(old) => self.store_note(&editor.folder, Some(old), None),
        };
        match (stored, step) {
            (Ok(()), Step::Remove(old)) => editor.removed(&old),
            (Ok(()), _) => return None,
            // The window stays, with what was typed.
            (Err(e), _) => editor.error = Some(e),
        }
        Some(editor)
    }

    fn store_note(&mut self, folder: &Path, old: Option<&Print>, new: Option<&Print>) -> Result<(), String> {
        let stored = notes::replace(folder, old, new)?;
        self.noted.insert(folder.to_path_buf(), Ok(stored));
        Ok(())
    }

    /// Makes the options for a rotation. Not shown for options, or for a rotation that has them.
    fn make_button(&mut self, ui: &mut egui::Ui, run: &Run, choice: &Choice, ready: bool) {
        let (report, plate) = (&run.info.report, self.preview_plate);
        let rotation = report.trials.iter().any(|t| t.choice.id == choice.id) || (choice.id == BASE && !report.made_together());
        if !rotation || report.options(plate, &choice.id).is_some() {
            return;
        }
        let working = Job::Options { plate, rotation: choice.id.clone() };
        if self.busy.as_ref().is_some_and(|b| b.job == working) {
            ui.weak("Making options for this rotation...");
            return;
        }
        let allowed = engine::can_make(report, plate, &choice.id);
        let text = if choice.id == BASE { "Make options without turning" } else { "Make options for this rotation" };
        let ready = ready && self.orca.is_some();
        if ui.add_enabled(ready && allowed.is_ok(), egui::Button::new(RichText::new(text).strong()))
            .on_hover_text("Slices about 20 variations to find Careful, Balanced and Aggressive settings for it.")
            .on_disabled_hover_text(if self.orca.is_none() { "Orca was not found." } else { "Not ready yet." })
            .clicked()
        {
            self.make_options(run, &choice.id);
        }
        if let Err(reason) = allowed {
            ui.colored_label(BAD, reason);
        }
    }

    fn open_in_orca(&mut self, file: &Path) {
        if let Some(orca) = &self.orca {
            if let Err(e) = Command::new(orca).arg(file).spawn() {
                self.fail(format!("Cannot start Orca: {e}"));
            }
        }
    }

    /// Every setting tested on its own, and the options, as numbers.
    fn table(&mut self, ui: &mut egui::Ui, report: &Report) {
        let made = self.made(report);
        let rows: Vec<&Choice> = match made {
            Some(options) => report.base().into_iter().chain(&options.choices).collect(),
            None => report.choices.iter().collect(),
        };
        if rows.len() < 2 {
            return;
        }
        egui::CollapsingHeader::new("Everything tested (click a row to see it above)").default_open(true).show(ui, |ui| {
            self.rows(ui, report, &rows);
        });
        ui.add_space(6.0);
    }

    fn rows(&mut self, ui: &mut egui::Ui, report: &Report, rows: &[&Choice]) {
        let Some(base) = report.base() else { return };
        let old = self.pick(report, base).and_then(Result::ok);
        egui::ScrollArea::horizontal().show(ui, |ui| {
            egui::Grid::new("results").striped(true).spacing([18.0, 5.0]).show(ui, |ui| {
                for title in ["", "Time", "Change", "Supports", "Support filament", "Tower", "Total", "Swaps", "Over air", "Hold", ""] {
                    ui.weak(title);
                }
                ui.end_row();
                for choice in rows.iter().copied() {
                    // Totals only make sense once every plate has been measured.
                    if self.plate_shown(report).is_none() && choice.results.len() < base.results.len() {
                        continue;
                    }
                    let Some(outcome) = self.pick(report, choice) else { continue };
                    let plate = self.plate_shown(report);
                    let loose = self.run.as_ref().and_then(|r| self.loose_mark(r, &choice.id, plate));
                    let name = match loose {
                        Some(_) => RichText::new(format!("{} (came loose)", choice.name)).color(BAD),
                        None => RichText::new(&choice.name),
                    };
                    if ui.selectable_label(self.choice == choice.id, name).clicked() {
                        self.choice = choice.id.clone();
                    }
                    match outcome {
                        Err(e) => {
                            ui.colored_label(BAD, "failed").on_hover_text(e);
                        }
                        Ok(m) => {
                            ui.label(duration(m.seconds));
                            let text = change(m.seconds, old.as_ref().map_or(m.seconds, |b| b.seconds));
                            match text.as_bytes()[0] {
                                b'-' => ui.colored_label(GOOD, text),
                                b'+' => ui.colored_label(BAD, text),
                                _ => ui.weak("-"),
                            };
                            for grams in [m.support_g, m.special_g, m.tower_g, m.total_g] {
                                ui.label(format!("{grams:.1} g"));
                            }
                            ui.label(m.swaps.to_string());
                            match &m.air {
                                None => ui.weak("not checked"),
                                Some(_) if m.droops() => ui.colored_label(WARN, area(m.over_air())),
                                Some(_) => ui.weak("-"),
                            };
                            match (m.hold.first(), m.loose()) {
                                (None, _) => ui.weak("not checked"),
                                (Some(h), None) => ui.label(format!("{:.1}", h.score)),
                                (_, Some(h)) => ui.colored_label(WARN, format!("{:.1}", h.score)),
                            }
                            .on_hover_text("How firmly the least well held part stands. Below 1 it may come loose.");
                            ui.colored_label(BAD, warnings(&m));
                        }
                    }
                    ui.end_row();
                }
            });
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.draw(ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(orca) = &self.orca {
            storage.set_string("orca", orca.to_string_lossy().into_owned());
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(busy) = &self.busy {
            busy.cancel.store(true, Ordering::Relaxed);
            // Wait briefly so running slices are stopped and temporary files removed.
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if matches!(busy.events.recv_timeout(Duration::from_millis(200)), Ok(Event::Finished(_))) {
                    break;
                }
            }
        }
    }
}

impl App {
    fn draw(&mut self, ctx: &egui::Context) {
        self.poll();
        if self.busy.is_some() {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone())) {
            self.open(ctx, &path);
        }
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(6.0);
            self.header(ui);
            ui.add_space(6.0);
        });
        if self.project.is_some() || self.run.is_some() || !self.runs.is_empty() {
            egui::SidePanel::left("side").exact_width(240.0).resizable(false).show(ctx, |ui| {
                ui.add_space(8.0);
                self.side(ui);
            });
        }
        egui::CentralPanel::default().show(ctx, |ui| self.results(ui));
        self.note_window(ctx);
    }
}

/// The suggestion to show first: the middle one if there are several, unless it may droop
/// or come loose where the current settings do not.
fn best_choice(choices: &[Choice], base: Option<&Choice>) -> Option<String> {
    let suggested: Vec<&Choice> = choices.iter().filter(|c| c.suggested).collect();
    let named = |id: &str| suggested.iter().find(|c| c.id.ends_with(id));
    let bad = |c: &Choice| {
        let worse = |b: &Choice| engine::hold_notes(c, b).iter().any(|n| n.0);
        c.results.values().flatten().any(Metrics::droops) || base.is_some_and(worse)
    };
    let pick = named("balanced")
        .into_iter()
        .chain(named("careful"))
        .chain(&suggested)
        .find(|c| !bad(c))
        .or(named("balanced"))
        .or(suggested.first());
    pick.map(|c| c.id.clone())
}

/// The rotation to show first on a plate: the last one options were made for, or the best.
fn first_pick(report: &Report, plate: u32) -> String {
    let made = report.options.iter().rev().find(|o| o.plate == plate).map(|o| o.rotation.clone());
    made.or_else(|| report.best_trial(plate).map(|t| t.choice.id.clone())).unwrap_or(BASE.into())
}

/// The options to choose from. Runs from before 0.6 have one list for all plates.
fn suggestions<'a>(report: &'a Report, made: Option<&'a Options>) -> impl Iterator<Item = &'a Choice> {
    made.map_or(&report.choices, |o| &o.choices).iter().filter(|c| c.suggested)
}

/// How much time the best options save, for the list of runs.
fn gains(report: &Report) -> String {
    let time = |c: Option<&Choice>, plate: Option<u32>| match plate {
        Some(p) => c.and_then(|c| c.results.get(&p)?.as_ref().ok().map(|m| m.seconds)),
        None => c.and_then(|c| engine::totals(&c.results).ok()).map(|m| m.seconds),
    };
    let line = |choices: &[Choice], plate| {
        let best = best_choice(choices, report.base()).and_then(|id| choices.iter().find(|c| c.id == id));
        Some(format!("{} \u{2192} {}", duration(time(report.base(), plate)?), duration(time(best, plate)?)))
    };
    if report.made_together() {
        return line(&report.choices, None).unwrap_or_default();
    }
    let plates: BTreeSet<u32> = report.options.iter().map(|o| o.plate).collect();
    let last = |plate: u32| report.options.iter().rev().find(|o| o.plate == plate);
    let lines = plates.into_iter().filter_map(|p| Some(format!("plate {p}: {}", line(&last(p)?.choices, Some(p))?)));
    lines.collect::<Vec<_>>().join(", ")
}

/// What to call a saved project. Options for one plate say which.
fn file_name(run: &Run, choice: &Choice) -> String {
    let plate = run.info.report.plate_of(&choice.id).map_or(String::new(), |p| format!("-plate{p}"));
    format!("{}{plate}-{}.3mf", run.name(), choice.name.to_lowercase().replace([' ', '(', ')'], "-"))
}

fn read<'a>(noted: &'a mut NoteCache, folder: &Path) -> &'a Result<Notes, String> {
    noted.entry(folder.to_path_buf()).or_insert_with(|| notes::load(folder))
}

/// What the list of runs says about a run's notes, and the color if it is worth one.
fn noted_line(notes: &Result<Notes, String>) -> Option<(String, Option<Color32>)> {
    let Ok(notes) = notes else { return Some(("notes cannot be read".into(), Some(WARN))) };
    let loose = notes.prints().filter(|p| p.went == Went::Loose).count();
    let all = match notes.len() {
        0 => return None,
        1 => "1 print noted".to_string(),
        n => format!("{n} prints noted"),
    };
    Some(match loose {
        0 => (all, None),
        n => (format!("{all}, {n} came loose"), Some(BAD)),
    })
}

fn delete_question(notes: &Result<Notes, String>) -> String {
    match notes.as_ref().map(Notes::len) {
        Ok(0) => "Delete this run?".into(),
        Ok(1) => "Delete this run and its note?".into(),
        Ok(n) => format!("Delete this run and its {n} notes?"),
        Err(_) => "Delete this run and its notes?".into(),
    }
}

fn loose_mark(notes: &Notes, result: &str, plate: Option<u32>) -> Option<String> {
    let loose = notes.on(plate, result).filter(|p| p.went == Went::Loose);
    let plates: Vec<u32> = loose.map(|p| p.about.plate).collect::<BTreeSet<_>>().into_iter().collect();
    match (plates.is_empty(), plate) {
        (true, _) => None,
        (false, Some(_)) => Some("came loose when printed".into()),
        (false, None) => Some(format!("{} came loose when printed", plate_list(&plates))),
    }
}

fn went_color(went: Went) -> Color32 {
    match went {
        Went::Well => GOOD,
        Went::Loose => BAD,
        Went::Flawed | Went::Failed => WARN,
    }
}

/// One line for each print of a result: those that came loose first, then the newest.
fn print_lines(ui: &mut egui::Ui, notes: &Notes, plate: Option<u32>, result: &str) {
    let mut prints: Vec<&Print> = notes.on(plate, result).rev().collect();
    prints.sort_by_key(|p| p.went != Went::Loose);
    for p in prints {
        let which = if plate.is_none() { format!("Plate {}. ", p.about.plate) } else { String::new() };
        let said = p.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let said = if said.is_empty() { said } else { format!(": {said}") };
        let line = format!("{which}{}, noted {}{said}", p.went.label(), p.made);
        // A line cut short shows all of itself on hover.
        ui.add(egui::Label::new(RichText::new(line).color(went_color(p.went))).truncate());
    }
    if notes.unreadable() > 0 {
        ui.colored_label(WARN, format!("{} of this run's notes cannot be read. They are kept in the file as they are.", notes.unreadable()));
    }
}

/// What was printed and what the app predicted for it, to keep with a note. None if it was not sliced.
fn about(report: &Report, tested: Option<&Project>, choice: &Choice, plate: u32) -> Option<About> {
    let m = choice.results.get(&plate)?.as_ref().ok()?;
    let mut warnings = faults(m);
    if m.air.is_none() {
        warnings.push("not checked for parts over air".into());
    }
    if m.not_ironed {
        warnings.push("support ironing left out".into());
    }
    match tested {
        None => warnings.push("not checked whether supports may fuse".into()),
        Some(p) if !engine::bottom_notes(&choice.changes, &choice.support, p, &[plate]).is_empty() => {
            warnings.push("supports may fuse to the part".into());
        }
        Some(_) => {}
    }
    if choice.id != BASE {
        warnings.extend(report.preset_notes.iter().cloned());
    }
    Some(About { plate, result: choice.id.clone(), name: choice.name.clone(), hold: m.hold.clone(), warnings })
}

/// The window a print is noted in. Gives what the user asked for.
fn editor_window(ctx: &egui::Context, editor: &mut Editor, notes: &Notes) -> Option<Step> {
    let mut step = None;
    let window = egui::Modal::new(egui::Id::new("print note")).show(ctx, |ui| {
        ui.set_width(NOTE_WIDTH);
        ui.heading("How did it print?");
        ui.label(format!("Plate {}, {}", editor.about.plate, editor.about.name));
        ui.add_space(6.0);
        earlier_prints(ui, editor, notes, &mut step);
        ui.strong(if editor.changing.is_some() { "Change this note" } else { "A new print" });
        for went in Went::ALL {
            let button = ui.radio_value(&mut editor.went, Some(went), went.label());
            if went == Went::Flawed {
                button.on_hover_text("Such as rough undersides, or supports that were hard to remove.");
            }
        }
        egui::ScrollArea::vertical().id_salt("note text").max_height(TEXT_HEIGHT).show(ui, |ui| {
            ui.add(egui::TextEdit::multiline(&mut editor.text).desired_rows(4).desired_width(f32::INFINITY)
                .hint_text("What you saw. This can be left empty."));
        });
        ui.add(egui::Label::new(RichText::new("Kept with this run. It does not change any score or option.").small().weak()).wrap());
        if let Some(error) = &editor.error {
            ui.colored_label(BAD, error);
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(editor.went.is_some(), egui::Button::new("Save note"))
                .on_disabled_hover_text("Pick how it went first.").clicked()
            {
                step = Some(Step::Save);
            }
            if ui.button("Cancel").clicked() {
                step = Some(Step::Close);
            }
        });
    });
    // A click beside the window or Esc must not throw away what was typed.
    if window.should_close() && editor.untouched() {
        step = Some(Step::Close);
    }
    step
}

/// The notes already written on this result, each of which can be changed or removed.
fn earlier_prints(ui: &mut egui::Ui, editor: &mut Editor, notes: &Notes, step: &mut Option<Step>) {
    let about = &editor.about;
    let prints: Vec<&Print> = notes.on(Some(about.plate), &about.result).rev().collect();
    if prints.is_empty() {
        return;
    }
    let untouched = editor.untouched();
    egui::ScrollArea::vertical().id_salt("earlier prints").max_height(EARLIER_HEIGHT).show(ui, |ui| {
        for p in prints {
            ui.colored_label(went_color(p.went), format!("{}, noted {}", p.went.label(), p.made));
            if !p.text.is_empty() {
                ui.add(egui::Label::new(&p.text).wrap());
            }
            ui.horizontal(|ui| {
                if editor.removing.as_ref().is_some_and(|r| r.same(p)) {
                    ui.weak("Remove this note?");
                    if ui.small_button("Remove").clicked() {
                        *step = Some(Step::Remove(p.clone()));
                    }
                    if ui.small_button("Keep").clicked() {
                        editor.removing = None;
                    }
                    return;
                }
                if ui.add_enabled(untouched, egui::Button::new("Change").small())
                    .on_disabled_hover_text("Save or cancel what you typed first.").clicked()
                {
                    *step = Some(Step::Change(p.clone()));
                }
                if ui.small_button("Remove").clicked() {
                    editor.removing = Some(p.clone());
                }
            });
            ui.add_space(4.0);
        }
    });
    ui.separator();
}

/// What is wrong with a result, in a few words each, worst first.
fn faults(m: &Metrics) -> Vec<String> {
    let mut list: Vec<String> = m.warnings.iter().map(|w| w.text().to_string()).collect();
    if m.loose().is_some() {
        list.push("may come loose".into());
    } else if m.on_supports().next().is_some() {
        list.push("stands on supports only".into());
    }
    if m.droops() {
        list.push(format!("{} over air", area(m.over_air())));
    }
    list
}

fn problems(m: &Metrics) -> (String, Color32) {
    let color = if m.warnings.is_empty() { WARN } else { BAD };
    (faults(m).join(", "), color)
}

/// What turning around two axes does, for the person choosing it.
const TILT_HELP: &str = "Tilts the part around two axes at once, and lays it on its flat sides, instead of turning it \
    around one axis at a time. Harder to repeat in Orca.";

/// What picking an axis does, for the person choosing it.
fn axis_help(axis: Axis) -> String {
    let limit = match axis {
        Axis::Z => "The part keeps standing the same way, so this changes little about how firmly it stands.",
        _ => "A flat side at an angle in between is not tried.",
    };
    format!("Slices every {AXIS_STEP}\u{b0} around {}, {AXIS_TURNS} rotations of each plate. {limit} \
        Pick several axes to try each on its own and see the {} best of them all.", axis.label(), engine::TOP)
}

/// What a stored run looked at, in a few words. Older runs do not say which axes.
fn tested(info: &store::Info) -> String {
    let around = info.report.turning.map_or(String::new(), |t| format!(", around {}", t.label()));
    let preset = if info.report.preset.is_empty() { String::new() } else { format!(", {}", info.report.preset.text()) };
    format!("{}{around}{preset}", plate_list(&info.plates))
}

/// The choice to leave a setting alone, with the value it has in the project if that is known.
fn as_in_project(value: Option<String>) -> String {
    value.map_or("As in project".into(), |v| format!("As in project ({v})"))
}

/// Which filament touches the part, with its color.
fn interface_choice(ui: &mut egui::Ui, project: &Project, picked: &mut Preset) {
    ui.strong("Support interface filament");
    let now = project.number("support_interface_filament").map(|n| if n == 0.0 { "the part's own".into() } else { n.to_string() });
    ui.radio_value(&mut picked.interface, None, as_in_project(now));
    for f in project.filaments() {
        ui.horizontal(|ui| {
            let support = if f.support { ", for supports" } else { "" };
            ui.radio_value(&mut picked.interface, Some(f.number), format!("{}: {}{support}", f.number, f.kind)).on_hover_text(&f.name);
            if let Ok(color) = Color32::from_hex(&f.color) {
                let (area, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
                ui.painter().rect(area, 2.0, color, ui.visuals().widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
            }
        });
    }
}

/// How far supports stay from the part.
fn gap_choice(ui: &mut egui::Ui, project: &Project, picked: &mut Preset) {
    ui.strong("Between support and part");
    let now = project.number("support_top_z_distance").map(|mm| format!("{mm} mm"));
    ui.radio_value(&mut picked.gap, None, as_in_project(now));
    for gap in Gap::ALL {
        let help = match gap {
            Gap::Zero => "No gap above or below supports, and no space between the interface lines. Gives the smoothest undersides, \
                but only comes off cleanly with support filament.",
            Gap::Break => "For supports in the same plastic as the part. They break off, and leave rougher undersides.",
        };
        ui.radio_value(&mut picked.gap, Some(gap), gap.label()).on_hover_text(help);
    }
}

fn layer_choice(ui: &mut egui::Ui, project: &Project, picked: &mut Preset) {
    ui.strong("Layer height");
    let now = project.number("layer_height").map(|mm| format!("{mm} mm"));
    ui.radio_value(&mut picked.layer, None, as_in_project(now));
    ui.horizontal_wrapped(|ui| {
        for height in preset::layer_heights(project) {
            ui.radio_value(&mut picked.layer, Some(height), format!("{height:.2}"));
        }
    });
}

/// The tiles under each title: the `top` rotations, then the rest grouped by how they were found.
/// None is the plate as it stands now, which shares its row with Orca's single suggestion.
fn tile_rows<'a>(trials: &[&'a Trial], top: &[&'a Trial]) -> Vec<(String, Vec<Option<&'a Trial>>)> {
    let mut rows = vec![("As placed now".to_string(), vec![None])];
    if !top.is_empty() {
        let title = if top.len() == 1 { "The best one".into() } else { format!("The {} best, those with a hold of 1 or more first", top.len()) };
        rows.push((title, top.iter().map(|t| Some(*t)).collect()));
    }
    let trials: Vec<&Trial> = trials.iter().copied().filter(|t| !top.iter().any(|b| b.choice.id == t.choice.id)).collect();
    let mut sources: Vec<Source> = Vec::new();
    for source in trials.iter().map(|t| t.source) {
        if !sources.contains(&source) {
            sources.push(source);
        }
    }
    for source in sources {
        let tiles = trials.iter().filter(|t| t.source == source).map(|t| Some(*t));
        if source == Source::Slicer {
            rows[0].0 = "As placed now, and as Orca suggests".into();
            rows[0].1.extend(tiles);
        } else {
            let rest = if top.is_empty() { "" } else { ", the others" };
            rows.push((format!("{}{rest}", source.label()), tiles.collect()));
        }
    }
    rows
}

/// The one thing to know about a rotation: what is wrong with it, or how firmly it stands.
fn trial_verdict(m: &Metrics, role: Option<&str>) -> RichText {
    // Rounded down, so that just under the limit does not read as the limit.
    let hold = m.hold.first().map_or(String::new(), |h| format!("hold {:.2}", (h.score * 100.0 + 1e-6).floor() / 100.0));
    let (text, color) = if !m.warnings.is_empty() {
        (warnings(m), BAD)
    } else if m.droops() {
        (format!("{hold}, {} over air", area(m.over_air())), WARN)
    } else if m.loose().is_some() {
        (format!("{hold}, may come loose"), if m.hold[0].score < SHAKY { BAD } else { WARN })
    } else if m.on_supports().next().is_some() {
        (format!("{hold}, on supports only"), WARN)
    } else {
        (hold, GOOD)
    };
    RichText::new(role.map_or(text.clone(), |r| format!("{text}, {r}"))).small().color(color)
}

/// The angles of every part, and the numbers that do not fit in a tile.
fn trial_details(trial: &Trial) -> String {
    let mut lines: Vec<String> = match &trial.choice.turns[..] {
        [_] => vec!["Turn the part in this order: around X, then Y, then Z.".into()],
        many => many.iter().enumerate().map(|(i, r)| format!("Part {}: {}", i + 1, engine::angles(r))).collect(),
    };
    match trial.choice.results.get(&trial.plate) {
        Some(Ok(m)) => {
            lines.push(format!("{:.1} g supports, {:.0} mm\u{b2} over air", m.support_g, m.over_air()));
            lines.extend(m.hold.iter().map(|h| {
                format!("{}: {:.0} mm tall, {:.0} mm\u{b2} on the bed, hold {:.2}", h.name(), h.height, h.foot, h.score)
            }));
        }
        Some(Err(e)) => lines.push(e.clone()),
        None => {}
    }
    lines.join("\n")
}

fn warnings(m: &Metrics) -> String {
    m.warnings.iter().map(|w| w.text()).collect::<Vec<_>>().join(", ")
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn texture(ctx: &egui::Context, name: &str, image: image::DynamicImage) -> TextureHandle {
    let image = image.to_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    ctx.load_texture(name, egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()), Default::default())
}

/// egui's built-in fonts have no Chinese, Japanese or Korean; borrow one from the system.
fn load_system_font(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simsun.ttc",
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    ];
    let Some(data) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else { return };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("system".into(), Arc::new(egui::FontData::from_owned(data)));
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts.families.entry(family).or_default().push("system".into());
    }
    ctx.set_fonts(fonts);
}

/// Drives the real interface without a window or mouse.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::air::{Air, Spot};
    use crate::hold::Hold;
    use crate::engine::Tweak;
    use crate::orient::{Axes, Rotation};
    use crate::project::sample;
    use crate::preview::{Builder, Layer};
    use egui::{pos2, Event as Input, PointerButton, Pos2, RawInput, Rect, Shape};

    struct Screen {
        ctx: egui::Context,
        app: App,
        texts: Vec<(String, Rect)>,
        /// Taller than a real window where a test needs what is further down.
        height: f32,
        _store: tempfile::TempDir,
    }

    impl Screen {
        fn frame(&mut self, events: Vec<Input>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1240.0, self.height))),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let output = self.ctx.run(input, |ctx| app.draw(ctx));
            self.texts = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
                    _ => None,
                })
                .collect();
        }

        fn find(&self, text: &str) -> Option<Pos2> {
            self.texts.iter().find(|t| t.0 == text).map(|t| t.1.center())
        }

        fn click_at(&mut self, pos: Pos2) {
            let button = |pressed| Input::PointerButton {
                pos, button: PointerButton::Primary, pressed, modifiers: Default::default(),
            };
            self.frame(vec![Input::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.frame(vec![]);
        }

        fn click(&mut self, text: &str) {
            let pos = self.find(text).unwrap_or_else(|| panic!("{text:?} is not on screen: {:?}", self.texts));
            self.click_at(pos);
        }

        /// The cards are drawn below the pictures, which can have the same title.
        fn click_card(&mut self, name: &str) {
            let pos = self.texts.iter().rfind(|t| t.0 == name).expect("no such card").1.center();
            self.click_at(pos);
        }
    }

    /// One stored run of two plates, with a "Balanced" suggestion that turns plate 1.
    fn screen() -> Screen {
        let store = tempfile::tempdir().unwrap();
        let folder = store.path().join("run");
        std::fs::create_dir(&folder).unwrap();
        for key in ["base-1", "base-2", "best-1", "best-2"] {
            let mut b = Builder::default();
            b.line(Layer::Model, [0.0, 0.0], [20.0, 5.0], 1.0);
            b.line(Layer::Interface, [0.0, 0.0], [20.0, 5.0], 0.8);
            b.finish().save(&store::preview_path(&folder, key)).unwrap();
        }
        let choice = |id: &str, name: &str, hours: f64| Choice {
            id: id.into(), name: name.into(), suggested: id != BASE, tweaks: vec![], changes: vec![], rotate: vec![], support: Default::default(), own_filament: vec![], sturdy: false, turns: vec![],
            results: [1, 2].map(|p| (p, Ok(Metrics { seconds: hours * 3600.0, ..Default::default() }))).into(),
            previews: [1, 2].map(|p| (p, format!("{id}-{p}"))).into(),
        };
        let mut best = choice("best", "Balanced", 1.0);
        best.rotate = vec![1];
        best.tweaks = vec![Tweak { name: "Prime volume 30".into(), note: "note".into(), risk: Risk::Medium }];
        let report = Report { choices: vec![choice(BASE, "Current settings", 2.0), best], ..Default::default() };
        let info = store::Info {
            project: store.path().join("helmet.3mf"), created: "today".into(), plates: vec![1, 2], report,
        };
        let run = Run { folder, info };
        std::fs::write(run.project_copy(), b"").unwrap();
        run.save().unwrap();
        let mut s = Screen { ctx: Default::default(), app: App::with(vec![run], None), texts: vec![], height: 900.0, _store: store };
        s.frame(vec![]);
        s.frame(vec![]);
        s
    }

    #[test]
    fn past_run_opens_with_its_pictures() {
        let mut s = screen();
        assert!(s.app.run.is_none());
        s.click("helmet");
        assert!(s.app.run.is_some());
        assert_eq!(s.app.choice, "best");
        assert!(s.find("Balanced, rotated").is_some() && s.find("no preview").is_none());
        assert!(s.app.pictures.drawn.contains_key("left-") && s.app.pictures.drawn.contains_key("right-"));
    }

    #[test]
    fn cards_and_plates_change_the_preview() {
        let mut s = screen();
        s.click("helmet");
        s.click_card("Current");
        assert_eq!(s.app.choice, BASE);
        s.click("Balanced");
        assert_eq!(s.app.choice, "best");
        assert_eq!(s.app.view, None);
        s.click("Plate 2");
        assert_eq!((s.app.view, s.app.preview_plate), (Some(2), 2));
        assert!(s.find("Balanced, rotated").is_none(), "plate 2 is not turned");
        s.click("All plates");
        assert_eq!(s.app.view, None);
    }

    #[test]
    fn unsupported_areas_are_pointed_out() {
        let mut s = screen();
        s.click("helmet");
        let old = |s: &Screen| s.texts.iter().any(|t| t.0.starts_with("This run is from before"));
        assert!(old(&s), "runs without the check say so");
        s.app.view = Some(1);
        for choice in &mut s.app.run.as_mut().unwrap().info.report.choices {
            let droops = choice.id != BASE;
            for (plate, m) in &mut choice.results {
                let spot = Spot { z: 8.5, area: 35.0, reach: 3.0, ..Default::default() };
                let air = if droops && *plate == 2 { Air { area: 35.0, reach: 3.0, spots: vec![spot] } } else { Air::default() };
                let m = m.as_mut().unwrap();
                m.air = Some(air);
                let score = if droops && *plate == 1 { 0.25 } else { 1.4 };
                m.hold = vec![Hold { part: "helmet.stl id:3 copy 0".into(), score, foot: 39.0, height: 54.8, own: None }];
            }
            if droops {
                let set = |key: &str| vec![(key.to_string(), "0".to_string())];
                choice.support = [(1, set("support_critical_regions_only")), (2, set("support_filament"))].into();
                choice.own_filament = vec![2];
            }
        }
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(!old(&s) && s.find("Adds support on plate 1.").is_some(), "{:?}", s.texts);
        assert!(s.find("No support filament on plate 2, to save swaps.").is_some() && s.find("may come loose").is_some());
        assert!(s.find("Plate 1: helmet.stl is 55 mm tall with only 39 mm\u{b2} of its own on the bed, so it may come loose.").is_some());
        assert!(s.find("Plate 2: about 35 mm\u{b2} prints over air and may droop, worst at 8.5 mm height.").is_some(), "{:?}", s.texts);
        assert_eq!(s.app.preview_plate, 1);
        s.click("Show");
        assert_eq!((s.app.preview_plate, s.app.camera.pitch), (2, -89.0));

        // An option that droops is not the one to show first when another does not.
        let mut report = s.app.run.as_ref().unwrap().info.report.clone();
        report.choices[1].id = "balanced".into();
        let best = |r: &Report| best_choice(&r.choices, r.base()).unwrap();
        assert_eq!(best(&report), "balanced");
        let mut careful = report.choices[1].clone();
        careful.id = "careful".into();
        careful.results = report.choices[0].results.clone();
        report.choices.push(careful);
        assert_eq!(best(&report), "careful");
        assert!(best_choice(&report.choices[..1], report.base()).is_none());
    }

    /// A run with two rotations of plate 1, one shaky and one sturdy, and no options yet.
    fn screen_with_rotations() -> Screen {
        let mut s = screen();
        s.click("helmet");
        let report = &mut s.app.run.as_mut().unwrap().info.report;
        report.choices.truncate(1);
        for (n, (x, score)) in [(270.0, SHAKY - 0.01), (90.0, 1.4)].into_iter().enumerate() {
            let hold = vec![Hold { part: "helmet".into(), score, foot: 19.0, height: 67.0, own: None }];
            let turn = Rotation { item: 0, transform: String::new(), angles: [x, 0.0, 0.0] };
            let metrics = Metrics { seconds: 5400.0, hold, air: Some(Air::default()), ..Default::default() };
            let id = format!("rotation{n}a-1");
            let choice = Choice {
                id: id.clone(), name: engine::angles(&turn), suggested: false, rotate: vec![1], turns: vec![turn],
                results: [(1, Ok(metrics))].into(), previews: [(1, "best-1".to_string())].into(), ..report.choices[0].clone()
            };
            report.trials.push(Trial { plate: 1, source: Source::Step(90), choice });
        }
        report.sturdy_rotations.insert(1, report.trials[1].choice.turns.clone());
        report.rotations = report.sturdy_rotations.clone();
        let report = report.clone();
        s.app.show_first_plate(&report);
        s.height = 1400.0;
        s.frame(vec![]);
        s.frame(vec![]);
        s
    }

    #[test]
    fn every_rotation_tried_is_shown_with_its_verdict() {
        let s = screen_with_rotations();
        assert!(s.find("Steps of 90\u{b0} around X and Y").is_some(), "{:?}", s.texts);
        assert!(s.find("X 270\u{b0} Y 0\u{b0} Z 0\u{b0}").is_some() && s.find("hold 0.49, may come loose").is_some());
        assert!(s.find("hold 1.40, best rotation").is_some() && s.find("As placed now").is_some());
        let mut plain = screen();
        plain.click("helmet");
        assert!(!plain.texts.iter().any(|t| t.0.starts_with("Rotations tried")), "older runs have none");
    }

    #[test]
    fn supports_that_may_fuse_below_show_for_the_run_that_was_tested() {
        let mut s = screen_with_rotations();
        let shown = |s: &mut Screen| {
            s.frame(vec![]);
            s.frame(vec![]);
            s.texts.iter().any(|t| t.0.starts_with("Plate 1: supports that stand on"))
        };
        s.app.choice = BASE.into();
        assert!(!shown(&mut s) && s.texts.iter().any(|t| t.0.starts_with("This run's copy of the project cannot be read")));
        // A run from before this was checked: nothing about it is stored, only the project.
        let mut run = s.app.run.clone().unwrap();
        let bare = r#"{"enable_support": "1", "support_interface_bottom_layers": "0", "support_bottom_z_distance": "0"}"#;
        let file = crate::project::sample::write(&run.folder, bare, "", &[]);
        std::fs::rename(file, run.project_copy()).unwrap();
        s.app.tested = None;
        s.app.set_run(run.clone());
        assert!(shown(&mut s), "{:?}", s.texts);
        let gap = vec![(crate::preset::BOTTOM_GAP.to_string(), "0.2".to_string())];
        run.info.report.choices[0].changes = gap;
        s.app.set_run(run);
        assert!(!shown(&mut s), "this option leaves a gap");
        s.app.clear_results();
        assert!(s.app.tested.is_none());
    }

    #[test]
    fn ironing_that_was_left_out_shows_with_what_was_sliced() {
        let mut s = screen_with_rotations();
        let shown = |s: &Screen| s.texts.iter().any(|t| t.0.starts_with("Plate 1: support ironing is on"));
        assert!(!shown(&s));
        for choice in &mut s.app.run.as_mut().unwrap().info.report.choices {
            choice.results.get_mut(&1).unwrap().as_mut().unwrap().not_ironed = true;
        }
        s.app.choice = BASE.into();
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(shown(&s), "{:?}", s.texts);
    }

    const SHAKY_TILE: &str = "X 270\u{b0} Y 0\u{b0} Z 0\u{b0}";

    /// Stores options for a rotation of plate 1, as the engine does.
    fn add_options(s: &mut Screen, rotation: &str, names: &[&str]) {
        let report = &mut s.app.run.as_mut().unwrap().info.report;
        let option = |name: &&str| {
            let id = format!("{rotation}-{}", name.to_lowercase());
            let metrics = Metrics { seconds: 1800.0, ..Default::default() };
            Choice { id, name: name.to_string(), suggested: true, results: [(1, Ok(metrics))].into(), ..report.choice(rotation).unwrap().clone() }
        };
        let choices = names.iter().map(option).collect();
        report.options.push(Options { plate: 1, rotation: rotation.into(), choices });
    }

    #[test]
    fn a_rotation_can_be_compared_until_another_plate_is_shown() {
        let mut s = screen_with_rotations();
        assert_eq!(s.app.choice, "rotation1a-1", "starts with the best one");
        s.click(SHAKY_TILE);
        assert_eq!(s.app.choice, "rotation0a-1");
        assert!(s.find(&format!("{SHAKY_TILE}, rotated")).is_some());
        assert!(s.texts.iter().any(|t| t.0.starts_with("Plate 1: helmet is 67 mm tall")), "{:?}", s.texts);
        assert!(s.find("Slice plate 1 to G-code...").is_some());
        s.click("Plate 2");
        assert_eq!(s.app.choice, BASE);
        assert!(!s.texts.iter().any(|t| t.0.starts_with("Rotations tried")), "plate 2 has none");
        s.click("Plate 1");
        assert_eq!(s.app.choice, "rotation0a-1", "the pick is remembered");
    }

    #[test]
    fn the_preview_stays_in_place_while_the_rotations_scroll() {
        let mut s = screen_with_rotations();
        s.height = 700.0;
        s.frame(vec![]);
        s.frame(vec![]);
        let button = "Make options for this rotation";
        let (title, action) = (s.find("Current").unwrap(), s.find(button).unwrap());
        let tile = s.find("As placed now").unwrap();
        for _ in 0..20 {
            let wheel = Input::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -40.0), modifiers: Default::default() };
            s.frame(vec![Input::PointerMoved(tile), wheel]);
        }
        assert!(s.find("As placed now").is_none_or(|p| p.y < tile.y - 100.0), "the rotations scrolled");
        assert_eq!((s.find("Current"), s.find(button)), (Some(title), Some(action)));
    }

    #[test]
    fn options_appear_only_for_the_rotation_they_were_made_for() {
        let mut s = screen_with_rotations();
        assert!(s.find("Balanced").is_none() && s.find("Make options for this rotation").is_some());
        s.app.pick_rotation("rotation1a-1");
        add_options(&mut s, "rotation0a-1", &["Careful", "Balanced"]);
        s.frame(vec![]);
        assert!(s.find("Balanced").is_none(), "another rotation is picked");
        s.click(&format!("{SHAKY_TILE} (has options)"));
        assert_eq!(s.app.choice, "rotation0a-1", "the rotation itself is shown first");
        assert!(s.find("Balanced").is_some() && s.find("Make options for this rotation").is_none());
        s.click("Balanced");
        assert_eq!(s.app.choice, "rotation0a-1-balanced");
        assert!(s.find("Slice plate 1 to G-code...").is_some());
        assert!(s.texts.iter().any(|t| t.0.starts_with("Made for plate 1 only.")));
        s.click_card("Current"); // the options stay
        assert!(s.app.choice == BASE && s.find("Balanced").is_some());
        let run = s.app.run.clone().unwrap();
        let option = run.info.report.choice("rotation0a-1-balanced").unwrap();
        assert_eq!(file_name(&run, option), "helmet-plate1-balanced.3mf");
        assert_eq!(gains(&run.info.report), "plate 1: 2h00m \u{2192} 30m");
    }

    #[test]
    fn a_rotation_without_better_options_says_so() {
        let mut s = screen_with_rotations();
        add_options(&mut s, "rotation1a-1", &[]);
        s.frame(vec![]);
        assert!(s.texts.iter().any(|t| t.0.starts_with("Nothing tested was a worthwhile improvement for X 90")), "{:?}", s.texts);
        assert_eq!(gains(&s.app.run.as_ref().unwrap().info.report), "");
    }

    #[test]
    fn finished_options_are_shown_unless_the_user_moved_on() {
        let done = |s: &mut Screen| {
            let job = Job::Options { plate: 1, rotation: "rotation1a-1".into() };
            s.app.work(job, |_, events| events.send(Event::Finished(Ok(String::new()))).unwrap());
            add_options(s, "rotation1a-1", &["Balanced"]);
            s.frame(vec![]);
            s.frame(vec![]);
        };
        let mut s = screen_with_rotations();
        done(&mut s);
        assert_eq!((s.app.choice.as_str(), s.app.message.is_none()), ("rotation1a-1-balanced", true));
        let mut s = screen_with_rotations();
        s.click(SHAKY_TILE);
        done(&mut s);
        assert_eq!(s.app.choice, "rotation0a-1");
        assert!(s.app.message.as_ref().unwrap().1.contains("are ready"));
    }

    #[test]
    fn stopping_the_options_keeps_the_run() {
        let mut s = screen_with_rotations();
        let stop = |s: &mut Screen, job| {
            s.app.work(job, |_, events| events.send(Event::Finished(Err("Stopped.".into()))).unwrap());
            s.frame(vec![]);
        };
        stop(&mut s, Job::Options { plate: 1, rotation: "rotation1a-1".into() });
        assert!(s.app.run.is_some() && s.app.choice == "rotation1a-1");
        stop(&mut s, Job::Test);
        assert!(s.app.run.is_none(), "an unfinished test is not kept");
    }

    #[test]
    fn older_runs_keep_their_options_for_all_plates() {
        let mut s = screen();
        s.click("helmet");
        assert!(s.find("Totals for:").is_some() && s.find("Slice all plates to G-code...").is_some());
        s.click_card("Current");
        assert!(s.app.choice == BASE && s.find("Make options without turning").is_none());
        let new = screen_with_rotations();
        assert!(new.find("Totals for:").is_none());
    }

    #[test]
    fn tiles_are_grouped_by_how_they_were_found() {
        let report = screen_with_rotations().app.run.unwrap().info.report;
        let with = |source| Trial { source, ..report.trials[0].clone() };
        let trials = [with(Source::Flat), with(Source::Slicer), with(Source::Step(90)), with(Source::Flat)];
        let rows = tile_rows(&trials.iter().collect::<Vec<_>>(), &[]);
        let sizes: Vec<(&str, usize)> = rows.iter().map(|r| (r.0.as_str(), r.1.len())).collect();
        assert_eq!(sizes, [("As placed now, and as Orca suggests", 2), ("On a flat side", 2), ("Steps of 90\u{b0} around X and Y", 1)]);
        assert!(rows[0].1[0].is_none());
        assert_eq!(tile_rows(&[], &[]).len(), 1);
    }

    #[test]
    fn the_best_around_one_axis_come_first() {
        let mut s = screen_with_rotations();
        let report = &mut s.app.run.as_mut().unwrap().info.report;
        report.turning = Some(Turning::default());
        for t in &mut report.trials {
            t.source = Source::Around(Axis::X);
        }
        let trials: Vec<&Trial> = report.trials.iter().collect();
        let rows = tile_rows(&trials, &report.top(1));
        let ids: Vec<(&str, Vec<&str>)> = rows[1..].iter()
            .map(|r| (r.0.as_str(), r.1.iter().map(|t| t.unwrap().choice.id.as_str()).collect())).collect();
        assert_eq!(ids, [("The best one", vec!["rotation1a-1"]), ("Steps of 15\u{b0} around X, the others", vec!["rotation0a-1"])]);
        s.frame(vec![]);
        assert!(s.find("The best one").is_some() && s.find(SHAKY_TILE).is_some(), "{:?}", s.texts);
    }

    const TWO_FILAMENTS: &str = r##"{"enable_support": "1", "support_interface_filament": "2", "support_top_z_distance": "0",
        "layer_height": "0.12", "nozzle_diameter": ["0.4"], "filament_type": ["PLA", "PLA"], "filament_is_support": ["0", "1"],
        "filament_colour": ["#F0BE02", "wrong"]}"##;

    #[test]
    fn presets_are_picked_in_their_own_tab() {
        let mut s = screen();
        s.click("Options");
        assert!(s.find("Open a project to see its options.").is_some());
        s.app.project = Some(sample::project(TWO_FILAMENTS));
        s.frame(vec![]);
        for now in ["As in project (2)", "As in project (0 mm)", "As in project (0.12 mm)"] {
            assert!(s.find(now).is_some(), "{now}: {:?}", s.texts);
        }
        assert!(s.app.preset.is_empty() && s.find("3: PLA").is_none(), "only the filaments of the project");
        let warned = |s: &Screen| s.texts.iter().any(|t| t.0.contains("may fuse"));
        s.click("2: PLA, for supports");
        assert!(s.app.preset.interface == Some(2) && !warned(&s));
        s.click("1: PLA");
        assert!(s.app.preset.interface == Some(1) && warned(&s));
        s.click("0.2 mm gap");
        assert!(s.app.preset.gap == Some(Gap::Break) && !warned(&s));
        s.click("Z=0");
        s.click("0.16");
        assert_eq!(s.app.preset, Preset { interface: Some(1), gap: Some(Gap::Zero), layer: Some(0.16) });
        s.click("Plates");
        assert!(s.find("With interface filament 1, Z=0, 0.16 mm layers").is_some(), "{:?}", s.texts);
        s.click("Options");
        for now in ["As in project (2)", "As in project (0 mm)", "As in project (0.12 mm)"] {
            s.click(now);
        }
        assert!(s.app.preset.is_empty());
    }

    #[test]
    fn presets_show_with_their_run_and_not_in_another_project() {
        let mut s = screen_with_rotations();
        let picked = Preset { interface: Some(1), gap: Some(Gap::Zero), layer: None };
        let mut run = s.app.run.clone().unwrap();
        run.info.report.preset = picked;
        run.info.report.preset_notes = vec!["Supports may fuse.".into()];
        assert_eq!(tested(&run.info), "plates 1, 2, interface filament 1, Z=0");
        let ctx = s.ctx.clone();
        s.app.recall(&ctx, run);
        assert_eq!(s.app.preset, picked, "so that testing again repeats the run");
        s.frame(vec![]);
        s.frame(vec![]);
        let shown = |s: &Screen| s.find("With interface filament 1, Z=0.").is_some() && s.find("Supports may fuse.").is_some();
        assert!(shown(&s), "{:?}", s.texts);
        s.app.choice = BASE.into();
        s.frame(vec![]);
        assert!(!shown(&s), "the current settings do not have them");

        s.app.project = Some(sample::project(TWO_FILAMENTS));
        let other = |s: &Screen| s.texts.iter().any(|t| t.0.starts_with("The results shown were made with other options"));
        s.click("Options");
        assert!(!other(&s));
        s.click("0.2 mm gap");
        assert!(other(&s));

        let folder = tempfile::tempdir().unwrap();
        s.app.open(&ctx, &sample::write(folder.path(), TWO_FILAMENTS, "", &[]));
        assert!(s.app.project.is_some() && s.app.preset.is_empty());
    }

    #[test]
    fn axes_can_be_picked_together_and_are_shown_with_the_run() {
        let mut s = screen();
        s.click("helmet");
        s.app.project = Some(sample::project("{}"));
        s.click("Plates");
        assert_eq!(s.app.turning, Turning::default(), "one axis unless asked");
        let around = |list: &[Axis]| Turning::Around(Axes::of(list));
        let [x, y, z] = Axis::ALL;
        let both = "or X and Y together";
        for (click, turning) in [
            ("X", around(&[x])), ("Y", around(&[x, y])), ("Z", around(&[x, y, z])), ("X", around(&[y, z])),
            (both, Turning::Both), (both, Turning::Both), ("Z", around(&[z])), ("Z", around(&[z])),
        ] {
            s.click(click);
            assert_eq!(s.app.turning, turning, "after {click}");
        }
        let info = |turning| store::Info { project: PathBuf::new(), created: String::new(), plates: vec![1], report: Report { turning, ..Default::default() } };
        assert_eq!(tested(&info(None)), "plate 1");
        assert_eq!(tested(&info(Some(Turning::Both))), "plate 1, around X and Y together");
        assert_eq!(tested(&info(Some(around(&Axis::ALL)))), "plate 1, around X, Y or Z");
    }

    #[test]
    fn a_verdict_names_the_worst_problem() {
        let m = |score| Metrics { hold: vec![Hold { score, foot: 50.0, ..Default::default() }], ..Default::default() };
        let text = |m: &Metrics| trial_verdict(m, None).text().to_string();
        let stilts = Metrics { hold: vec![Hold { score: 1.2, foot: 3.0, own: Some(0.1), ..Default::default() }], ..Default::default() };
        assert_eq!(text(&stilts), "hold 1.20, on supports only");
        assert_eq!(problems(&stilts).0, "stands on supports only");
        let edge = Metrics { hold: vec![Hold { score: 9.84, foot: 14.1, own: Some(0.012), ..Default::default() }], ..Default::default() };
        assert_eq!(text(&edge), "hold 9.84, on supports only");
        assert_eq!(text(&m(1.0)), "hold 1.00");
        assert_eq!(text(&m(0.99)), "hold 0.99, may come loose");
        assert_eq!(text(&m(0.999)), "hold 0.99, may come loose");
        assert_eq!(text(&Metrics { air: Some(Air { area: 20.0, ..Default::default() }), ..m(0.99) }), "hold 0.99, 20 mm\u{b2} over air");
        let hit = Metrics { warnings: vec![crate::gcode::Warning::Collision], ..m(2.0) };
        assert_eq!(text(&hit), "tool-change collision risk");
    }

    #[test]
    fn dragging_turns_both_pictures() {
        let mut s = screen();
        s.click("helmet");
        s.click("Underside");
        assert_eq!(s.app.camera.pitch, -89.0);
        let from = s.find("Balanced, rotated").unwrap() + egui::vec2(0.0, 120.0);
        let press = |pos, pressed| Input::PointerButton {
            pos, button: PointerButton::Primary, pressed, modifiers: Default::default(),
        };
        s.frame(vec![Input::PointerMoved(from)]);
        s.frame(vec![press(from, true)]);
        s.frame(vec![Input::PointerMoved(from + egui::vec2(40.0, 60.0))]);
        s.frame(vec![press(from + egui::vec2(40.0, 60.0), false)]);
        assert_eq!(s.app.camera.pitch, -59.0);
        assert_eq!(s.app.pictures.drawn["left-"].0 .1, s.app.pictures.drawn["right-"].0 .1);
    }

    #[test]
    fn deleting_a_run_asks_first() {
        let mut s = screen();
        s.click("helmet");
        let folder = s.app.run.as_ref().unwrap().folder.clone();
        let delete = s.texts.iter().find(|t| t.0.starts_with("Delete (")).unwrap().1.center();
        s.click_at(delete);
        assert!(folder.exists());
        s.click("Keep");
        assert!(folder.exists() && s.find("Delete this run?").is_none());
        s.click_at(pos2(delete.x, delete.y));
        s.click("Delete");
        assert!(!folder.exists() && s.app.run.is_none());
    }

    const HINT: &str = "What you saw. This can be left empty.";

    fn folder(s: &Screen) -> PathBuf {
        s.app.runs[0].folder.clone()
    }

    fn stored(s: &Screen) -> Vec<Print> {
        notes::load(&folder(s)).unwrap().prints().cloned().collect()
    }

    /// The first note's "Change" button. The table behind the window has a column of that name.
    fn click_change(s: &mut Screen) {
        let window = s.texts.iter().position(|t| t.0 == "How did it print?").expect("no window");
        let pos = s.texts[window..].iter().find(|t| t.0 == "Change").expect("no button").1.center();
        s.click_at(pos);
    }

    /// Writes a note as another window of the app would, and draws it.
    fn add_note(s: &mut Screen, plate: u32, result: &str, went: Went, text: &str) {
        let about = About { plate, result: result.into(), ..Default::default() };
        let note = Print { made: format!("day {text}"), went, text: text.into(), about };
        notes::replace(&folder(s), None, Some(&note)).unwrap();
        s.app.noted.clear();
        s.frame(vec![]);
        s.frame(vec![]);
    }

    fn typed(s: &mut Screen, text: &str) {
        s.click(HINT);
        s.frame(vec![Input::Text(text.into())]);
        s.frame(vec![]);
    }

    fn shown(s: &Screen, start: &str) -> usize {
        s.texts.iter().filter(|t| t.0.starts_with(start)).count()
    }

    const LOOSE: &str = "came loose when printed";

    #[test]
    fn a_print_is_noted_with_what_was_predicted() {
        let mut s = screen();
        s.click("helmet");
        let hold = Hold { part: "helmet".into(), score: 1.4, foot: 14.1, height: 116.0, own: Some(0.01) };
        let choice = &mut s.app.run.as_mut().unwrap().info.report.choices[1];
        choice.results.get_mut(&1).unwrap().as_mut().unwrap().hold = vec![hold.clone()];
        s.frame(vec![]);
        assert_eq!(shown(&s, LOOSE) + shown(&s, "Came loose"), 0, "a run without the file has no notes");

        s.click("Note a print...");
        assert!(s.find("How did it print?").is_some() && s.find("Plate 1, Balanced").is_some(), "{:?}", s.texts);
        s.click("Save note");
        assert!(s.app.editor.is_some() && stored(&s).is_empty(), "how it went has to be picked");
        s.click("Came loose from the bed");
        typed(&mut s, "brim stayed\n头盔 did not");
        s.click("Save note");
        assert!(s.app.editor.is_none());

        let notes = stored(&s);
        assert_eq!(notes.len(), 1);
        let (note, about) = (&notes[0], &notes[0].about);
        assert_eq!((note.went, note.text.as_str()), (Went::Loose, "brim stayed\n头盔 did not"));
        assert_eq!((about.plate, about.result.as_str(), about.name.as_str()), (1, "best", "Balanced"));
        assert_eq!(about.hold, [hold]);
        let predicted = ["stands on supports only", "not checked for parts over air", "not checked whether supports may fuse"];
        assert_eq!(about.warnings, predicted);
        assert!(!note.made.is_empty());

        // All plates of an older run: the mark says which plate.
        assert_eq!(s.app.plate_shown(&s.app.run.as_ref().unwrap().info.report), None);
        assert!(s.find("plate 1 came loose when printed").is_some(), "{:?}", s.texts);
        assert_eq!(shown(&s, "Plate 1. Came loose from the bed, noted "), 1);
        assert!(s.find("1 print noted, 1 came loose").is_some() && s.find("Prints noted (1)...").is_some());

        s.click("Plate 1");
        assert!(s.find(LOOSE).is_some() && s.find("Balanced (came loose)").is_some(), "{:?}", s.texts);
        let line = s.texts.iter().find(|t| t.0.starts_with("Came loose from the bed, noted ")).unwrap();
        assert!(line.0.ends_with(": brim stayed 头盔 did not"), "one line: {}", line.0);

        s.click("Plate 2");
        assert_eq!(shown(&s, LOOSE) + shown(&s, "Came loose"), 0, "the same result on another plate did not: {:?}", s.texts);
        assert!(s.find("Balanced (came loose)").is_none() && s.find("Note a print...").is_some());
        assert!(s.find("1 print noted, 1 came loose").is_some(), "the list still says so");
    }

    #[test]
    fn several_prints_can_be_changed_and_removed() {
        let mut s = screen();
        s.click("helmet");
        s.click("Plate 1");
        add_note(&mut s, 1, "best", Went::Loose, "first");
        add_note(&mut s, 1, "best", Went::Well, "second");
        add_note(&mut s, 2, "best", Went::Flawed, "other plate");
        let at = |s: &Screen, start: &str| s.texts.iter().find(|t| t.0.starts_with(start)).unwrap().1.top();
        assert!(at(&s, "Came loose from the bed, noted") < at(&s, "Went well, noted"), "what came loose is on top");
        assert!(s.find("3 prints noted, 1 came loose").is_some() && s.find(LOOSE).is_some());

        s.click("Prints noted (2)...");
        assert!(s.find("other plate").is_none() && s.find("first").is_some() && s.find("second").is_some());
        click_change(&mut s); // the newest is first
        s.click("Stopped or failed for another reason");
        s.click("Save note");
        let notes = stored(&s);
        assert_eq!((notes[1].went, notes[1].text.as_str(), notes[1].made.as_str()), (Went::Failed, "second", "day second"));
        assert_eq!(notes.len(), 3);

        s.click("Prints noted (2)...");
        typed(&mut s, "typing");
        click_change(&mut s);
        assert!(s.app.editor.as_ref().unwrap().changing.is_none(), "it would replace what was typed");
        s.click("Remove");
        assert!(s.find("Remove this note?").is_some());
        s.click("Keep");
        assert_eq!((stored(&s).len(), s.find("Remove this note?")), (3, None));
        s.click("Remove");
        s.click("Remove"); // the question is on the first note
        assert_eq!(stored(&s).iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["first", "other plate"]);
        assert_eq!(s.app.editor.as_ref().unwrap().text, "typing", "removing another note keeps it");
        s.frame(vec![]); // the window has shrunk, and settles in the middle again
        s.click("Cancel");
        assert!(s.app.editor.is_none() && s.find("Prints noted (1)...").is_some());

        // Removing the note being changed leaves an empty form.
        s.click("Prints noted (1)...");
        click_change(&mut s);
        s.click("Remove");
        s.click("Remove");
        let editor = s.app.editor.as_ref().unwrap();
        assert!(editor.changing.is_none() && editor.went.is_none() && editor.text.is_empty());
        s.click("Cancel");
        assert!(s.find("Note a print...").is_some() && s.find("1 print noted").is_some());
        assert_eq!(shown(&s, LOOSE), 0, "the mark goes with the note");
    }

    #[test]
    fn what_was_typed_is_not_thrown_away() {
        let mut s = screen();
        s.click("helmet");
        let esc = |s: &mut Screen| {
            let key = Input::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() };
            s.frame(vec![key]);
            s.frame(vec![]);
        };
        s.click("Note a print...");
        esc(&mut s);
        assert!(s.app.editor.is_none(), "nothing typed");

        std::fs::create_dir(folder(&s).join("notes.json.part")).unwrap(); // so that saving fails
        s.click("Note a print...");
        s.click("Went well");
        typed(&mut s, "clean");
        esc(&mut s);
        esc(&mut s);
        s.click_at(pos2(5.0, 5.0));
        assert_eq!(s.app.editor.as_ref().unwrap().text, "clean");
        s.click("Save note");
        assert!(shown(&s, "Cannot save the note") == 1 && s.find("clean").is_some(), "{:?}", s.texts);
        assert!(stored(&s).is_empty() && s.find("1 print noted").is_none());
        std::fs::remove_dir(folder(&s).join("notes.json.part")).unwrap();
        s.click("Save note");
        assert!(s.app.editor.is_none());
        assert_eq!(stored(&s)[0].text, "clean");
    }

    #[test]
    fn a_very_long_note_keeps_the_buttons_in_place() {
        let mut s = screen();
        s.click("helmet");
        let before = s.find("Note a print...").unwrap();
        let long = "长头盔 the brim stayed on the bed\n".repeat(400);
        add_note(&mut s, 1, "best", Went::Loose, &long);
        let button = s.find("Prints noted (1)...").unwrap();
        assert!(button.y - before.y < NOTES_HEIGHT, "{before:?} {button:?}");
        s.height = 600.0; // the smallest window
        s.frame(vec![]);
        s.click("Prints noted (1)...");
        s.frame(vec![]);
        for text in ["Save note", "Cancel"] {
            assert!(s.find(text).is_some_and(|p| p.y < s.height), "{text}: {:?}", s.find(text));
        }
    }

    #[test]
    fn a_note_and_new_options_do_not_lose_each_other() {
        let mut s = screen_with_rotations();
        let dir = folder(&s); // finishing reads the list of runs again, from where the app keeps them
        let job = Job::Options { plate: 1, rotation: "rotation1a-1".into() };
        let mut worker = None;
        let mut copy = s.app.run.clone().unwrap(); // what the work in the background was given
        s.app.work(job, |_, events| worker = Some(events));
        s.frame(vec![]);
        s.click("Note a print...");
        s.click("Came loose from the bed");

        // The options are ready while the note is being written.
        let id = "rotation1a-1-balanced";
        let option = Choice { id: id.into(), name: "Balanced".into(), suggested: true, ..copy.info.report.trials[1].choice.clone() };
        copy.info.report.options.push(Options { plate: 1, rotation: "rotation1a-1".into(), choices: vec![option] });
        copy.save().unwrap();
        let worker = worker.unwrap();
        worker.send(Event::Update(Box::new(copy))).unwrap();
        worker.send(Event::Finished(Ok(String::new()))).unwrap();
        s.frame(vec![]);
        s.frame(vec![]);
        assert_eq!(s.app.choice, id, "the window moved on to the new options");

        let run_json = dir.join("run.json");
        let before = std::fs::read(&run_json).unwrap();
        s.click("Save note");
        let kept = || notes::load(&dir).unwrap();
        assert_eq!(kept().prints().next().unwrap().about.result, "rotation1a-1", "the note is on what it was opened for");
        assert_eq!(std::fs::read(&run_json).unwrap(), before, "saving a note does not touch the run");

        // Making more options afterwards rewrites the run, and the note stays.
        s.app.run.as_ref().unwrap().save().unwrap();
        assert_eq!(kept().len(), 1);
        let info: store::Info = serde_json::from_slice(&std::fs::read(&run_json).unwrap()).unwrap();
        assert_eq!(info.report.options.len(), 1);
    }

    #[test]
    fn a_loose_rotation_is_marked_wherever_it_shows() {
        let mut s = screen_with_rotations();
        add_note(&mut s, 1, "rotation0a-1", Went::Loose, "");
        assert_eq!(shown(&s, LOOSE), 1, "its tile, while another rotation is selected: {:?}", s.texts);
        s.click(SHAKY_TILE);
        assert_eq!(shown(&s, LOOSE), 2, "the picture too");
        assert_eq!(shown(&s, "Came loose from the bed, noted day "), 1);
        add_options(&mut s, "rotation0a-1", &["Balanced"]);
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(s.find(&format!("Options for {SHAKY_TILE}, which came loose when printed")).is_some(), "{:?}", s.texts);
        s.click("Balanced");
        assert_eq!(shown(&s, "Came loose from the bed, noted day "), 0, "the option itself was not printed");

        add_note(&mut s, 1, BASE, Went::Loose, "now");
        s.click_card("Current");
        assert!(shown(&s, LOOSE) >= 3, "card, picture and the tile as placed now: {:?}", s.texts);
    }

    #[test]
    fn nothing_is_noted_on_what_was_not_printed() {
        let mut s = screen_with_rotations();
        s.app.work(Job::Test, |_, events| std::mem::forget(events));
        s.frame(vec![]);
        s.click("Note a print...");
        assert!(s.app.editor.is_none(), "a stopped test removes its run");
        s.app.busy = None;
        let trial = &mut s.app.run.as_mut().unwrap().info.report.trials[1];
        trial.choice.results.insert(1, Err("no".into()));
        s.frame(vec![]);
        s.click("Note a print...");
        assert!(s.app.editor.is_none(), "it could not be sliced");
    }

    #[test]
    fn damaged_notes_are_said_and_left_alone() {
        let mut s = screen();
        std::fs::write(notes::file(&folder(&s)), "[{").unwrap();
        s.app.noted.clear();
        s.frame(vec![]);
        assert!(s.find("notes cannot be read").is_some(), "{:?}", s.texts);
        s.click("helmet");
        assert_eq!(shown(&s, "The notes of this run cannot be read"), 1, "{:?}", s.texts);
        s.click("Note a print...");
        assert!(s.app.editor.is_none());
        let delete = s.texts.iter().find(|t| t.0.starts_with("Delete (")).unwrap().1.center();
        s.click_at(delete);
        assert!(s.find("Delete this run and its notes?").is_some());
        assert_eq!(std::fs::read_to_string(notes::file(&folder(&s))).unwrap(), "[{");

        std::fs::write(notes::file(&folder(&s)), r#"[{"went":"Melted"}]"#).unwrap();
        s.app.noted.clear();
        s.frame(vec![]);
        s.frame(vec![]);
        assert_eq!(shown(&s, "1 of this run's notes cannot be read"), 1, "{:?}", s.texts);
        assert!(s.find("Note a print...").is_some() && s.find("1 print noted").is_some());
    }

    #[test]
    fn a_note_on_a_result_that_is_gone_stays_out_of_the_way() {
        let mut s = screen();
        add_note(&mut s, 1, "gone", Went::Loose, "old");
        add_note(&mut s, 7, "best", Went::Loose, "no such plate");
        s.click("helmet");
        s.click("Plate 1");
        assert!(s.find("2 prints noted, 2 came loose").is_some());
        assert_eq!(shown(&s, LOOSE), 0);
        s.click("Note a print...");
        s.click("Went well");
        s.click("Save note");
        assert_eq!(stored(&s).len(), 3);
    }

    #[test]
    fn deleting_a_run_says_that_its_notes_go_too() {
        let mut s = screen();
        add_note(&mut s, 1, "best", Went::Well, "a");
        s.click("helmet");
        let folder = folder(&s);
        let delete = s.texts.iter().find(|t| t.0.starts_with("Delete (")).unwrap().1.center();
        s.click_at(delete);
        assert!(s.find("Delete this run and its note?").is_some(), "{:?}", s.texts);
        add_note(&mut s, 2, "best", Went::Well, "b");
        assert!(s.find("Delete this run and its 2 notes?").is_some(), "{:?}", s.texts);
        s.click("Delete");
        assert!(!folder.exists() && s.app.noted.is_empty());
    }

    /// Not a check: draws the window with a stored run, without opening it.
    /// `RUN=folder PICTURE=out.png HEIGHT=1150 CLICK="Careful;Show" cargo test draw_window -- --ignored`
    #[test]
    #[ignore]
    fn draw_window() {
        let var = |n: &str| std::env::var(n).unwrap();
        let tall: u32 = std::env::var("HEIGHT").map_or(1150, |h| h.parse().unwrap());
        let folder = PathBuf::from(var("RUN"));
        let info: store::Info = serde_json::from_slice(&std::fs::read(folder.join("run.json")).unwrap()).unwrap();
        let name = info.project.file_stem().unwrap().to_string_lossy().into_owned();
        let app = App::with(vec![Run { folder, info }], engine::find_orca());
        let mut s = Screen { ctx: Default::default(), app, texts: vec![], height: 0.0, _store: tempfile::tempdir().unwrap() };
        load_system_font(&s.ctx);
        let mut textures: HashMap<egui::TextureId, egui::ColorImage> = HashMap::new();
        let mut draw = |s: &mut Screen, events: Vec<Input>| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1240.0, tall as f32))), events, ..Default::default()
            };
            let app = &mut s.app;
            let output = s.ctx.run(input, |ctx| app.draw(ctx));
            s.texts = output.shapes.iter().filter_map(|x| match &x.shape {
                Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
                _ => None,
            }).collect();
            for (id, delta) in &output.textures_delta.set {
                let (size, pixels): (_, Vec<Color32>) = match &delta.image {
                    egui::ImageData::Color(i) => (i.size, i.pixels.clone()),
                    egui::ImageData::Font(i) => (i.size, i.srgba_pixels(None).collect()),
                };
                match delta.pos {
                    None => {
                        textures.insert(*id, egui::ColorImage { size, pixels });
                    }
                    Some([x, y]) => {
                        let whole = textures.get_mut(id).unwrap();
                        for row in 0..size[1] {
                            let to = (y + row) * whole.size[0] + x;
                            whole.pixels[to..to + size[0]].copy_from_slice(&pixels[row * size[0]..(row + 1) * size[0]]);
                        }
                    }
                }
            }
            paint(s.ctx.tessellate(output.shapes, 1.0), &textures, 1240, tall)
        };
        draw(&mut s, vec![]);
        draw(&mut s, vec![]);
        for text in std::iter::once(name.as_str()).chain(var("CLICK").split(';').filter(|t| !t.is_empty())) {
            let pos = s.find(text).unwrap_or_else(|| panic!("{text:?} is not on screen"));
            let button = |pressed| Input::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Default::default() };
            for events in [vec![Input::PointerMoved(pos)], vec![button(true)], vec![button(false)], vec![Input::PointerGone]] {
                draw(&mut s, events);
            }
        }
        for _ in 0..20 {
            draw(&mut s, vec![]); // lets a window that fades in finish
        }
        draw(&mut s, vec![]).save(var("PICTURE")).unwrap();
    }

    fn paint(
        parts: Vec<egui::ClippedPrimitive>, textures: &HashMap<egui::TextureId, egui::ColorImage>, width: u32, height: u32,
    ) -> image::RgbaImage {
        let mut out = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 255]));
        for part in parts {
            let egui::epaint::Primitive::Mesh(mesh) = part.primitive else { continue };
            let Some(texture) = textures.get(&mesh.texture_id) else { continue };
            for t in mesh.indices.chunks_exact(3) {
                let v = [0, 1, 2].map(|i| mesh.vertices[t[i] as usize]);
                let cross = |a: Pos2, b: Pos2, p: Pos2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
                let whole = cross(v[0].pos, v[1].pos, v[2].pos);
                if whole == 0.0 {
                    continue;
                }
                let bounds = Rect::from_points(&v.map(|v| v.pos)).intersect(part.clip_rect);
                for y in bounds.top().max(0.0) as u32..(bounds.bottom().max(0.0).ceil() as u32).min(height) {
                    for x in bounds.left().max(0.0) as u32..(bounds.right().max(0.0).ceil() as u32).min(width) {
                        let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                        let w = [cross(v[1].pos, v[2].pos, p), cross(v[2].pos, v[0].pos, p), cross(v[0].pos, v[1].pos, p)]
                            .map(|w| w / whole);
                        if w.iter().any(|w| *w < 0.0) || !part.clip_rect.contains(p) {
                            continue;
                        }
                        let mix = |f: &dyn Fn(usize) -> f32| w[0] * f(0) + w[1] * f(1) + w[2] * f(2);
                        let at = |uv: f32, n: usize| ((uv * n as f32) as usize).min(n - 1);
                        let texel = texture.pixels[at(mix(&|i| v[i].uv.y), texture.size[1]) * texture.size[0]
                            + at(mix(&|i| v[i].uv.x), texture.size[0])].to_array();
                        let color = [0, 1, 2, 3].map(|c| mix(&|i| v[i].color.to_array()[c] as f32) * texel[c] as f32 / 255.0);
                        let pixel = out.get_pixel_mut(x, y);
                        for c in 0..3 {
                            pixel[c] = (color[c] + pixel[c] as f32 * (1.0 - color[3] / 255.0)).min(255.0) as u8;
                        }
                    }
                }
            }
        }
        out
    }
}
