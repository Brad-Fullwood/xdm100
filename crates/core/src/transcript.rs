//! What can be done with a transcript: cuts, spelling, and text for files.
use crate::words::{Said, TextFormat, Transcript, Who, Word};
use std::ops::Range;

/// A longer silence between words counts as a long pause, in seconds.
pub const LONG_PAUSE: f64 = 1.5;
/// How much of a long pause stays on each side.
const PAUSE_KEPT: f64 = 0.3;
/// A cut reaches at most this far into the silence around its words.
const REACH: f64 = 0.5;
/// An export overlaps the two sides of a cut by this much.
const JOIN: f64 = 0.01;
/// A longer silence starts a new paragraph.
const PARAGRAPH_PAUSE: f64 = 1.5;
/// A paragraph ends with the first sentence after this many words, or at the longest length.
const PARAGRAPH_WORDS: usize = 40;
const PARAGRAPH_MAX: usize = 80;
/// Names and terms of more words than this are not looked for.
const TERM_WORDS: usize = 5;
/// The most letters in one subtitle, and the most seconds it stays.
const SUBTITLE_LETTERS: usize = 80;
const SUBTITLE_SECONDS: f64 = 6.0;

/// Splits what one person said into paragraphs.
pub fn paragraphs(who: Option<Who>, words: Vec<Word>) -> Vec<Said> {
    let mut said: Vec<Said> = vec![];
    for word in words {
        let last = said.last().map(|s| s.words.as_slice()).unwrap_or_default();
        let new = last.last().is_none_or(|before| {
            word.start - before.end > PARAGRAPH_PAUSE
                || last.len() >= PARAGRAPH_MAX
                || last.len() >= PARAGRAPH_WORDS && ends_sentence(&before.text)
        });
        if new {
            said.push(Said { who, words: vec![] });
        }
        said.last_mut().expect("one was just added").words.push(word);
    }
    said
}

pub(crate) fn ends_sentence(text: &str) -> bool {
    text.ends_with(['.', '?', '!'])
}

/// What [`spell`] compares: no capitals, spaces or marks.
pub fn letters(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Spells names and terms the way the user wrote them: "mobile nav" becomes "MobileNAV".
/// Capitals and spaces do not matter, every letter does.
pub fn spell(words: Vec<Word>, vocabulary: &[String]) -> Vec<Word> {
    let terms: Vec<(String, &str)> = vocabulary
        .iter()
        .map(|term| (letters(term), term.trim()))
        .filter(|(letters, _)| !letters.is_empty())
        .collect();
    let mut spelled = vec![];
    let mut rest = words.as_slice();
    while let [first, after @ ..] = rest {
        let found = (1..=rest.len().min(TERM_WORDS)).rev().find_map(|n| {
            let text = term_text(&rest[..n], &terms)?;
            Some((n, Word { start: first.start, end: rest[n - 1].end, text }))
        });
        if let Some((n, word)) = found {
            spelled.push(word);
            rest = &rest[n..];
        } else {
            spelled.push(first.clone());
            rest = after;
        }
    }
    spelled
}

fn term_text(words: &[Word], terms: &[(String, &str)]) -> Option<String> {
    // Punctuation between two words means they are not one name.
    let inner = words.len() - 1;
    if words[..inner].iter().any(|w| w.text.ends_with(|c: char| !c.is_alphanumeric())) {
        return None;
    }
    let all = words.iter().map(|w| w.text.as_str()).collect::<String>();
    let core = all.trim_matches(|c: char| !c.is_alphanumeric());
    let (before, after) = all.split_once(core)?;
    let (core, owner) = ["'s", "’s"]
        .iter()
        .find_map(|s| Some((core.strip_suffix(s)?, *s)))
        .unwrap_or((core, ""));
    let core = letters(core);
    let (_, term) = terms.iter().find(|(letters, _)| *letters == core)?;
    Some(format!("{before}{term}{owner}{after}"))
}

/// "New line" and "new paragraph" as spoken commands in dictated text.
pub fn spoken_lines(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < words.len() {
        let here = letters(words[i]);
        let next = words.get(i + 1).map(|w| letters(w)).unwrap_or_default();
        // "A new line of shoes" is not a command.
        let before = i.checked_sub(1).map(|b| words[b].to_lowercase()).unwrap_or_default();
        let described = ["a", "an", "the", "this", "that", "each", "every", "any", "one", "our", "my", "your", "their"]
            .contains(&before.as_str());
        let command = match (here.as_str(), next.as_str()) {
            ("new", "line") => Some(("\n", 2)),
            ("new", "paragraph") => Some(("\n\n", 2)),
            ("newline", _) => Some(("\n", 1)),
            _ => None,
        };
        if let Some((lines, n)) = command
            && !described
            && !words[i..i + n - 1].iter().any(|w| w.ends_with(['.', ',']))
        {
            out.truncate(out.trim_end_matches(' ').len());
            out += lines;
            i += n;
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push(' ');
        }
        if out.ends_with('\n') {
            let mut chars = words[i].chars();
            out.extend(chars.next().into_iter().flat_map(char::to_uppercase));
            out += chars.as_str();
        } else {
            out += words[i];
        }
        i += 1;
    }
    out
}

/// Adds parts to the cuts, which stay in order and apart.
pub fn leave_out(cuts: &[[f64; 2]], parts: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut all: Vec<_> = cuts.iter().chain(parts).copied().filter(|[a, b]| b > a).collect();
    all.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut joined: Vec<[f64; 2]> = vec![];
    for [start, end] in all {
        match joined.last_mut() {
            Some(last) if start <= last[1] => last[1] = last[1].max(end),
            _ => joined.push([start, end]),
        }
    }
    joined
}

/// Number of frames after the streaming exporter overlaps the retained pieces.
/// The overlap is bounded by both neighbours, even for cuts only a few frames apart.
pub fn edited_len(len: usize, rate: u32, cuts: &[[f64; 2]]) -> usize {
    let fade = (rate / 100) as usize;
    retained_frames(len, rate, cuts).fold(0usize, |total, range| {
        total + (range.len() - fade.min(total).min(range.len()))
    })
}

/// Whole frames that an audio copy keeps before joining the pieces. The midpoint
/// used to cross out a word cannot tell whether either side still has sound.
pub fn retained_frames(len: usize, rate: u32, cuts: &[[f64; 2]]) -> impl Iterator<Item = Range<usize>> {
    let at = move |secs: f64| ((secs.max(0.0) * f64::from(rate)) as usize).min(len);
    let mut from = 0;
    cuts.iter().map(Some).chain([None]).filter_map(move |cut| {
        let end = cut.map_or(len, |c| at(c[0])).max(from);
        let range = from..end;
        from = cut.map_or(len, |c| at(c[1])).max(end);
        (!range.is_empty()).then_some(range)
    })
}

pub fn is_cut(cuts: &[[f64; 2]], word: &Word) -> bool {
    let middle = f64::midpoint(word.start, word.end);
    cut_at(cuts, middle).is_some()
}

/// The cut a moment falls in.
pub fn cut_at(cuts: &[[f64; 2]], time: f64) -> Option<[f64; 2]> {
    let next = cuts.partition_point(|cut| cut[1] <= time);
    cuts.get(next).copied().filter(|cut| cut[0] <= time)
}

/// How much sound before `time` the cuts leave.
fn kept_before(cuts: &[[f64; 2]], time: f64) -> f64 {
    let gone: f64 = cuts
        .iter()
        .take_while(|cut| cut[0] < time)
        .map(|cut| cut[1].min(time) - cut[0] + if cut[0] > 0.0 { JOIN } else { 0.0 })
        .sum();
    (time - gone).max(0.0)
}

/// How long a copy will be, in seconds.
pub fn kept(cuts: &[[f64; 2]], duration: f64) -> f64 {
    let inner = cuts.last().is_none_or(|cut| cut[1] < duration);
    let extra = if inner { 0.0 } else { JOIN };
    (kept_before(cuts, duration) + extra).min(duration)
}

impl Transcript {
    pub fn words(&self) -> impl Iterator<Item = &Word> {
        self.said.iter().flat_map(|s| &s.words)
    }

    /// The part to cut for the words from `start` to `end`, up to the middle of the silence on
    /// each side.
    pub fn part(&self, start: f64, end: f64) -> [f64; 2] {
        let before = self.words().map(|w| w.end).filter(|&t| t <= start).fold(0.0, f64::max);
        let after = self.words().map(|w| w.start).filter(|&t| t >= end).fold(f64::MAX, f64::min);
        [
            f64::midpoint(before, start).max(start - REACH),
            (end + (after - end) / 2.0).min(end + REACH),
        ]
    }

    /// Long silences between words that no cut covers yet, without the part of each that stays.
    pub fn long_pauses(&self) -> Vec<[f64; 2]> {
        let mut words: Vec<_> = self.words().collect();
        words.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut pauses = vec![];
        let mut end = f64::MAX;
        for word in words {
            if word.start - end > LONG_PAUSE {
                pauses.push([end + PAUSE_KEPT, word.start - PAUSE_KEPT]);
            }
            end = if end == f64::MAX { word.end } else { end.max(word.end) };
        }
        pauses.retain(|&[a, b]| cut_at(&self.cuts, f64::midpoint(a, b)).is_none());
        pauses
    }

    /// "Um" and "uh" that no cut covers yet.
    pub fn fillers(&self) -> Vec<[f64; 2]> {
        self.words()
            .filter(|w| ["um", "umm", "uhm", "uh", "uhh", "erm"].contains(&letters(&w.text).as_str()))
            .filter(|w| !is_cut(&self.cuts, w))
            .map(|w| self.part(w.start, w.end))
            .collect()
    }

    /// The text of a copy: words left out are not in it, and times are those of the copy.
    pub fn to_text(&self, name: &str, format: TextFormat) -> String {
        let said = self.said.iter().filter_map(|s| {
            let words: Vec<_> = s.words.iter().filter(|w| !is_cut(&self.cuts, w)).cloned().collect();
            (!words.is_empty()).then_some(Said { who: s.who, words })
        });
        let speaker = |who: Option<Who>| match who {
            Some(Who::You) => "You",
            Some(Who::Them) => "Them",
            None => "",
        };
        match format {
            TextFormat::Plain => said
                .map(|s| match speaker(s.who) {
                    "" => s.text() + "\n",
                    who => format!("{who}: {}\n", s.text()),
                })
                .collect::<Vec<_>>()
                .join("\n"),
            TextFormat::Markdown => {
                let parts = said.map(|s| {
                    let head = format!("{} {}", speaker(s.who), clock(kept_before(&self.cuts, s.start())));
                    format!("\n**{}**\n\n{}\n", head.trim(), s.text())
                });
                format!("# {name}\n{}", parts.collect::<String>())
            }
            TextFormat::Srt => {
                let mut titles: Vec<Said> = vec![];
                for s in said {
                    for (i, word) in s.words.into_iter().enumerate() {
                        let new = i == 0
                            || titles.last().is_none_or(|t| {
                                t.text().chars().count() + word.text.chars().count() >= SUBTITLE_LETTERS
                                    || word.end - t.start() > SUBTITLE_SECONDS
                                    || t.words.last().is_some_and(|w| ends_sentence(&w.text))
                            });
                        if new {
                            titles.push(Said { who: s.who, words: vec![] });
                        }
                        titles.last_mut().expect("one was just added").words.push(word);
                    }
                }
                let stamp = |time: f64| {
                    let ms = (kept_before(&self.cuts, time) * 1000.0).round() as u64;
                    let (s, ms) = (ms / 1000, ms % 1000);
                    format!("{:02}:{:02}:{:02},{ms:03}", s / 3600, s / 60 % 60, s % 60)
                };
                titles
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let end = t.words.last().map_or(0.0, |w| w.end);
                        let who = match speaker(t.who) {
                            "" => String::new(),
                            who => format!("{who}: "),
                        };
                        format!("{}\n{} --> {}\n{who}{}\n", i + 1, stamp(t.start()), stamp(end), t.text())
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        }
    }
}

/// A time as `1:02:03` or `2:03`.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One word a second, each half a second long.
    fn words(text: &str) -> Vec<Word> {
        let word = |(i, text): (usize, &str)| Word { start: i as f64, end: i as f64 + 0.5, text: text.into() };
        text.split(' ').enumerate().map(word).collect()
    }

    fn transcript(text: &str) -> Transcript {
        Transcript { said: paragraphs(None, words(text)), cuts: vec![] }
    }

    fn spelled(text: &str) -> String {
        let vocabulary = ["MobileNAV", "Business Central", "ForNAV"].map(String::from);
        Said { who: None, words: spell(words(text), &vocabulary) }.text()
    }

    #[test]
    fn names_are_spelled_as_written() {
        assert_eq!(spelled("Mobile nav talks to business central."), "MobileNAV talks to Business Central.");
        assert_eq!(spelled("(mobilenav's page, for Nav, too)"), "(MobileNAV's page, ForNAV, too)");
        let spoken = spell(words("a mobile nav b"), &["MobileNAV".into()]);
        assert_eq!((spoken[1].start, spoken[1].end, spoken.len()), (1.0, 2.5, 3));
    }

    #[test]
    fn other_words_are_not_changed() {
        for text in ["Navigate the mobile page for now.", "The business is central.", "It is mobile. Nav is off.", "- ' ...", "for navy"] {
            assert_eq!(spelled(text), text);
        }
        let empty = ["".to_string(), "--".to_string()];
        assert_eq!(spell(words("- a"), &empty), words("- a"));
    }

    #[test]
    fn spoken_lines_are_commands_unless_described() {
        assert_eq!(spoken_lines("Dear all, new line. thanks for coming."), "Dear all,\nThanks for coming.");
        assert_eq!(spoken_lines("One. New paragraph. Two. Newline three"), "One.\n\nTwo.\nThree");
        assert_eq!(spoken_lines("New line."), "\n");
        assert_eq!(spoken_lines("It is a new line of shoes."), "It is a new line of shoes.");
        assert_eq!(spoken_lines("Something new. Line two."), "Something new. Line two.");
    }

    #[test]
    fn cuts_stay_in_order_and_apart() {
        let cuts = leave_out(&[[1.0, 2.0], [5.0, 6.0]], &[[1.5, 3.0], [8.0, 7.0], [6.0, 7.0], [0.0, 0.5]]);
        assert_eq!(cuts, [[0.0, 0.5], [1.0, 3.0], [5.0, 7.0]]);
        assert_eq!(cut_at(&cuts, 1.0), Some([1.0, 3.0]));
        assert_eq!(cut_at(&cuts, 3.0), None);
        assert_eq!(cut_at(&cuts, 9.0), None);
    }

    #[test]
    fn the_length_of_a_copy_counts_the_overlap_at_joins() {
        assert!((kept(&[[2.0, 4.0]], 10.0) - 7.99).abs() < 1e-9);
        assert!((kept(&[[0.0, 4.0]], 10.0) - 6.0).abs() < 1e-9);
        assert!((kept(&[[4.0, 10.0]], 10.0) - 4.0).abs() < 1e-9);
        assert!((kept(&[], 10.0) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_part_reaches_the_middle_of_the_silence() {
        let t = transcript("a b c");
        assert_eq!(t.part(1.0, 1.5), [0.75, 1.75]);
        assert_eq!(t.part(2.0, 2.5), [1.75, 3.0]);
    }

    #[test]
    fn pauses_and_fillers_are_found_once() {
        let mut t = transcript("So um, umbrella uh");
        t.said[0].words.push(Word { start: 10.0, end: 10.5, text: "end".into() });
        assert_eq!(t.fillers().len(), 2);
        assert_eq!(t.long_pauses(), [[3.8, 9.7]]);
        t.cuts = leave_out(&t.fillers(), &t.long_pauses());
        assert!(t.fillers().is_empty() && t.long_pauses().is_empty());
        assert_eq!(t.to_text("", TextFormat::Plain), "So umbrella end\n");
    }

    #[test]
    fn paragraphs_end_at_pauses_and_sentences() {
        let mut long = words(&["word"; 100].join(" "));
        long[44].text = "word.".into();
        long[99].start = 200.0;
        let lengths: Vec<_> = paragraphs(None, long).iter().map(|s| s.words.len()).collect();
        assert_eq!(lengths, [45, 54, 1]);
    }

    #[test]
    fn files_hold_the_text_of_the_copy() {
        let mut t = transcript("One. two three");
        t.said[0].who = Some(Who::You);
        t.cuts = vec![[0.75, 1.75]];
        assert_eq!(t.to_text("Talk", TextFormat::Markdown), "# Talk\n\n**You 0:00**\n\nOne. three\n");
        assert_eq!(t.to_text("Talk", TextFormat::Plain), "You: One. three\n");
        assert_eq!(
            t.to_text("Talk", TextFormat::Srt),
            "1\n00:00:00,000 --> 00:00:00,500\nYou: One.\n\n2\n00:00:00,990 --> 00:00:01,490\nYou: three\n"
        );
    }
}
