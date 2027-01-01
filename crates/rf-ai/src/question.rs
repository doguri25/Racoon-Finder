//! A question about files, and its answer in words.

use crate::outgoing::{Back, Draft, Fields, Form, Kind, Pen, letters};
use crate::{TooMuch, limits, tokens};

/// A language that an answer is written in, or a text is translated into: those of the app, and those that
/// families at a school speak.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Korean,
    English,
    Chinese,
    Japanese,
    Vietnamese,
    Russian,
    Mongolian,
    Uzbek,
    Thai,
    Filipino,
    Khmer,
}

impl Language {
    pub const ALL: [Language; 11] = [
        Language::Korean,
        Language::English,
        Language::Chinese,
        Language::Japanese,
        Language::Vietnamese,
        Language::Russian,
        Language::Mongolian,
        Language::Uzbek,
        Language::Thai,
        Language::Filipino,
        Language::Khmer,
    ];

    /// How it is kept in the settings.
    pub fn id(self) -> &'static str {
        match self {
            Language::Korean => "ko",
            Language::English => "en",
            Language::Chinese => "zh",
            Language::Japanese => "ja",
            Language::Vietnamese => "vi",
            Language::Russian => "ru",
            Language::Mongolian => "mn",
            Language::Uzbek => "uz",
            Language::Thai => "th",
            Language::Filipino => "fil",
            Language::Khmer => "km",
        }
    }

    /// Its name as a service is told it, with the letters that are usual where the families come from.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Language::Korean => "Korean",
            Language::English => "English",
            Language::Chinese => "Chinese (simplified characters)",
            Language::Japanese => "Japanese",
            Language::Vietnamese => "Vietnamese",
            Language::Russian => "Russian",
            Language::Mongolian => "Mongolian (Cyrillic letters)",
            Language::Uzbek => "Uzbek (Latin letters)",
            Language::Thai => "Thai",
            Language::Filipino => "Filipino (Tagalog)",
            Language::Khmer => "Khmer",
        }
    }
}

/// What is to be done with the files.
#[derive(Clone, PartialEq, Eq)]
pub enum Task {
    Summary,
    /// The same in plain words.
    Easy,
    Translate(Language),
    /// What is different between two files.
    Difference,
    /// What kind of file it is and what it is for.
    What,
    /// What the person asks.
    Free(String),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Wish {
    pub task: Task,
    pub files: Vec<Source>,
    /// The one that the answer is written in, but for a translation.
    pub language: Language,
}

/// A file as it is asked about.
#[derive(Clone, PartialEq, Eq)]
pub struct Source {
    /// With its ending, and without its folder.
    pub name: String,
    /// Its kind, its size and its dates, in words.
    pub about: String,
    /// Empty: it has none, or none that can be read.
    pub text: String,
    /// `text` is a part of it only. The service is told so, and what may be half of a word or a number at the
    /// end of it stays here. A text that ends where a line does, as pages do, is whole there.
    pub is_cut: bool,
}

tells_nothing!(Task, Wish, Source);

impl Task {
    /// The task as the service is told it, without a word of the person's.
    fn words(&self) -> String {
        let words = match self {
            Task::Summary => {
                "Sum up the files: first in one or two sentences what each one is about, and then its most \
                 important points, with the dates, places, amounts and what has to be done by whom. Keep it \
                 much shorter than the files."
            }
            Task::Easy => {
                "Write what the files say again in plain words, for somebody who does not know the matter: \
                 short sentences, everyday words, and a few words of explanation for each technical term \
                 that is needed. Leave out nothing that matters, and keep all dates, places and amounts."
            }
            Task::Translate(language) => {
                return format!(
                    "Translate the text of the files into {}. Translate all of it and add nothing. Keep the \
                     lines, the numbers, the dates and the names, and the polite tone of a letter. With \
                     several files, write the name of each on a line of its own before its translation.",
                    language.name()
                );
            }
            Task::Difference => {
                "Tell what is different between the files. Begin with whether they say the same on the \
                 whole. Then name each difference in what they say: what one has, and what the other has in \
                 its place. Leave out differences of spacing and layout."
            }
            Task::What => {
                "Tell what the files are: what kind of file each one is, what it is for, which program opens \
                 it, and what this one seems to be about. When only the name is known, say that you judge \
                 by the name."
            }
            Task::Free(_) => {
                "\"question\" is what the person wants to know about the files, in their own words. Answer \
                 that."
            }
        };
        words.to_owned()
    }
}

/// What the service is told to do.
const WORDS: &str = include_str!("prompts/question.txt");

impl Wish {
    pub(crate) fn fits(&self) -> Result<(), TooMuch> {
        if let Task::Free(question) = &self.task {
            let most = limits::QUESTION_SENTENCE;
            if letters(question) > most {
                return Err(TooMuch::Sentence { most });
            }
        }
        let most = limits::QUESTION_FILES;
        if self.files.len() > most {
            return Err(TooMuch::Files { most });
        }
        let most = match self.task {
            Task::Translate(_) => limits::TRANSLATION_LETTERS,
            _ => limits::QUESTION_LETTERS,
        };
        let all: usize = self.files.iter().map(|file| letters(&file.text)).sum();
        if all > most {
            return Err(TooMuch::Letters { most });
        }
        Ok(())
    }

    pub(crate) fn write(&self, pen: &mut Pen<'_>) -> Draft {
        let mut asked = Fields::default();
        if let Task::Free(question) = &self.task {
            asked.words("question", pen.sentence(question));
        }
        let mut words = 0;
        let files = self.files.iter().map(|file| {
            let mut sent = Fields::default();
            let name = pen.put_name(&file.name);
            let from = name.start;
            let about = pen.put(&file.about);
            let text = pen.put_text(&file.text, file.is_cut);
            pen.block(pen.read(&name).to_owned(), from, &text);
            words += tokens(pen.read(&text));
            sent.words("name", name);
            sent.words("about", about);
            sent.mark("is_cut", file.is_cut);
            sent.words("text", text);
            sent
        });
        asked.files(files.collect());
        let (language, most_out, guess) = match self.task {
            // It is as long as the text, whatever that is.
            Task::Translate(language) => (language, limits::TRANSLATION_ANSWER, words),
            _ => (
                self.language,
                limits::QUESTION_ANSWER,
                limits::QUESTION_GUESS,
            ),
        };
        Draft {
            kind: Kind::Contents,
            system: WORDS
                .replace("[[task]]", &self.task.words())
                .replace("[[language]]", language.name()),
            form: Form {
                shape: None,
                most_out,
                streams: true,
            },
            requests: vec![(asked, guess)],
            back: Back::Text,
        }
    }
}
