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
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

use engine::Event;
use orient::Turning;

/// Orca Optimizer.  With no options it opens the window.
///   orca-optimizer [project.3mf] [--start]
///   orca-optimizer --cli project.3mf [--plates 1,3] [--jobs N] [--orca PATH]
///                  [--turn x|y|z|xy] [--rotation best|now|ID] [--export balanced --to FOLDER]
/// `--turn` is the axis to turn the parts around, X if not given. `xy` tilts them around both.
/// Options are made for `--rotation`: the best one tried on each plate, the plates as they are,
/// or a rotation from the list.
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let file = args.iter().find(|a| a.to_lowercase().ends_with(".3mf")).map(PathBuf::from);
    let orca = value("--orca").map(PathBuf::from);

    if args.iter().any(|a| a == "--cli") {
        let plates = value("--plates").map(|p| p.split(',').filter_map(|n| n.trim().parse().ok()).collect());
        let jobs = value("--jobs").and_then(|n| n.parse().ok()).unwrap_or_else(engine::default_threads);
        let export = value("--export").zip(value("--to").map(PathBuf::from));
        let done = turning(value("--turn").as_deref()).and_then(|t| cli(file, plates, t, orca, jobs, value("--rotation"), export));
        if let Err(error) = done {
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

/// The rotations to try, as typed on the command line.
fn turning(word: Option<&str>) -> Result<Turning, String> {
    let Some(word) = word else { return Ok(Turning::default()) };
    let same = |t: &Turning| t.label().to_lowercase().replace(" and ", "") == word.to_lowercase();
    Turning::ALL.into_iter().find(same).ok_or(format!("--turn can be x, y, z or xy, not {word}"))
}

fn cli(
    file: Option<PathBuf>, plates: Option<Vec<u32>>, turning: Turning, orca: Option<PathBuf>, jobs: usize,
    rotation: Option<String>, export: Option<(String, PathBuf)>,
) -> Result<(), String> {
    let file = file.ok_or("give a .3mf project")?;
    let project = project::Project::load(&file)?;
    let orca = orca.or_else(engine::find_orca).ok_or("Orca was not found; use --orca PATH")?;
    let plates = plates.unwrap_or_else(|| project.plates.iter().map(|p| p.number).collect());
    let stop = || Arc::new(AtomicBool::new(false));
    let (tx, rx) = channel();
    engine::start(file, plates.clone(), turning, orca.clone(), jobs, stop(), tx);
    let (run, message) = wait(rx)?;
    println!("{message}");
    let mut run = run.ok_or("nothing was measured")?;
    for (plate, rotation) in picks(&run.info.report, rotation.as_deref())? {
        let (tx, rx) = channel();
        engine::options(run.clone(), plate, rotation, orca.clone(), jobs, stop(), tx);
        run = wait(rx)?.0.unwrap_or(run);
    }
    let show = |o: &engine::Outcome| match o {
        Ok(m) => format!(
            "{:>7} {:>5.1} {:>5.1} {:>5.1} {:>4} {:>4.0} {:>4.1} {:>4.0} {}",
            app::duration(m.seconds), m.support_g, m.special_g, m.total_g, m.swaps, m.over_air(), m.hold.first().map_or(0.0, |h| h.score),
            m.hold.first().map_or(0.0, |h| h.foot),
            m.warnings.iter().map(|w| w.text()).chain(m.on_supports().map(|_| "on supports only")).collect::<Vec<_>>().join(", ")
        ),
        Err(e) => format!("FAILED {e}"),
    };
    println!("{:<38}     {:>7} {:>5} {:>5} {:>5} {:>4} {:>4} {:>4} {:>4}", "", "time", "supp", "sPLA", "total", "swap", "air", "hold", "foot");
    let report = &run.info.report;
    for choice in report.choices.iter().chain(report.options.iter().flat_map(|o| &o.choices)) {
        let name = if choice.suggested { format!("\n== {} (--export {})", choice.name, choice.id) } else { choice.name.clone() };
        println!("{name}");
        for (plate, outcome) in &choice.results {
            println!("{:<38}  #{plate} {}", "", show(outcome));
        }
        if choice.suggested {
            println!("   turned: {}; more support: {}; no support filament: {}; settings: {:?}", !choice.turns.is_empty(),
                !choice.fuller_support().is_empty(), !choice.own_filament.is_empty(), choice.tweaks.iter().map(|t| &t.name).collect::<Vec<_>>());
            for (_, _, note) in report.base().map(|b| engine::air_notes(choice, b)).unwrap_or_default() {
                println!("   {note}");
            }
            for (_, note) in report.base().map(|b| engine::hold_notes(choice, b)).unwrap_or_default() {
                println!("   {note}");
            }
            for note in engine::support_notes(choice) {
                println!("   {note}");
            }
        }
    }
    println!("\nRotations tried, with full support (--export ID)");
    for trial in &report.trials {
        let (id, name, source) = (&trial.choice.id, &trial.choice.name, trial.source.label());
        let result = trial.choice.results.get(&trial.plate).map(show).unwrap_or_default();
        println!("{id:<14} {name:<24} {result} {} [{source}]", report.role(trial).unwrap_or(""));
    }
    for plate in plates {
        for (n, trial) in report.top(plate).into_iter().enumerate() {
            println!("{}Plate {plate}, number {}: {} {}", if n == 0 { "\n" } else { "" }, n + 1, trial.choice.id, trial.choice.name);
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

    if let Some((name, target)) = export {
        let chosen: Vec<_> = named(report, &name).into_iter().cloned().collect();
        if chosen.is_empty() {
            return Err(format!("there is no option called {name}"));
        }
        for choice in chosen {
            let plates = choice.results.keys().copied().collect();
            let (tx, rx) = channel();
            engine::export(run.clone(), choice, plates, target.clone(), orca.clone(), jobs, stop(), tx);
            println!("{}", wait(rx)?.1);
        }
    }
    Ok(())
}

/// The run and the message that background work ends with.
fn wait(events: Receiver<Event>) -> Result<(Option<store::Run>, String), String> {
    let mut run = None;
    for event in events {
        match event {
            Event::Update(r) => run = Some(*r),
            Event::Progress { .. } => {}
            Event::Finished(result) => return Ok((run, result?)),
        }
    }
    Err("the work stopped unexpectedly".into())
}

/// The plates and rotations to make options for: `best`, `now` or the name of one rotation.
fn picks(report: &engine::Report, rotation: Option<&str>) -> Result<Vec<(u32, String)>, String> {
    let plates = report.base().into_iter().flat_map(|b| b.results.keys().copied());
    match rotation {
        None => Ok(vec![]),
        Some("now") => Ok(plates.map(|p| (p, engine::BASE.to_string())).collect()),
        // A plate where nothing tried was good enough stays as it is.
        Some("best") => Ok(plates.map(|p| (p, report.best_trial(p).map_or(engine::BASE.into(), |t| t.choice.id.clone()))).collect()),
        Some(id) => match report.trials.iter().find(|t| t.choice.id == id) {
            Some(t) => Ok(vec![(t.plate, id.to_string())]),
            None => Err(format!("there is no rotation called {id}")),
        },
    }
}

/// The choice with this name, or the options of every plate that end in it, such as `balanced`.
fn named<'a>(report: &'a engine::Report, name: &str) -> Vec<&'a engine::Choice> {
    if let Some(choice) = report.choice(name) {
        return vec![choice];
    }
    let end = format!("-{name}");
    report.options.iter().flat_map(|o| &o.choices).filter(|c| c.suggested && c.id.ends_with(&end)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Choice, Options, Report, Trial, BASE};

    fn choice(id: &str, plates: &[u32]) -> Choice {
        Choice {
            id: id.into(), name: String::new(), suggested: true, tweaks: vec![], changes: vec![], rotate: vec![],
            support: Default::default(), own_filament: vec![], sturdy: false, turns: vec![], previews: Default::default(),
            results: plates.iter().map(|p| (*p, Err(String::new()))).collect(),
        }
    }

    fn report() -> Report {
        let turn = orient::Rotation { item: 0, transform: "one".into(), angles: [0.0; 3] };
        let trial = Trial { plate: 1, source: orient::Source::Flat, choice: Choice { turns: vec![turn.clone()], ..choice("rotation0a-1", &[1]) } };
        Report {
            choices: vec![choice(BASE, &[1, 2])], trials: vec![trial], sturdy_rotations: [(1, vec![turn])].into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_axis_is_read_from_the_command_line() {
        use orient::Axis;
        let read = |w| turning(Some(w)).ok();
        assert_eq!(turning(None), Ok(Turning::default()));
        assert_eq!([read("x"), read("Y"), read("z")], [Axis::X, Axis::Y, Axis::Z].map(|a| Some(Turning::Around(a))));
        assert_eq!(read("xy"), Some(Turning::Both));
        assert!(["", "yx", "x y", "a"].iter().all(|w| read(w).is_none()));
    }

    #[test]
    fn rotations_are_picked_by_name() {
        let pick = |r| picks(&report(), r).map(|l| l.into_iter().map(|(p, id)| format!("{p} {id}")).collect::<Vec<_>>());
        assert!(pick(None).unwrap().is_empty());
        assert_eq!(pick(Some("now")).unwrap(), ["1 base", "2 base"]);
        assert_eq!(pick(Some("best")).unwrap(), ["1 rotation0a-1", "2 base"]);
        assert_eq!(pick(Some("rotation0a-1")).unwrap(), ["1 rotation0a-1"]);
        assert!(pick(Some("rotation9a-1")).is_err());
    }

    #[test]
    fn options_are_exported_for_every_plate_that_has_them() {
        let mut report = report();
        for (plate, rotation, id) in [(1, "rotation0a-1", "rotation0a-1-balanced"), (2, BASE, "now-2-balanced")] {
            report.options.push(Options { plate, rotation: rotation.into(), choices: vec![choice(id, &[plate])] });
        }
        assert_eq!(named(&report, "balanced").len(), 2);
        assert_eq!(named(&report, "now-2-balanced").len(), 1);
        assert_eq!(named(&report, "rotation0a-1").len(), 1);
        assert!(named(&report, "careful").is_empty() && named(&report, "anced").is_empty());
    }
}
