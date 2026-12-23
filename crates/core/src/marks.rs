//! Names for the moments marked in a call. The mark itself is kept without a name, because the words
//! are only known once there is a transcript.
use crate::{
    recording::Marker,
    words::{Transcript, Word},
};

/// A mark is about what was said in these seconds before it.
const BEFORE: f64 = 10.0;
/// Words in a name.
const WORDS: usize = 6;
/// "Okay." or the first word of the next sentence says less than the sentence before it.
const ENOUGH: usize = 3;

/// A mark as it is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub label: String,
    /// Where to play from. One made in a call comes after the words it is about.
    pub from: f64,
}

/// The mark at place `i` of a recording.
pub fn name(marker: &Marker, i: usize, transcript: Option<&Transcript>) -> Named {
    let at = marker.time_secs;
    if !marker.label.is_empty() {
        return Named { label: marker.label.clone(), from: at };
    }
    transcript.and_then(|t| said_before(t, at)).unwrap_or_else(|| Named {
        label: format!("Mark {}", i + 1),
        from: (at - BEFORE).max(0.0),
    })
}

/// The sentence that was being said at that moment, or else the last one before it.
fn said_before(transcript: &Transcript, at: f64) -> Option<Named> {
    let since = at - BEFORE;
    let near = |words: &&[Word]| words.first().is_some_and(|w| w.start <= at) && words.last().is_some_and(|w| w.end >= since);
    // Both sides can talk at once, so the last sentence in the list need not be the last one said.
    let rank = |words: &[Word]| {
        let begun = words.iter().filter(|w| w.start <= at).count();
        (begun >= ENOUGH, words[words.len() - 1].end.min(at), words[0].start)
    };
    // `transcript::paragraphs` ends its parts after many words, so sentences are found here.
    let sentence = transcript
        .said
        .iter()
        .map(|said| said.words.as_slice())
        .filter(near)
        .flat_map(|words| words.split_inclusive(|w| w.text.ends_with(['.', '?', '!'])))
        .filter(near)
        .max_by(|a, b| {
            let (a, b) = (rank(a), rank(b));
            a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.total_cmp(&b.2))
        })?;
    // Of a very long one, the part near the mark.
    let heard = sentence.partition_point(|w| w.end < since);
    let first = heard.min(sentence.len().saturating_sub(WORDS));
    let rest = &sentence[first..];
    // One word more is shorter than saying that it is missing.
    let shown = if rest.len() <= WORDS + 1 { rest } else { &rest[..WORDS] };
    let text = shown.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    let text = text.trim_end_matches(['.', ',', ';', ':']);
    let (before, after) = (if first > 0 { "…" } else { "" }, if shown.len() < rest.len() { "…" } else { "" });
    (!text.is_empty()).then(|| Named { label: format!("{before}{text}{after}"), from: rest[0].start })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::{Said, Who};

    /// A word each half second.
    fn said(who: Who, from: f64, text: &str) -> Said {
        let word = |(i, word): (usize, &str)| {
            let start = from + i as f64 * 0.5;
            Word { start, end: start + 0.4, text: word.into() }
        };
        Said { who: Some(who), words: text.split(' ').enumerate().map(word).collect() }
    }

    fn at(time_secs: f64, said: &[Said]) -> Named {
        let transcript = Transcript { said: said.to_vec(), cuts: vec![] };
        name(&Marker { time_secs, label: String::new() }, 1, Some(&transcript))
    }

    #[test]
    fn a_mark_is_named_by_the_sentence_being_said() {
        let talk = [said(Who::Them, 20.0, "Right then. It arrives on Thursday the fourteenth of January at noon.")];
        // "Thursday" is being said.
        assert_eq!(at(22.6, &talk), Named { label: "It arrives on Thursday the fourteenth…".into(), from: 21.0 });
    }

    #[test]
    fn a_mark_after_a_sentence_is_named_by_it() {
        let talk = [said(Who::Them, 20.0, "It arrives on Thursday morning.")];
        assert_eq!(at(31.0, &talk).label, "It arrives on Thursday morning");
        assert_eq!(at(33.0, &talk), Named { label: "Mark 2".into(), from: 23.0 }, "too long ago");
        assert_eq!(at(5.0, &talk), Named { label: "Mark 2".into(), from: 0.0 }, "not said yet");
    }

    #[test]
    fn a_yes_or_a_new_start_does_not_take_the_name() {
        let talk = [
            said(Who::Them, 20.0, "It arrives on Thursday morning. Now the printer has a fault."),
            said(Who::You, 22.6, "Okay."),
        ];
        assert_eq!(at(22.7, &talk).label, "It arrives on Thursday morning");
        assert_eq!(at(24.0, &talk).label, "Now the printer has a fault");
        // With nothing else to go by, it does.
        assert_eq!(at(23.0, &talk[1..]).label, "Okay");
    }

    #[test]
    fn the_last_one_said_counts_whoever_said_it() {
        let talk = [
            said(Who::You, 10.0, "When does it get here?"),
            said(Who::You, 20.0, "I will write that down."),
            said(Who::Them, 13.0, "On Thursday at noon."),
        ];
        assert_eq!(at(16.0, &talk).label, "On Thursday at noon");
        assert_eq!(at(12.6, &talk).label, "When does it get here?");
    }

    #[test]
    fn a_sentence_without_an_end_is_named_by_the_part_near_the_mark() {
        let long = (0..80).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
        let named = at(35.0, &[said(Who::Them, 0.0, &long)]);
        assert_eq!(named, Named { label: "…w50 w51 w52 w53 w54 w55…".into(), from: 25.0 });
        assert_eq!(at(0.0, &[said(Who::Them, 0.0, &long)]).from, 0.0);
    }

    #[test]
    fn a_name_the_user_gave_stays_and_so_does_its_place() {
        let marker = Marker { time_secs: 23.0, label: "Budget".into() };
        let transcript = Transcript { said: vec![said(Who::You, 20.0, "It arrives on Thursday.")], cuts: vec![] };
        assert_eq!(name(&marker, 0, Some(&transcript)), Named { label: "Budget".into(), from: 23.0 });
    }

    #[test]
    fn without_a_transcript_marks_are_counted() {
        let marker = Marker { time_secs: 23.0, label: String::new() };
        assert_eq!(name(&marker, 0, None), Named { label: "Mark 1".into(), from: 13.0 });
        assert_eq!(name(&marker, 2, Some(&Transcript::default())).label, "Mark 3");
    }
}
