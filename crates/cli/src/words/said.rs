//! Looks for words in all transcripts. What was read stays in memory as plain sentences: a year of calls is hundreds of
//! megabytes of `transcript.json`, which is too much to read again for every letter that is typed.
use anyhow::Result;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    time::SystemTime,
};
use xdm100_core::{
    said::{Found, Query, Sentence, find, sentences},
    words::Transcript,
};

#[derive(Default)]
pub struct Kept {
    files: HashMap<PathBuf, File>,
    /// The names and terms these sentences are spelled with.
    vocabulary: Vec<String>,
}

struct File {
    /// When the file was written and its length, which change with a new transcript and with a cut.
    stamp: (SystemTime, u64),
    said: Rc<[Sentence]>,
}

fn stamp(dir: &Path) -> Option<(SystemTime, u64)> {
    let file = fs::metadata(dir.join("transcript.json")).ok()?;
    Some((file.modified().ok()?, file.len()))
}

impl Kept {
    pub fn find(&mut self, query: Query, vocabulary: &[String], load: impl Fn(&Path) -> Result<Option<Transcript>>) -> Found {
        if self.vocabulary != vocabulary {
            self.files.clear();
            self.vocabulary = vocabulary.to_vec();
        }
        // The words of a deleted recording are forgotten.
        self.files.retain(|dir, _| dir.exists());
        find(query, |dir| {
            let Some(now) = stamp(dir) else {
                self.files.remove(dir);
                return None;
            };
            if let Some(file) = self.files.get(dir).filter(|file| file.stamp == now) {
                return Some(file.said.clone());
            }
            let transcript = load(dir).unwrap_or_else(|e| {
                eprintln!("transcript of {}: {e:#}", dir.display());
                None
            });
            let said: Rc<[Sentence]> = sentences(&transcript?).into();
            self.files.insert(dir.into(), File { stamp: now, said: said.clone() });
            Some(said)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_file_is_read_again_only_when_it_has_changed() {
        let root = tempfile::tempdir().unwrap();
        let [one, two] = ["one", "two"].map(|name| root.path().join(name));
        fs::create_dir(&one).unwrap();
        fs::create_dir(&two).unwrap();
        let write = |text: &str| {
            let json = format!(r#"{{"said":[{{"who":"you","words":[{{"start":3.0,"end":3.5,"text":"{text}"}}]}}]}}"#);
            fs::write(one.join("transcript.json"), json).unwrap();
        };
        let reads = Cell::new(0);
        let load = |dir: &Path| {
            reads.set(reads.get() + 1);
            Ok(Some(serde_json::from_slice(&fs::read(dir.join("transcript.json"))?)?))
        };
        let mut kept = Kept::default();
        let mut ask = |words: &str, vocabulary: &[String]| {
            let within = vec![one.clone(), two.clone()];
            kept.find(Query { words: words.into(), within }, vocabulary, load)
        };
        write("Printer.");
        let found = ask("print", &[]);
        assert_eq!((found.places[0].hits[0].sentence.start, &found.no_text), (3.0, &vec![two.clone()]));
        assert!(ask("scanner", &[]).places.is_empty());
        assert_eq!(reads.get(), 1);
        write("Scanners.");
        assert_eq!(ask("scanner", &[]).places.len(), 1);
        assert_eq!(reads.get(), 2);
        ask("scanner", &["ForNAV".into()]);
        assert_eq!(reads.get(), 3, "another vocabulary can spell the words in another way");
        fs::remove_dir_all(&one).unwrap();
        assert_eq!(ask("scanner", &["ForNAV".into()]).no_text.len(), 2);
    }

    #[test]
    #[ignore = "measures, for a year of calls"]
    fn how_long_a_search_takes() {
        let root = tempfile::tempdir().unwrap();
        let word = |i: usize| format!(r#"{{"start":{0}.123456,"end":{0}.523456,"text":"{1}"}}"#, i / 3, ["warehouse", "the", "again.", "Tuesday", "of"][i % 5]);
        let json = format!(r#"{{"said":[{{"who":"you","words":[{}]}}]}}"#, (0..9000).map(word).collect::<Vec<_>>().join(","));
        let within: Vec<PathBuf> = (0..300).map(|i| root.path().join(i.to_string())).collect();
        for dir in &within {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join("transcript.json"), &json).unwrap();
        }
        let load = |dir: &Path| Ok(Some(serde_json::from_slice(&fs::read(dir.join("transcript.json"))?)?));
        let mut kept = Kept::default();
        for words in ["warehouse tue", "printer", "again"] {
            let from = std::time::Instant::now();
            let found = kept.find(Query { words: words.into(), within: within.clone() }, &[], load);
            println!("{words}: {} places in {:?}", found.places.len() + found.others, from.elapsed());
        }
    }
}
