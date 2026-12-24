//! Finds something that was said, in the transcripts of many recordings.
use crate::{
    transcript::{ends_sentence, is_cut, letters},
    words::{Transcript, Who},
};
use serde::{Deserialize, Serialize};
use std::{
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
};

/// The most sentences in one answer, and the most of one recording, so that a long call does not hide the others.
pub const MOST: usize = 50;
pub const EACH: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    /// All of them must be in one sentence, in any order. The start of a word is enough.
    pub words: String,
    /// The folders of the recordings to look in. The answer keeps their order.
    pub within: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sentence {
    /// Seconds from the start of the recording.
    pub start: f64,
    pub end: f64,
    pub who: Option<Who>,
    pub text: String,
    /// The parts of `text` that the user left out of copies.
    pub cut: Vec<Range<usize>>,
}

impl Sentence {
    /// Nothing of it is left in a copy.
    pub fn left_out(&self) -> bool {
        self.cut.first() == Some(&(0..self.text.len()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    pub sentence: Sentence,
    /// Where the words are in its text, in order and apart.
    pub marks: Vec<Range<usize>>,
}

/// The sentences of one recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub dir: PathBuf,
    /// In the order they were said.
    pub hits: Vec<Hit>,
    /// How many more there are in this recording.
    pub more: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// What was asked, to tell an old answer from a new one.
    pub query: Query,
    pub places: Vec<Place>,
    /// How many more recordings have it.
    pub others: usize,
    /// The recordings that have no transcript.
    pub no_text: Vec<PathBuf>,
}

/// A transcript as its sentences. A paragraph ends the sentence too.
pub fn sentences(transcript: &Transcript) -> Vec<Sentence> {
    let parts = transcript.said.iter().flat_map(|said| {
        said.words.split_inclusive(|word| ends_sentence(&word.text)).map(move |words| (said.who, words))
    });
    parts
        .map(|(who, words)| {
            let (mut text, mut cut) = (String::new(), Vec::<Range<usize>>::new());
            for word in words {
                if !text.is_empty() {
                    text.push(' ');
                }
                let from = text.len();
                text += &word.text;
                if is_cut(&transcript.cuts, word) {
                    match cut.last_mut() {
                        Some(last) if last.end + 1 == from => last.end = text.len(),
                        _ => cut.push(from..text.len()),
                    }
                }
            }
            let end = words.last().map_or(0.0, |word| word.end);
            Sentence { start: words[0].start, end, who, text, cut }
        })
        .collect()
}

/// `read` gives the sentences of a recording, or `None` when it has no transcript.
pub fn find(query: Query, mut read: impl FnMut(&Path) -> Option<Rc<[Sentence]>>) -> Found {
    let wanted = words(&query.words);
    let mut found = Found::default();
    let mut shown = 0;
    for dir in &query.within {
        let Some(said) = read(dir) else {
            found.no_text.push(dir.clone());
            continue;
        };
        let mut place = Place { dir: dir.clone(), hits: vec![], more: 0 };
        for sentence in said.iter() {
            let Some(marks) = marks(&sentence.text, &wanted) else { continue };
            if place.hits.len() < EACH && shown < MOST {
                place.hits.push(Hit { sentence: sentence.clone(), marks });
                shown += 1;
            } else {
                place.more += 1;
            }
        }
        if !place.hits.is_empty() {
            found.places.push(place);
        } else if place.more > 0 {
            found.others += 1;
        }
    }
    found.query = query;
    found
}

fn apostrophe(c: char) -> bool {
    matches!(c, '\'' | '’')
}

fn words(text: &str) -> Vec<String> {
    let words = text.split(|c: char| !c.is_alphanumeric() && !apostrophe(c)).map(letters);
    words.filter(|word| !word.is_empty()).collect()
}

/// Where words begin. The second part of "access-point" and of "MobileNAV" counts too.
fn starts(text: &str) -> Vec<usize> {
    let (mut before, mut last) = (None::<char>, None::<char>);
    let mut starts = vec![];
    for (at, c) in text.char_indices() {
        let first = match last {
            // The "t" of "don't" does not begin a word.
            Some(l) if apostrophe(l) => !before.is_some_and(char::is_alphanumeric),
            Some(l) => !l.is_alphanumeric() || l.is_lowercase() && c.is_uppercase(),
            None => true,
        };
        if c.is_alphanumeric() && first {
            starts.push(at);
        }
        (before, last) = (last, Some(c));
    }
    starts
}

/// Punctuation inside a word does not matter, so "email" finds "e-mail".
fn begins(text: &str, word: &str) -> bool {
    let mut said = text
        .chars()
        .take_while(|c| !c.is_whitespace())
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase);
    word.chars().all(|c| said.next() == Some(c))
}

/// The fewest letters that are looked for inside a word.
const WITHIN: usize = 4;

/// What stands between spaces, without the punctuation after it.
fn pieces(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.split(char::is_whitespace).map(move |piece| {
        // `split` gives parts of `text`, so their place in it is known. `str::substr_range` would say it and is not
        // stable yet.
        let at = piece.as_ptr() as usize - text.as_ptr() as usize;
        at..at + piece.trim_end_matches(|c: char| !c.is_alphanumeric()).len()
    })
}

/// Where the wanted words are, each marked to its end. `None` unless all of them are there.
fn marks(text: &str, wanted: &[String]) -> Option<Vec<Range<usize>>> {
    let starts = starts(text);
    let mut all: Vec<Range<usize>> = vec![];
    for word in wanted {
        let before = all.len();
        all.extend(starts.iter().filter(|at| begins(&text[**at..], word)).map(|&at| {
            let rest = text[at..].split(char::is_whitespace).next().unwrap_or_default();
            at..at + rest.trim_end_matches(|c: char| !c.is_alphanumeric()).len()
        }));
        // No word begins with it. A longer one may be the second half of a word written as one, as "house" is of
        // "warehouse". Short ones are not looked for there: "art" is in "start" and in "party".
        if all.len() == before && word.chars().count() >= WITHIN {
            all.extend(pieces(text).filter(|piece| letters(&text[piece.clone()]).contains(word.as_str())));
        }
        if all.len() == before {
            return None;
        }
    }
    all.sort_by_key(|mark| mark.start);
    all.dedup_by(|next, mark| {
        let same = next.start <= mark.end;
        if same {
            mark.end = mark.end.max(next.end);
        }
        same
    });
    (!all.is_empty()).then_some(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::{Said, Word};

    /// One word a second.
    fn said(who: Option<Who>, from: usize, text: &str) -> Said {
        let word = |(i, text): (usize, &str)| Word { start: (from + i) as f64, end: (from + i) as f64 + 0.5, text: text.into() };
        Said { who, words: text.split(' ').enumerate().map(word).collect() }
    }

    fn marked(text: &str, query: &str) -> Option<Vec<String>> {
        Some(marks(text, &words(query))?.into_iter().map(|mark| text[mark].to_owned()).collect())
    }

    #[test]
    fn every_word_must_be_there_in_any_order() {
        let text = "So I have asked for another access point.";
        assert_eq!(marked(text, "point ACCESS"), Some(vec!["access".into(), "point".into()]));
        assert_eq!(marked(text, "access, asked!"), Some(vec!["asked".into(), "access".into()]));
        assert_eq!(marked(text, "access printer"), None);
        assert_eq!(marked(text, " ?! "), None, "no words find nothing");
    }

    #[test]
    fn the_start_of_a_word_is_enough_and_its_middle_is_not() {
        assert_eq!(marked("An appointment, pointless.", "point"), Some(vec!["pointless".into()]));
        assert_eq!(marked("The access-point and MobileNAV.", "nav point"), Some(vec!["point".into(), "NAV".into()]));
        assert_eq!(marked("I don’t e-mail 'them'.", "don't email them"), Some(vec!["don’t".into(), "e-mail".into(), "them".into()]));
        assert_eq!(marked("I don't.", "t"), None);
        assert_eq!(marked("The warehouse trial, twice.", "house"), Some(vec!["warehouse".into()]), "the second half of a long word");
        assert_eq!(marked("A warehouse, a house.", "house"), Some(vec!["house".into()]), "a word that begins with it comes first");
        assert_eq!(marked("We start the party.", "art"), None, "three letters are too few to look for inside words");
        assert_eq!(marked("Straße in İzmir, ÉTÉ", "strasse"), None);
        assert_eq!(marked("Straße in İzmir, ÉTÉ", "été straße"), Some(vec!["Straße".into(), "ÉTÉ".into()]));
    }

    #[test]
    fn a_paragraph_is_split_into_sentences_with_their_times_and_cuts() {
        let said = vec![said(Some(Who::You), 0, "Yes. We need two of them."), said(Some(Who::Them), 10, "Fine")];
        let all = sentences(&Transcript { said, cuts: vec![[2.9, 4.8], [9.0, 12.0]] });
        let texts: Vec<_> = all.iter().map(|s| (s.start, s.text.as_str())).collect();
        assert_eq!(texts, [(0.0, "Yes."), (1.0, "We need two of them."), (10.0, "Fine")]);
        assert_eq!((all[1].end, all[1].who), (5.5, Some(Who::You)));
        assert_eq!(all[1].cut, vec![8..14; 1], "two words side by side are one part");
        assert!(!all[1].left_out() && all[2].left_out());
    }

    #[test]
    fn one_long_call_does_not_hide_the_others() {
        let talk = |n: usize| -> Option<Rc<[Sentence]>> {
            let said = vec![said(None, 0, &vec!["Point."; n].join(" "))];
            Some(sentences(&Transcript { said, cuts: vec![] }).into())
        };
        let within: Vec<PathBuf> = ["long", "none", "empty", "other"].map(PathBuf::from).into();
        let query = Query { words: "point".into(), within };
        let found = find(query.clone(), |dir| match dir.to_str() {
            Some("long") => talk(60),
            Some("other") => talk(2),
            Some("empty") => Some(Rc::new([])),
            _ => None,
        });
        assert_eq!(found.query, query);
        let counts: Vec<_> = found.places.iter().map(|p| (p.dir.to_str().unwrap(), p.hits.len(), p.more)).collect();
        assert_eq!(counts, [("long", EACH, 60 - EACH), ("other", 2, 0)]);
        assert_eq!(found.no_text, [PathBuf::from("none")]);

        let within = (0..20).map(|i| PathBuf::from(i.to_string())).collect();
        let found = find(Query { words: "point".into(), within }, |_| talk(60));
        assert_eq!(found.places.iter().map(|p| p.hits.len()).sum::<usize>(), MOST);
        assert_eq!(found.places.len() + found.others, 20);
    }
}
