//! How prints went, in the user's words, kept in `notes.json` in the run's folder.
//!
//! Only the window writes that file. Making options rewrites `run.json` from a copy of the run taken
//! before it started, so a note kept there could be lost. Nothing here changes how options are
//! scored: the notes are data for setting the hold scale later.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::hold::Hold;
use crate::store;

/// How a print went.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Went {
    Well,
    Loose,
    Flawed,
    Failed,
}

impl Went {
    pub const ALL: [Went; 4] = [Went::Well, Went::Loose, Went::Flawed, Went::Failed];

    pub fn label(self) -> &'static str {
        match self {
            Went::Well => "Went well",
            Went::Loose => "Came loose from the bed",
            Went::Flawed => "Printed, but with flaws",
            Went::Failed => "Stopped or failed for another reason",
        }
    }
}

/// What was printed, and what the app predicted for it when the note was written.
#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct About {
    pub plate: u32,
    /// The id of the choice in the run. The current settings have the same one on every plate.
    pub result: String,
    #[serde(default)]
    pub name: String,
    /// Every part's hold and own foot on that plate, weakest first.
    #[serde(default)]
    pub hold: Vec<Hold>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// One print of one result.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Print {
    /// When the note was first written.
    #[serde(default)]
    pub made: String,
    pub went: Went,
    #[serde(default)]
    pub text: String,
    pub about: About,
}

impl Print {
    /// Whether this is the same note. The numbers are left out, because a decimal can change in its
    /// last digit on the way through a file.
    pub fn same(&self, other: &Print) -> bool {
        let key = |p: &Print| (p.made.clone(), p.went, p.text.clone(), p.about.plate, p.about.result.clone());
        key(self) == key(other)
    }
}

/// An entry that cannot be read, from damage or a newer version, is written back as it was.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Entry {
    Print(Print),
    Unreadable(Value),
}

/// The notes of one run, oldest first.
#[derive(Clone, Default)]
pub struct Notes(Vec<Entry>);

impl Notes {
    pub fn prints(&self) -> impl DoubleEndedIterator<Item = &Print> {
        self.0.iter().filter_map(|e| match e {
            Entry::Print(p) => Some(p),
            Entry::Unreadable(_) => None,
        })
    }

    /// The notes on one result of one plate, or of every plate if none is given.
    pub fn on<'a>(&'a self, plate: Option<u32>, result: &'a str) -> impl DoubleEndedIterator<Item = &'a Print> {
        self.prints().filter(move |p| p.about.result == result && plate.is_none_or(|n| p.about.plate == n))
    }

    /// Every entry, readable or not.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn unreadable(&self) -> usize {
        self.len() - self.prints().count()
    }

    /// The notes with `old` changed to `new`. Without `old` one is added, and without `new` one is
    /// removed. A changed note that is no longer there is added, so that its text is not lost.
    fn replaced(mut self, old: Option<&Print>, new: Option<&Print>) -> Notes {
        let at = old.and_then(|old| self.0.iter().position(|e| matches!(e, Entry::Print(p) if p.same(old))));
        match (at, new) {
            (Some(at), Some(new)) => self.0[at] = Entry::Print(new.clone()),
            (Some(at), None) => {
                self.0.remove(at);
            }
            (None, Some(new)) => self.0.push(Entry::Print(new.clone())),
            (None, None) => {}
        }
        self
    }
}

pub fn file(folder: &Path) -> PathBuf {
    folder.join("notes.json")
}

/// The notes of the run in this folder. A run without the file has none.
pub fn load(folder: &Path) -> Result<Notes, String> {
    let file = file(folder);
    let damaged = |e: String| format!("The notes of this run cannot be read, so none can be added: {} ({e})", file.display());
    match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Notes).map_err(|e| damaged(e.to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Notes::default()),
        Err(e) => Err(damaged(e.to_string())),
    }
}

/// Adds, changes or removes one note, and gives the notes as they are stored afterwards.
/// The file is read again first, and is left alone if it cannot be read.
pub fn replace(folder: &Path, old: Option<&Print>, new: Option<&Print>) -> Result<Notes, String> {
    let notes = load(folder)?.replaced(old, new);
    store::write_whole(&file(folder), &notes.0).map_err(|e| format!("Cannot save the note: {e}"))?;
    load(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn print(plate: u32, result: &str, went: Went, text: &str) -> Print {
        let hold = vec![Hold { part: "helmet".into(), score: 0.1 + 0.2, foot: 14.1, height: 116.0, own: Some(0.012) }];
        let about = About { plate, result: result.into(), name: "Balanced".into(), hold, warnings: vec!["may come loose".into()] };
        Print { made: "today".into(), went, text: text.into(), about }
    }

    fn texts(notes: &Notes) -> Vec<&str> {
        notes.prints().map(|p| p.text.as_str()).collect()
    }

    #[test]
    fn a_run_without_the_file_has_no_notes() {
        let folder = tempfile::tempdir().unwrap();
        let notes = load(folder.path()).unwrap();
        assert_eq!((notes.len(), notes.unreadable(), notes.on(None, "base").count()), (0, 0, 0));
        assert!(!file(folder.path()).exists(), "reading writes nothing");
        assert_eq!(replace(folder.path(), None, None).unwrap().len(), 0);
    }

    #[test]
    fn notes_are_added_changed_and_removed() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path();
        let first = print(1, "base", Went::Loose, "");
        let one = replace(dir, None, Some(&first)).unwrap();
        assert_eq!(texts(&one), [""], "the outcome alone is a note");
        let kept = one.prints().next().unwrap();
        assert_eq!((kept.went, &kept.about.warnings), (Went::Loose, &first.about.warnings));
        assert_eq!((kept.about.hold[0].foot, kept.about.hold[0].own), (14.1, Some(0.012)), "what was predicted is kept");

        replace(dir, None, Some(&print(1, "base", Went::Well, "second"))).unwrap();
        let three = replace(dir, None, Some(&print(2, "base", Went::Flawed, "third"))).unwrap();
        assert_eq!(texts(&three), ["", "second", "third"]);
        assert_eq!([three.on(Some(1), "base").count(), three.on(Some(2), "base").count()], [2, 1], "one id, two plates");
        assert_eq!([three.on(None, "base").count(), three.on(Some(3), "base").count(), three.on(None, "bas").count()], [3, 0, 0]);

        // The note as it was read from the file is found again, decimals and all.
        let read = load(dir).unwrap().prints().next().unwrap().clone();
        let changed = replace(dir, Some(&read), Some(&Print { text: "brim stayed".into(), ..read.clone() })).unwrap();
        assert_eq!(texts(&changed), ["brim stayed", "second", "third"]);
        let gone = replace(dir, Some(&read), None).unwrap();
        assert_eq!(gone.len(), 3, "it was changed, so the old one is not there to remove");
        let second = gone.prints().nth(1).unwrap().clone();
        assert_eq!(texts(&replace(dir, Some(&second), None).unwrap()), ["brim stayed", "third"]);
        let back = replace(dir, Some(&second), Some(&Print { text: "again".into(), ..second.clone() })).unwrap();
        assert_eq!(texts(&back), ["brim stayed", "third", "again"], "a change to a note that is gone adds it");
    }

    #[test]
    fn long_and_chinese_text_comes_back_as_written() {
        let folder = tempfile::tempdir().unwrap();
        let text = format!("头盔从热床上脱落了\n第二行 \"quoted\"\t{}", "长".repeat(100_000));
        let note = Print { made: "12月28日".into(), ..print(1, "base", Went::Failed, &text) };
        let notes = replace(folder.path(), None, Some(&note)).unwrap();
        assert_eq!(texts(&notes), [text.as_str()]);
        assert_eq!(notes.prints().next().unwrap().made, "12月28日");
    }

    #[test]
    fn a_damaged_file_is_never_written_over() {
        let folder = tempfile::tempdir().unwrap();
        for damaged in ["", "[{\"went\":", "{}", "null"] {
            std::fs::write(file(folder.path()), damaged).unwrap();
            assert!(load(folder.path()).err().unwrap().contains("cannot be read"), "{damaged}");
            assert!(replace(folder.path(), None, Some(&print(1, "base", Went::Well, "new"))).is_err());
            assert_eq!(std::fs::read_to_string(file(folder.path())).unwrap(), damaged);
        }
    }

    #[test]
    fn a_damaged_entry_is_kept_beside_the_good_ones() {
        let folder = tempfile::tempdir().unwrap();
        let bare = r#"{"went":"Well","about":{"plate":1,"result":"base"}}"#;
        let newer = r#"{"went":"Warped","about":{"plate":1,"result":"base"},"extra":1}"#;
        std::fs::write(file(folder.path()), format!("[{bare},{newer},7]")).unwrap();
        let notes = load(folder.path()).unwrap();
        assert_eq!((notes.len(), notes.unreadable(), notes.on(Some(1), "base").count()), (3, 2, 1));
        let after = replace(folder.path(), None, Some(&print(1, "base", Went::Well, "new"))).unwrap();
        assert_eq!((after.len(), after.unreadable()), (4, 2));
        let stored = std::fs::read_to_string(file(folder.path())).unwrap();
        assert!(stored.contains(newer) && stored.contains(",7,"), "{stored}");
    }

    #[test]
    fn a_save_that_fails_is_reported_and_keeps_what_was_there() {
        let folder = tempfile::tempdir().unwrap();
        replace(folder.path(), None, Some(&print(1, "base", Went::Well, "kept"))).unwrap();
        std::fs::create_dir(folder.path().join("notes.json.part")).unwrap();
        let failed = replace(folder.path(), None, Some(&print(1, "base", Went::Loose, "lost?")));
        assert!(failed.err().unwrap().starts_with("Cannot save the note"));
        assert_eq!(texts(&load(folder.path()).unwrap()), ["kept"]);
        let gone = folder.path().join("deleted");
        assert!(replace(&gone, None, Some(&print(1, "base", Went::Well, ""))).is_err(), "the run is gone");
    }
}
