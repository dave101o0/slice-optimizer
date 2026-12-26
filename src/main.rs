#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod air;
mod app;
mod engine;
mod gcode;
mod hold;
mod orient;
mod preview;
mod project;
mod store;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::channel;
use std::sync::Arc;

use engine::Event;

/// Orca Optimizer.  With no options it opens the window.
///   orca-optimizer [project.3mf] [--start]
///   orca-optimizer --cli project.3mf [--plates 1,3] [--jobs N] [--orca PATH]
///                  [--export balanced --to FOLDER]
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let file = args.iter().find(|a| a.to_lowercase().ends_with(".3mf")).map(PathBuf::from);
    let orca = value("--orca").map(PathBuf::from);

    if args.iter().any(|a| a == "--cli") {
        let plates = value("--plates").map(|p| p.split(',').filter_map(|n| n.trim().parse().ok()).collect());
        let jobs = value("--jobs").and_then(|n| n.parse().ok()).unwrap_or_else(engine::default_threads);
        let export = value("--export").zip(value("--to").map(PathBuf::from));
        if let Err(error) = cli(file, plates, orca, jobs, export) {
            println!("Error: {error}");
            std::process::exit(1);
        }
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 900.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };
    let start = args.iter().any(|a| a == "--start");
    eframe::run_native(
        "Orca Optimizer",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, file, orca, start)))),
    )
}

fn cli(
    file: Option<PathBuf>, plates: Option<Vec<u32>>, orca: Option<PathBuf>, jobs: usize,
    export: Option<(String, PathBuf)>,
) -> Result<(), String> {
    let file = file.ok_or("give a .3mf project")?;
    let project = project::Project::load(&file)?;
    let orca = orca.or_else(engine::find_orca).ok_or("Orca was not found; use --orca PATH")?;
    let plates = plates.unwrap_or_else(|| project.plates.iter().map(|p| p.number).collect());
    let stop = || Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    engine::start(file, plates, orca.clone(), jobs, stop(), tx);
    let mut run = None;
    for event in rx {
        match event {
            Event::Update(r) => run = Some(*r),
            Event::Progress { .. } => {}
            Event::Finished(result) => {
                println!("{}", result?);
                break;
            }
        }
    }
    let run = run.ok_or("nothing was measured")?;
    let show = |o: &engine::Outcome| match o {
        Ok(m) => format!(
            "{:>7} {:>5.1} {:>5.1} {:>5.1} {:>4} {:>4.0} {:>4.1} {}",
            app::duration(m.seconds), m.support_g, m.special_g, m.total_g, m.swaps, m.over_air(), m.hold.first().map_or(0.0, |h| h.score),
            m.warnings.iter().map(|w| w.text()).collect::<Vec<_>>().join(", ")
        ),
        Err(e) => format!("FAILED {e}"),
    };
    println!("{:<38}     {:>7} {:>5} {:>5} {:>5} {:>4} {:>4} {:>4}", "", "time", "supp", "sPLA", "total", "swap", "air", "hold");
    let report = &run.info.report;
    for choice in &report.choices {
        let name = if choice.suggested { format!("\n== {} (--export {})", choice.name, choice.id) } else { choice.name.clone() };
        println!("{name:<38} ALL {}", show(&engine::totals(&choice.results)));
        for (plate, outcome) in &choice.results {
            println!("{:<38}  #{plate} {}", "", show(outcome));
        }
        if choice.suggested {
            println!("   rotate plates: {:?}; more support on plates: {:?}; no support filament on plates: {:?}; settings: {:?}", choice.rotate,
                choice.fuller_support(), choice.own_filament, choice.tweaks.iter().map(|t| &t.name).collect::<Vec<_>>());
            for (_, _, note) in report.base().map(|b| engine::air_notes(choice, b)).unwrap_or_default() {
                println!("   {note}");
            }
            for (_, note) in report.base().map(|b| engine::hold_notes(choice, b)).unwrap_or_default() {
                println!("   {note}");
            }
        }
    }
    if let Some(base) = report.base() {
        for note in engine::misuse_notes(&base.results) {
            println!("\n{note}");
        }
    }
    for (plate, reason) in &report.skipped {
        println!("Skipped plate {plate}: {reason}");
    }
    println!("\nStored in {} ({:.1} MB)", run.folder.display(), run.size() as f64 / 1e6);

    if let Some((id, target)) = export {
        let choice = report.choice(&id).ok_or(format!("there is no option called {id}"))?.clone();
        let plates = choice.results.keys().copied().collect();
        let (tx, rx) = channel();
        engine::export(run.clone(), choice, plates, target, orca, jobs, stop(), tx);
        for event in rx {
            if let Event::Finished(result) = event {
                println!("{}", result?);
                break;
            }
        }
    }
    Ok(())
}
