//! What to come back to after a call: what you said you would do, and what the others asked.
//!
//! Phrase rules, not a language model: they work without a download, and on the text alone. They miss things and find
//! some that do not matter, so nothing here may be called complete.
use crate::{
    transcript::{clock, ends_sentence, is_cut},
    words::{Transcript, Who, Word},
};
use std::ops::Range;

/// "I will", and what makes it a promise.
enum Then {
    /// Whatever follows, except `NOT_A_PROMISE`.
    Anything,
    /// One of `JOBS`.
    Job,
    /// A job too, and only at the start of the sentence: "Will do", but not "that will do".
    JobAtStart,
}

/// How a promise begins, in lower case. `PADDING` between the words does not matter.
const PROMISES: &[(&str, Then)] = &[
    ("i will", Then::Anything),
    ("i'll", Then::Anything),
    ("i shall", Then::Anything),
    ("i'm going to", Then::Anything),
    ("i am going to", Then::Anything),
    ("i'm gonna", Then::Anything),
    ("i need to", Then::Anything),
    ("i'll need to", Then::Anything),
    ("i will need to", Then::Anything),
    ("leave it with me", Then::Anything),
    ("leave that with me", Then::Anything),
    ("consider it done", Then::Anything),
    ("i'm on it", Then::Anything),
    ("let me", Then::Job),
    ("i can", Then::Job),
    ("i should", Then::Job),
    ("i have to", Then::Job),
    ("i've got to", Then::Job),
    ("will", Then::JobAtStart),
    ("shall", Then::JobAtStart),
];

const JOBS: &[&str] = &[
    "arrange", "ask", "book", "call", "change", "chase", "check", "confirm", "create", "do", "double", "draft", "email",
    "find", "finish", "fix", "follow", "forward", "get", "look", "message", "order", "organise", "organize", "pass",
    "pick", "prepare", "put", "raise", "ring", "schedule", "send", "set", "share", "sort", "speak", "take", "talk",
    "test", "update", "write",
];

/// What takes the promise out of the words before it.
const NOT_A_PROMISE: &[&str] = &[
    "not", "never", "probably not",
    // Manners.
    "be honest", "be fair", "admit", "say", "see you", "speak to you", "talk to you", "let you go",
    // Over before the call is.
    "share my screen", "get this straight", "drop off", "jump off", "leave now", "go now",
    // A state, not something to do.
    "need", "know",
    // A place: "I'm going to the office". Names are told by their capital.
    "the", "a", "an", "my", "our",
];

/// "I don't think I will" is no promise.
const DOUBTS: &[&str] = &["don't think", "doubt", "not sure", "don't know", "unlikely"];

/// How a question begins, for when the speech model left the mark out: one of the first and then one of the second.
/// "When it is ready, we test" is not one, so most question words need their verb.
const QUESTIONS: &[(&[&str], &[&str])] = &[
    (&["can", "could", "would", "will", "is", "are", "was", "were", "does", "did", "has"], ANYBODY),
    (&["can", "could", "would", "will", "is", "are", "was", "were", "does", "did", "has"], ANYTHING),
    // "Do it", "have that ready" and "should that happen" are not questions.
    (&["do", "have"], ANYBODY),
    (&["should", "shall"], &["i", "we"]),
    (&["when", "what", "where", "how", "why", "who", "whose"], VERBS),
    (&["how"], &["about", "come", "far", "long", "many", "much", "often", "soon"]),
    (&["what"], &["about", "if", "kind", "time"]),
    (&["which"], &["day", "of", "one", "ones", "way"]),
    (&["why"], &["not"]),
    (&["who"], &["else", "tells", "wants", "needs", "knows"]),
    (&["any"], &["chance", "idea", "news", "update"]),
    (&["when's", "what's", "where's", "how's", "who's"], &[]),
];
const ANYBODY: &[&str] = &["i", "you", "we", "they", "he", "she", "anyone", "anybody", "someone", "somebody"];
const ANYTHING: &[&str] = &["it", "that", "this", "there", "the", "these", "those", "your", "our", "my"];
const VERBS: &[&str] = &[
    "is", "are", "was", "were", "do", "does", "did", "can", "could", "will", "would", "should", "shall", "has", "have",
];

/// What a request to somebody begins with: "Send me the picture." Words that open other sentences as often are not in it:
/// "Do it on Friday", "Have that ready", "Look, it is late", "Get well soon".
const ORDERS: &[&str] = &[
    "add", "arrange", "ask", "book", "bring", "call", "change", "check", "chase", "confirm", "copy", "draft", "email",
    "forward", "invite", "message", "move", "order", "prepare", "print", "put", "raise", "remind", "ring", "schedule",
    "send", "share", "tell", "update", "write",
];
/// "Can you send it" and "Would you mind closing the door" want something done. "Can you do Friday" is a question.
const ASKS_FOR: &[&str] = &["create", "find", "finish", "fix", "follow", "get", "give", "look", "mind", "pass", "pick", "set", "sort", "take", "test"];
const REQUESTS: &[&str] = &["let me know", "let us know", "make sure", "don't forget", "do not forget"];

/// Asked in every call, and answered in it. One more word may follow, as in "How are you today?"
const SMALL_TALK: &[&str] = &[
    "can you hear me", "can you see me", "can you see my screen", "can you see it", "how are you", "how are things",
    "how is it going", "how's it going", "are you there", "is anyone there",
];

/// Said before the sentence begins.
const LEAD_IN: &[&str] = &[
    "ah", "alright", "and", "but", "er", "erm", "good", "great", "hello", "hey", "hi", "no", "oh", "ok", "okay", "right",
    "so", "sure", "then", "uh", "um", "well", "yeah", "yep", "yes",
];

/// Changes nothing about what is meant.
const PADDING: &[&str] = &["also", "certainly", "definitely", "just", "please", "quickly", "um", "uh", "erm"];

/// These end with a dot in the middle of a sentence.
const SHORT_FORMS: &[&str] = &["mr.", "mrs.", "ms.", "dr.", "e.g.", "i.e.", "vs."];

/// "Right?" and "You sure?" ask for nothing that is still open after the call.
const TAG_WORDS: usize = 2;

/// "Will do", "I can do that" and "Leave it with me" say nothing on their own an hour later. Lead-ins do not count.
const SHORT_PROMISE: usize = 4;

/// What a short promise answers ended at most this many seconds before it.
const ANSWERED_WITHIN: f64 = 15.0;

/// "Fine, thanks" is not what a promise answers. The sentence before it is.
const MANNERS: &[&str] = &[
    "brilliant", "cheers", "fine", "lovely", "much", "perfect", "please", "so", "thank", "thanks", "very", "you",
];

/// Where a sentence is in the transcript. It never goes on into the next paragraph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sentence {
    pub said: usize,
    pub words: Range<usize>,
}

impl Sentence {
    pub fn of<'a>(&self, transcript: &'a Transcript) -> &'a [Word] {
        transcript.said.get(self.said).and_then(|s| s.words.get(self.words.clone())).unwrap_or_default()
    }

    /// Without the words that copies leave out.
    pub fn kept(&self, transcript: &Transcript) -> String {
        let kept: Vec<_> = self.of(transcript).iter().filter(|w| !is_cut(&transcript.cuts, w)).map(|w| w.text.as_str()).collect();
        kept.join(" ")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FollowUp {
    pub promised: Vec<Sentence>,
    /// What the others want you to do: "Send me the picture."
    pub requested: Vec<Sentence>,
    /// Their questions.
    pub asked: Vec<Sentence>,
    /// What the others said they would do.
    pub offered: Vec<Sentence>,
    /// The recording knows who spoke. Without that, promises and questions are of everyone, and nothing is a request.
    pub call: bool,
}

pub fn follow_up(transcript: &Transcript) -> FollowUp {
    let mut found = FollowUp { call: transcript.said.iter().any(|s| s.who.is_some()), ..FollowUp::default() };
    for (said, part) in transcript.said.iter().enumerate() {
        for words in sentences(&part.words) {
            let heard = Heard::new(&part.words[words.clone()]);
            if part.who != Some(Who::Them) && heard.promises() {
                found.promised.push(Sentence { said, words });
            } else if part.who == Some(Who::Them) && heard.promises() {
                found.offered.push(Sentence { said, words });
            // Without two sides it may be a talk that tells its listeners what to click.
            } else if part.who == Some(Who::Them) && heard.requests() {
                found.requested.push(Sentence { said, words });
            } else if part.who != Some(Who::You) && heard.asks() {
                found.asked.push(Sentence { said, words });
            }
        }
    }
    found
}

/// What the other side said just before a promise that is too short to stand alone. Nothing for any other
/// sentence, and nothing that copies leave out whole.
pub fn answered(transcript: &Transcript, promise: &Sentence) -> Option<Sentence> {
    let words = promise.of(transcript);
    let heard = Heard::new(words);
    let other = match transcript.said.get(promise.said)?.who? {
        Who::You => Who::Them,
        Who::Them => Who::You,
    };
    if heard.words.len() > SHORT_PROMISE || !heard.promises() {
        return None;
    }
    let at = words.first()?.start;
    // People talk over each other, so the paragraph before the promise need not have the last sentence before it.
    let near = |words: &[Word]| {
        words.first().is_some_and(|w| w.start < at) && words.last().is_some_and(|w| at - w.end <= ANSWERED_WITHIN)
    };
    let mut last: Option<(f64, Sentence)> = None;
    for (said, part) in transcript.said.iter().enumerate().filter(|(_, s)| s.who == Some(other) && near(&s.words)) {
        for range in sentences(&part.words) {
            let words = &part.words[range.clone()];
            if near(words)
                && last.as_ref().is_none_or(|(start, _)| *start < words[0].start)
                && !Heard::new(words).words.iter().all(|w| MANNERS.contains(&w.as_str()))
                && words.iter().any(|w| !is_cut(&transcript.cuts, w))
            {
                last = Some((words[0].start, Sentence { said, words: range }));
            }
        }
    }
    last.map(|(_, sentence)| sentence)
}

/// The sentences as lines to paste, under `heading`. Words that copies leave out are not in it. Nothing when no word is
/// left.
pub fn to_lines(transcript: &Transcript, sentences: &[Sentence], heading: &str) -> Option<String> {
    let lines: String = sentences
        .iter()
        .filter_map(|sentence| {
            let text = sentence.kept(transcript);
            if text.is_empty() {
                return None;
            }
            let line = match answered(transcript, sentence) {
                // "Will do" says nothing on its own, so what is to be done comes first.
                Some(to) => {
                    let who = if transcript.said[sentence.said].who == Some(Who::You) { "You" } else { "They" };
                    format!("{} ({who} said: {})", to.kept(transcript), text.trim_end_matches(['.', '!']))
                }
                None => text,
            };
            Some(format!("{} {line}\n", clock(sentence.of(transcript)[0].start)))
        })
        .collect();
    (!lines.is_empty()).then(|| format!("{heading}\n{lines}"))
}

fn sentences(words: &[Word]) -> Vec<Range<usize>> {
    let mut found = vec![];
    let mut from = 0;
    for (i, word) in words.iter().enumerate() {
        let ends = ends_sentence(&word.text)
            && !word.text.ends_with("...")
            && !SHORT_FORMS.contains(&word.text.to_lowercase().as_str());
        if ends || i + 1 == words.len() {
            found.push(from..i + 1);
            from = i + 1;
        }
    }
    found
}

/// A sentence as the rules see it.
struct Heard {
    /// In lower case without the marks, but with the apostrophe: "I'll" is not "ill".
    words: Vec<String>,
    /// Which of them began with a capital.
    capitals: Vec<bool>,
    count: usize,
    question_mark: bool,
}

impl Heard {
    fn new(said: &[Word]) -> Self {
        let mut heard = Self {
            words: vec![],
            capitals: vec![],
            count: 0,
            question_mark: said.last().is_some_and(|w| w.text.ends_with('?')),
        };
        for word in said {
            let plain = word.text.replace('’', "'");
            let plain = plain.trim_matches(|c: char| !c.is_alphanumeric());
            let low: String = plain.to_lowercase();
            if low.is_empty() {
                continue;
            }
            heard.count += 1;
            let lead_in = heard.words.is_empty() && LEAD_IN.contains(&low.as_str());
            if !lead_in && !PADDING.contains(&low.as_str()) {
                heard.words.push(low);
                heard.capitals.push(plain.starts_with(char::is_uppercase));
            }
        }
        heard
    }

    /// Whether these words stand at `at`.
    fn has(&self, at: usize, phrase: &str) -> bool {
        let mut here = self.words[at.min(self.words.len())..].iter();
        phrase.split(' ').all(|word| here.next().is_some_and(|w| w == word))
    }

    fn one_of(&self, at: usize, words: &[&str]) -> bool {
        self.words.get(at).is_some_and(|w| words.contains(&w.as_str()))
    }

    fn promises(&self) -> bool {
        let conditional = self.has(0, "if i") || self.words.len() > 1 && self.words[0] == "if" && self.words[1].starts_with("i'");
        if self.question_mark || self.opens_as_question() || conditional {
            return false;
        }
        (0..self.words.len()).any(|at| {
            PROMISES.iter().any(|(phrase, then)| {
                let next = at + phrase.split(' ').count();
                self.has(at, phrase)
                    && match then {
                        Then::Anything => true,
                        Then::Job => self.one_of(next, JOBS),
                        Then::JobAtStart => at == 0 && self.one_of(next, JOBS),
                    }
                    && !NOT_A_PROMISE.iter().any(|no| self.has(next, no))
                    && !(phrase.ends_with("going to") && self.capitals.get(next) == Some(&true))
                    && !self.doubted(at)
            })
        })
    }

    fn doubted(&self, at: usize) -> bool {
        let link = at > 0 && self.one_of(at - 1, &["if", "that", "when", "whether"]);
        let before = self.words[..at - usize::from(link)].join(" ");
        DOUBTS.iter().any(|doubt| before.ends_with(doubt))
    }

    fn opens_as_question(&self) -> bool {
        QUESTIONS.iter().any(|(first, then)| self.one_of(0, first) && (then.is_empty() || self.one_of(1, then)))
    }

    fn requests(&self) -> bool {
        let politely = self.one_of(0, &["can", "could", "would", "will"])
            && self.has(1, "you")
            && (self.one_of(2, ORDERS) || self.one_of(2, ASKS_FOR));
        self.count > TAG_WORDS
            && (politely
                || self.one_of(0, ORDERS) && !self.opens_with_a_name()
                || REQUESTS.iter().any(|request| self.has(0, request)))
    }

    /// Many orders are names of things too: "Order number is 12345", "Call quality was excellent". There a verb follows with
    /// nothing before it that belongs to an order, such as "the", "me" or "what".
    fn opens_with_a_name(&self) -> bool {
        const IS: &[&str] = &["is", "was", "are", "were", "has", "had", "will", "would", "looks", "went", "seems", "works"];
        const LINKS: &[&str] = &[
            "the", "a", "an", "this", "that", "these", "those", "me", "us", "him", "her", "them", "it", "my", "your", "our",
            "his", "their", "what", "who", "which", "where", "when", "how", "if", "whether", "whatever", "to", "for", "with", "and",
        ];
        self.words.iter().skip(1).take(3).take_while(|w| !LINKS.contains(&w.as_str())).any(|w| IS.contains(&w.as_str()))
    }

    fn asks(&self) -> bool {
        let small_talk = SMALL_TALK.iter().any(|s| self.has(0, s) && self.words.len() <= s.split(' ').count() + 1);
        self.count > TAG_WORDS && !small_talk && (self.question_mark || self.opens_as_question())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::Said;

    fn said(who: Option<Who>, from: f64, text: &str) -> Said {
        let word = |(i, text): (usize, &str)| Word { start: from + i as f64, end: from + i as f64 + 0.5, text: text.into() };
        Said { who, words: text.split(' ').enumerate().map(word).collect() }
    }

    fn texts(transcript: &Transcript, found: &[Sentence]) -> Vec<String> {
        found.iter().map(|s| s.of(transcript).iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")).collect()
    }

    fn promises(text: &str) -> bool {
        let transcript = Transcript { said: vec![said(Some(Who::You), 0.0, text)], cuts: vec![] };
        !follow_up(&transcript).promised.is_empty()
    }

    fn asks(text: &str) -> bool {
        let transcript = Transcript { said: vec![said(Some(Who::Them), 0.0, text)], cuts: vec![] };
        !follow_up(&transcript).asked.is_empty()
    }

    fn wants(text: &str) -> bool {
        let transcript = Transcript { said: vec![said(Some(Who::Them), 0.0, text)], cuts: vec![] };
        !follow_up(&transcript).requested.is_empty()
    }

    #[test]
    fn every_way_to_promise_is_found() {
        for text in [
            "I will write to them today.", "I'll get back to you.", "I’ll send it on.", "Yes, so I shall ring them.",
            "I'm going to move the printer.", "I am going to order two.", "I'm gonna ask Priya.", "I need to look at the label.",
            "I'll need to ask Priya first.", "Leave it with me.", "OK, leave that with me.", "Consider it done.", "I'm on it.",
            "Let me check that.", "Let me just quickly find the number.", "I can send you the file.", "I should ask the driver.",
            "I have to call the shop.", "I've got to fix the sign.", "Will do.", "Yeah, will send it tonight.", "Shall do.",
            "The sign is wrong, so I will also print a new one.", "I won't do it today, but I'll do it on Monday.",
            "I'm not sure yet, but I will find out.", "I will, um, send the list.",
        ] {
            assert!(promises(text), "{text}");
        }
    }

    #[test]
    fn what_is_not_a_promise_is_left_out() {
        for text in [
            // Questions.
            "Shall I say that I will come?", "Do you think I will make it", "What if I'll be late?",
            // Negatives and doubts.
            "I will not be there.", "I won't send it.", "I'll never print that again.", "I'm not going to order more.",
            "I don't need to see it.", "I don't think I will make it.", "I'm not sure if I'll come.", "I doubt that I will.",
            // Conditionals.
            "If I will be there, fine.", "So if I'm early I'll wait.", "If I get it I will send it.",
            // The words alone, or inside others.
            "Let me see.", "Let me know when it is there.", "I can see that.", "That will do.", "They will do it.", "Ill winds.",
            // Manners, and what is over before the call is.
            "I will be honest, it is late.", "I'll see you on Friday.", "I'll just share my screen.", "I need to drop off now.",
            // States and places.
            "I'll need the plan.", "I will know more on Monday.", "I'm going to the office.", "I'm going to Bristol.",
        ] {
            assert!(!promises(text), "{text}");
        }
    }

    #[test]
    fn questions_are_found_with_and_without_the_mark() {
        for text in [
            "Shall we start with the garden?", "And the shed, is that still green?", "You have the key?",
            "Can you do Friday?", "Will you be there", "Do we need a permit", "When do they arrive", "Who tells the driver",
            "What is the price", "How many chairs do we need", "What about the roof", "Is there a second key", "Any idea when it opens",
            "Which one is ours", "What's the next step", "How are you getting on with the fence?", "Should we wait for them",
        ] {
            assert!(asks(text), "{text}");
        }
    }

    #[test]
    fn what_is_not_a_question_is_left_out() {
        for text in [
            "Right?", "OK?", "You sure?", "What?",
            "When it is dry, we paint.", "What we need is a ladder.", "Which is fine by me.", "Do it on Friday.", "Have that ready.",
            "Should you need more, call.", "I can do that.", "I wonder who will come.",
            "Can you hear me?", "Hi, how are you today?", "Can you see my screen now?",
        ] {
            assert!(!asks(text) && !wants(text), "{text}");
        }
    }

    #[test]
    fn what_they_tell_you_to_do_is_a_request() {
        for text in [
            "Fine. Send me the picture when it is done.", "Put it on the same order number.", "Please check the label.",
            "Let me know when it is there.", "So make sure the door is shut.", "Don't forget the keys.",
            "Check the label is right.", "Send Priya what is left.",
            "Can you send me the plan", "So could you ask them.", "Can you please look at the roof?", "Would you mind closing the door?",
        ] {
            assert!(wants(text) && !asks(text), "{text}");
        }
        for text in ["Send it.", "Sort of a green one.", "Checks are done.", "Look, it is late.", "They send a van.", "Order number is 12345.",
            "Call quality was excellent.", "Change is difficult."] {
            assert!(!asks(text) && !wants(text), "{text}");
        }
        let one_track = Transcript { said: vec![said(None, 0.0, "Move the slider to the right.")], cuts: vec![] };
        assert!(follow_up(&one_track).asked.is_empty() && follow_up(&one_track).requested.is_empty());
    }

    #[test]
    fn promises_are_yours_and_questions_are_theirs() {
        let transcript = Transcript {
            said: vec![
                said(Some(Who::Them), 0.0, "Hello there. I will paint the door. Who has the brush?"),
                said(Some(Who::You), 20.0, "I'll ask Dr. Green. Is it the red one? The rest is done."),
            ],
            cuts: vec![],
        };
        let found = follow_up(&transcript);
        assert!(found.call);
        assert_eq!(found.promised, [Sentence { said: 1, words: 0..4 }]);
        assert_eq!(texts(&transcript, &found.promised), ["I'll ask Dr. Green."]);
        assert_eq!(texts(&transcript, &found.asked), ["Who has the brush?"]);
    }

    #[test]
    fn a_recording_of_one_track_has_both_from_everyone() {
        let transcript = Transcript { said: vec![said(None, 0.0, "I will paint the door. Who has the brush?")], cuts: vec![] };
        let found = follow_up(&transcript);
        assert!(!found.call);
        assert_eq!((found.promised.len(), found.asked.len()), (1, 1));
        assert_eq!(follow_up(&Transcript::default()), FollowUp::default());
    }

    /// What the last promise answers.
    fn answers(said: Vec<Said>, cuts: Vec<[f64; 2]>) -> Option<String> {
        let transcript = Transcript { said, cuts };
        let found = follow_up(&transcript);
        answered(&transcript, found.promised.last().expect("a promise")).map(|to| to.kept(&transcript))
    }

    #[test]
    fn a_short_promise_has_what_it_answers() {
        let before = |text: &str| said(Some(Who::Them), 0.0, text);
        let you = |from: f64, text: &str| said(Some(Who::You), from, text);
        let asked = || before("It is dry. Paint the door today.");
        for text in ["Will do.", "Yeah, OK, will do!", "I will.", "I'll do it.", "I can do that.", "Leave it with me."] {
            assert_eq!(answers(vec![asked(), you(8.0, text)], vec![]).as_deref(), Some("Paint the door today."), "{text}");
        }
        assert_eq!(answers(vec![asked(), you(8.0, "I will paint the whole door.")], vec![]), None, "it says enough");
        // Their last word ends at 6.5.
        assert!(answers(vec![asked(), you(21.0, "Will do.")], vec![]).is_some());
        assert_eq!(answers(vec![asked(), you(22.0, "Will do.")], vec![]), None, "too long ago");
        assert_eq!(answers(vec![you(8.0, "Will do."), said(Some(Who::Them), 11.0, "Paint the door.")], vec![]), None, "after it");
        let own = answers(vec![asked(), you(8.0, "Good idea. Will do.")], vec![]);
        assert_eq!(own.as_deref(), Some("Paint the door today."), "your own words are not what you answer");
        let thanks = answers(vec![before("Paint the door today. OK, thank you."), you(8.0, "Will do.")], vec![]);
        assert_eq!(thanks.as_deref(), Some("Paint the door today."));
        assert_eq!(answers(vec![before("Thanks."), you(3.0, "Will do.")], vec![]), None);
        // They spoke into a paragraph of yours, so theirs comes after it in the list.
        let over = vec![you(0.0, "The door is green now. Will do."), said(Some(Who::Them), 2.5, "Paint it red.")];
        assert_eq!(answers(over, vec![]).as_deref(), Some("Paint it red."));
    }

    #[test]
    fn what_a_promise_answers_needs_two_sides_and_words_that_are_kept() {
        let one_track = vec![said(None, 0.0, "Paint the door."), said(None, 5.0, "Will do.")];
        assert_eq!(answers(one_track, vec![]), None);
        let call = || vec![said(Some(Who::Them), 0.0, "It is dry. Paint um it."), said(Some(Who::You), 8.0, "Will do.")];
        assert_eq!(answers(call(), vec![[3.75, 4.75]]).as_deref(), Some("Paint it."));
        assert_eq!(answers(call(), vec![[2.75, 6.75]]).as_deref(), Some("It is dry."));
        assert_eq!(answers(call(), vec![[0.0, 6.75]]), None);
    }

    #[test]
    fn the_lines_say_what_a_short_promise_answers() {
        let transcript = Transcript {
            said: vec![said(Some(Who::Them), 60.0, "Can you paint it?"), said(Some(Who::You), 66.0, "Will do.")],
            cuts: vec![],
        };
        let found = follow_up(&transcript);
        assert_eq!(to_lines(&transcript, &found.promised, "Garden").unwrap(), "Garden\n1:06 Can you paint it? (You said: Will do)\n");
        assert_eq!(to_lines(&transcript, &found.asked, "Garden").unwrap(), "Garden\n1:00 Can you paint it?\n");
    }

    #[test]
    fn the_lines_have_times_and_no_words_that_are_left_out() {
        let mut transcript = Transcript {
            said: vec![said(None, 60.0, "I will um ask. I will paint."), said(None, 3700.0, "I will wait.")],
            cuts: vec![[61.75, 62.75]],
        };
        let found = follow_up(&transcript).promised;
        let lines = |t: &Transcript| to_lines(t, &found, "Garden, 1 May 2026");
        assert_eq!(lines(&transcript).unwrap(), "Garden, 1 May 2026\n1:00 I will ask.\n1:04 I will paint.\n1:01:40 I will wait.\n");
        transcript.cuts = vec![[0.0, 3600.0]];
        assert_eq!(lines(&transcript).unwrap(), "Garden, 1 May 2026\n1:01:40 I will wait.\n");
        transcript.cuts = vec![[0.0, 9000.0]];
        assert_eq!(lines(&transcript), None);
    }
}
