//! What is written in Word documents and on slides.

use std::collections::{BTreeSet, HashMap};

use quick_xml::events::{BytesStart, Event};
use rf_vfs::CancelToken;

use super::flow::Flow;
use super::{Gathered, Place, margins, number};
use crate::NotMade;
use crate::parts::{HELD, Link, Parts, Reader, add, said, said_as, slides_in};
use crate::whole::going;

/// How many events are read between two looks whether the file is still wanted.
const OFTEN: usize = 4096;
/// The most text boxes that are taken for boxes in others.
const BOXES: usize = 32;
/// The longest way from a style to the one that all of it is based on.
const STYLES: usize = 32;

/// How deep in a part it is read, and the elements on the way there that matter.
#[derive(Default)]
pub(super) struct Scope {
    depth: usize,
    /// The outermost that is not shown, and the outermost that is not to be read.
    hidden: Option<usize>,
    skipped: Option<usize>,
}

impl Scope {
    fn begin(&mut self) {
        self.depth += 1;
    }

    fn end(&mut self) {
        for outer in [&mut self.hidden, &mut self.skipped] {
            if *outer == Some(self.depth) {
                *outer = None;
            }
        }
        self.depth = self.depth.saturating_sub(1);
    }

    /// Hides the element so many steps around the one that has just begun.
    fn hide(&mut self, steps: usize) {
        self.hidden.get_or_insert(self.depth.saturating_sub(steps));
    }

    fn skip(&mut self, steps: usize) {
        self.skipped.get_or_insert(self.depth.saturating_sub(steps));
    }
}

/// Whether `tag` says yes to `name`. It does when it says nothing but the name.
fn is_on(said: Option<String>) -> bool {
    said.is_none_or(|said| !matches!(said.as_str(), "0" | "false" | "off" | "none"))
}

fn is_set(tag: &BytesStart<'_>, name: &str) -> bool {
    said(tag, name).is_some_and(|said| is_on(Some(said)))
}

/// The links of `kind`, in the order of the names of their parts.
pub(super) fn of_kind<'a>(links: &'a HashMap<String, Link>, kinds: &[&str]) -> Vec<&'a str> {
    let links = links.values().filter(|link| kinds.contains(&&*link.kind));
    let parts: BTreeSet<&str> = links.map(|link| &*link.part).collect();
    parts.into_iter().collect()
}

/// What the words of a Word document look like, as far as some are not shown.
#[derive(Default)]
struct Styles {
    /// By the names of styles, those that do not show their words.
    hidden: HashMap<String, bool>,
    /// Whether that of all words does, and that of a paragraph that names none.
    all: bool,
    paragraph: bool,
}

impl Styles {
    fn read(reader: &mut Reader<'_>) -> Result<Styles, NotMade> {
        /// What a style says itself, and the one it is based on.
        #[derive(Default)]
        struct Own {
            is_hidden: Option<bool>,
            base: Option<String>,
        }
        let mut styles = Styles::default();
        let mut own: HashMap<String, Own> = HashMap::new();
        let (mut name, mut usual) = (None, None);
        // Of a table, some parts may look in another way.
        let mut is_part = false;
        let mut held = Vec::new();
        loop {
            let event = reader.next(&mut held)?;
            match &event {
                Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                    b"style" => {
                        let id = said_as(tag, "styleId").unwrap_or_default();
                        let is_usual = said_as(tag, "default").is_some_and(|it| is_on(Some(it)));
                        if is_usual && said_as(tag, "type").as_deref() == Some("paragraph") {
                            usual = Some(id.clone());
                        }
                        own.insert(id.clone(), Own::default());
                        name = Some(id);
                    }
                    b"basedOn" => {
                        if let Some(own) = name.as_ref().and_then(|name| own.get_mut(name)) {
                            own.base = said_as(tag, "val");
                        }
                    }
                    b"tblStylePr" => is_part = true,
                    b"vanish" if !is_part => {
                        let is_hidden = is_on(said_as(tag, "val"));
                        match name.as_ref().and_then(|name| own.get_mut(name)) {
                            Some(own) => own.is_hidden = Some(is_hidden),
                            None => styles.all = is_hidden,
                        }
                    }
                    _ => {}
                },
                Event::End(tag) => match tag.local_name().as_ref() {
                    b"style" => name = None,
                    b"tblStylePr" => is_part = false,
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
        }
        for id in own.keys() {
            let mut at = own.get(id);
            for _ in 0..STYLES {
                let Some(style) = at.filter(|style| style.is_hidden.is_none()) else {
                    break;
                };
                at = style.base.as_ref().and_then(|base| own.get(base));
            }
            let is_hidden = at.and_then(|style| style.is_hidden).unwrap_or(false);
            styles.hidden.insert(id.clone(), is_hidden);
        }
        styles.paragraph = usual.is_some_and(|usual| styles.is_hidden(Some(&usual)));
        Ok(styles)
    }

    fn is_hidden(&self, style: Option<&String>) -> bool {
        style.is_some_and(|style| self.hidden.get(style).copied().unwrap_or(false))
    }
}

/// What a Word document has beside what it shows.
pub(super) struct Aside {
    hidden: Flow,
    deleted: Flow,
}

/// The text of a part of a Word document, or of a text box in it.
struct Frame {
    flow: Flow,
    /// What is in the boxes of the paragraph at work, which comes after it.
    after: String,
    /// Whether the style of the paragraph, and that of the words, hides them.
    of_paragraph: bool,
    of_words: bool,
    /// What the words say themselves.
    own: Option<bool>,
    /// Where the words begin that are at work, and what says how the paragraph looks.
    run: Option<usize>,
    looks: Option<usize>,
    /// Whether the paragraph shows some of the words that it has; `None` without any.
    shows: Option<bool>,
    /// The element that it ends with.
    within: usize,
}

impl Frame {
    fn new(most: usize, within: usize) -> Frame {
        Frame {
            flow: Flow::new(most),
            after: String::new(),
            of_paragraph: false,
            of_words: false,
            own: None,
            run: None,
            looks: None,
            shows: None,
            within,
        }
    }
}

/// Reads a part of a Word document.
struct Written<'a> {
    styles: &'a Styles,
    aside: &'a mut Aside,
    frames: Vec<Frame>,
    now: Frame,
    scope: Scope,
    /// The outermost element of what was taken out, and of how something looked before.
    deleted: Option<usize>,
    before: Option<usize>,
    /// The element whose letters are words.
    words: Option<usize>,
    /// How many letters there is room for, and whether there are more.
    most: usize,
    is_cut: bool,
}

/// The words of `reader`, a part of a Word document. Those that are not shown go to `aside`.
pub(super) fn written(
    reader: &mut Reader<'_>,
    styles: &Look,
    aside: &mut Aside,
    most: usize,
    cancel: &CancelToken,
) -> Result<Flow, NotMade> {
    let mut written = Written {
        styles: &styles.0,
        aside,
        frames: Vec::new(),
        now: Frame::new(most, 0),
        scope: Scope::default(),
        deleted: None,
        before: None,
        words: None,
        most,
        is_cut: false,
    };
    let mut held = Vec::new();
    let mut text = String::new();
    let mut count = 0_usize;
    loop {
        count += 1;
        if count.is_multiple_of(OFTEN) {
            going(cancel)?;
        }
        match &reader.next(&mut held)? {
            Event::Start(tag) => written.begin(tag),
            Event::Empty(tag) => {
                written.begin(tag);
                written.end(tag.local_name().as_ref());
            }
            Event::End(tag) => written.end(tag.local_name().as_ref()),
            Event::Eof => break,
            event
                if written.words == Some(written.scope.depth)
                    && written.scope.skipped.is_none() =>
            {
                text.clear();
                add(&mut text, event);
                written.take(&text);
            }
            _ => {}
        }
        if written.now.flow.is_cut() {
            written.is_cut = true;
            break;
        }
    }
    while let Some(outer) = written.frames.pop() {
        written.leave(outer);
        written.end_paragraph();
    }
    let mut flow = written.now.flow;
    if written.is_cut {
        flow.cut();
    }
    Ok(flow)
}

/// How a Word document looks. Who reads its parts has only to hand it on.
pub(super) struct Look(Styles);

impl Written<'_> {
    fn begin(&mut self, tag: &BytesStart<'_>) {
        self.scope.begin();
        let depth = self.scope.depth;
        let name = tag.local_name();
        let is_of_words = self.now.looks.is_none() && self.before.is_none();
        // What a program of old shows in the place of what stands beside it.
        if name.as_ref() == b"Fallback" {
            self.scope.skip(0);
        }
        if self.scope.skipped.is_some() {
            return;
        }
        match name.as_ref() {
            b"p" => self.now.of_paragraph = self.styles.paragraph,
            b"pPr" => self.now.looks = Some(depth),
            b"pStyle" if self.before.is_none() => {
                self.now.of_paragraph = self.styles.is_hidden(said_as(tag, "val").as_ref());
            }
            b"rStyle" if is_of_words => {
                self.now.of_words = self.styles.is_hidden(said_as(tag, "val").as_ref());
            }
            b"vanish" if is_of_words => self.now.own = Some(is_on(said_as(tag, "val"))),
            b"r" => {
                (self.now.own, self.now.of_words) = (None, false);
                self.now.run = Some(depth);
            }
            b"del" | b"moveFrom" => _ = self.deleted.get_or_insert(depth),
            b"t" | b"delText" => self.words = Some(depth),
            b"tab" | b"ptab" => self.sign(depth, "\t"),
            b"br" | b"cr" => self.sign(depth, "\n"),
            b"noBreakHyphen" => self.sign(depth, "-"),
            b"sym" => {
                let code = said_as(tag, "char");
                let code = code.and_then(|code| u32::from_str_radix(&code, 16).ok());
                if let Some(letter) = code.and_then(char::from_u32) {
                    self.sign(depth, letter.encode_utf8(&mut [0; 4]));
                }
            }
            b"tr" => self.now.flow.begin_row(),
            b"tc" => self.now.flow.begin_cell(),
            b"docPr" if is_set(tag, "hidden") => self.scope.hide(1),
            b"shape" | b"rect" | b"roundrect" | b"oval" | b"group" | b"textbox" => {
                let style = said(tag, "style").unwrap_or_default();
                let mut looks = style.split(';').filter_map(|look| look.split_once(':'));
                if looks.any(|(what, how)| what.trim() == "visibility" && how.trim() == "hidden") {
                    self.scope.hide(0);
                }
            }
            b"txbxContent" if self.frames.len() < BOXES => {
                let within = Frame::new(self.most, depth);
                self.frames.push(std::mem::replace(&mut self.now, within));
            }
            name if name.ends_with(b"PrChange") => _ = self.before.get_or_insert(depth),
            _ => {}
        }
    }

    fn end(&mut self, name: &[u8]) {
        let depth = self.scope.depth;
        if self.scope.skipped.is_some() {
            self.scope.end();
            return;
        }
        match name {
            b"p" => self.end_paragraph(),
            b"tc" => self.now.flow.end_cell(),
            b"tr" => self.now.flow.end_row(),
            b"txbxContent" if self.now.within == depth => {
                if let Some(outer) = self.frames.pop() {
                    self.leave(outer);
                }
            }
            _ => {}
        }
        for outer in [
            &mut self.now.run,
            &mut self.now.looks,
            &mut self.deleted,
            &mut self.before,
            &mut self.words,
        ] {
            if *outer == Some(depth) {
                *outer = None;
            }
        }
        self.scope.end();
    }

    /// Ends the text box at work, which is in `outer`.
    fn leave(&mut self, outer: Frame) {
        let inner = std::mem::replace(&mut self.now, outer);
        self.now.after.push_str(&inner.flow.into_text());
    }

    /// A letter that is an element of its own among the words, which stands at `depth`.
    fn sign(&mut self, depth: usize, sign: &str) {
        if self.now.run.is_some_and(|run| run + 1 == depth) {
            self.take(sign);
        }
    }

    fn take(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let now = &mut self.now;
        // A style of words that hides them in a paragraph whose style does too shows them again.
        let by_style = self.styles.all || now.of_paragraph != now.of_words;
        let flow = if self.deleted.is_some() {
            &mut self.aside.deleted
        } else if self.scope.hidden.is_some() || now.own.unwrap_or(by_style) {
            &mut self.aside.hidden
        } else {
            now.shows = Some(true);
            &mut now.flow
        };
        flow.add(text);
        now.shows.get_or_insert(false);
    }

    fn end_paragraph(&mut self) {
        let now = &mut self.now;
        // One of which nothing is shown is not a line with nothing on it.
        if now.shows.take() != Some(false) {
            now.flow.add("\n");
        }
        now.flow.add(&std::mem::take(&mut now.after));
        self.aside.hidden.end_line();
        self.aside.deleted.end_line();
    }
}

/// Keeps the words of the Word document in `bytes`.
pub(super) fn word(
    bytes: &[u8],
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut parts = Parts::of(bytes)?;
    let main = parts.main();
    let links = parts.links(&main)?;
    let mut styles = Styles::default();
    if let [part] = of_kind(&links, &["styles"])[..]
        && let Some(mut reader) = parts.reader_up_to(part, HELD)?
    {
        styles = Styles::read(&mut reader)?;
    }
    let look = Look(styles);
    let mut aside = Aside {
        hidden: Flow::new(gathered.left()),
        deleted: Flow::new(gathered.left()),
    };
    let most = gathered.left();
    let body = written(&mut parts.reader(&main)?, &look, &mut aside, most, cancel)?;
    gathered.put_flow(Place::Body, false, body);
    for part in of_kind(&links, &["diagramData"]) {
        let read = diagram(&mut parts, part, gathered, &Place::Body, false, cancel);
        margins::beside(read, gathered)?;
    }
    margins::of_word(&mut parts, &links, &look, &mut aside, gathered, cancel)?;
    gathered.put_flow(Place::Deleted, true, aside.deleted);
    gathered.put_flow(Place::HiddenText, true, aside.hidden);
    margins::of_file(&mut parts, gathered, cancel)
}

/// What is written in a drawing: on a slide, or over the cells of a sheet.
pub(super) struct Drawn {
    pub shown: Flow,
    pub hidden: Flow,
    /// The slide itself is not shown.
    pub is_hidden: bool,
}

impl Drawn {
    pub fn new(most: usize) -> Drawn {
        Drawn {
            shown: Flow::new(most),
            hidden: Flow::new(most),
            is_hidden: false,
        }
    }

    /// Keeps it as what stands at `place`, and tells whether anything of it is shown.
    pub fn put(self, place: &Place, is_hidden: bool, gathered: &mut Gathered) -> bool {
        let is_hidden = is_hidden || self.is_hidden;
        let has_words = gathered.put_flow(place.clone(), is_hidden, self.shown);
        gathered.put_flow(place.clone(), true, self.hidden);
        has_words
    }
}

/// The places that a slide takes from elsewhere, which are not read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaves {
    Nothing,
    /// That for its number.
    Number,
    /// All of them: where a slide says nothing for one, it shows none of it.
    Places,
}

/// Adds the words of the drawing in `reader` to `drawn`.
pub(super) fn drawn(
    reader: &mut Reader<'_>,
    leaves: Leaves,
    drawn: &mut Drawn,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut scope = Scope::default();
    let mut words = None;
    let mut held = Vec::new();
    let mut text = String::new();
    let mut count = 0_usize;
    loop {
        count += 1;
        if count.is_multiple_of(OFTEN) {
            going(cancel)?;
        }
        let event = reader.next(&mut held)?;
        let flow = if scope.hidden.is_some() {
            &mut drawn.hidden
        } else {
            &mut drawn.shown
        };
        match &event {
            Event::Start(tag) | Event::Empty(tag) => {
                scope.begin();
                let name = tag.local_name();
                match name.as_ref() {
                    b"sld" => {
                        let show = said(tag, "show");
                        drawn.is_hidden = !is_on(show);
                    }
                    b"Fallback" => scope.skip(0),
                    b"cNvPr" if is_set(tag, "hidden") => scope.hide(2),
                    b"ph" => {
                        let is_number = said(tag, "type").as_deref() == Some("sldNum");
                        if leaves == Leaves::Places || (leaves == Leaves::Number && is_number) {
                            scope.skip(3);
                        }
                    }
                    b"t" => words = Some(scope.depth),
                    _ if scope.skipped.is_some() => {}
                    b"br" => flow.add("\n"),
                    b"tr" => flow.begin_row(),
                    b"tc" => flow.begin_cell(),
                    _ => {}
                }
                if matches!(event, Event::Empty(_)) {
                    ended(name.as_ref(), flow, &scope);
                    if words == Some(scope.depth) {
                        words = None;
                    }
                    scope.end();
                }
            }
            Event::End(tag) => {
                ended(tag.local_name().as_ref(), flow, &scope);
                if words == Some(scope.depth) {
                    words = None;
                }
                scope.end();
            }
            Event::Eof => return Ok(()),
            event if words == Some(scope.depth) && scope.skipped.is_none() => {
                text.clear();
                add(&mut text, event);
                flow.add(&text);
            }
            _ => {}
        }
        if drawn.shown.is_cut() {
            return Ok(());
        }
    }
}

/// Takes the end of the element `name` of a drawing.
fn ended(name: &[u8], flow: &mut Flow, scope: &Scope) {
    if scope.skipped.is_some() {
        return;
    }
    match name {
        b"p" => flow.end_line(),
        b"tc" => flow.end_cell(),
        b"tr" => flow.end_row(),
        _ => {}
    }
}

/// Keeps the words of the diagram in `part`, which is shown at `place`.
pub(super) fn diagram(
    parts: &mut Parts<'_>,
    part: &str,
    gathered: &mut Gathered,
    place: &Place,
    is_hidden: bool,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut words = Drawn::new(gathered.left());
    let read = drawn(
        &mut parts.reader(part)?,
        Leaves::Nothing,
        &mut words,
        cancel,
    );
    words.put(place, is_hidden, gathered);
    read
}

/// Keeps the words of the slides in `bytes`.
pub(super) fn slides(
    bytes: &[u8],
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NotMade> {
    let mut parts = Parts::of(bytes)?;
    let main = parts.main();
    let links = parts.links(&main)?;
    let listed = slides_in(&mut parts.reader(&main)?, &links)?;
    gathered.set_pages(listed.len());
    let mut deck = Deck::default();
    for (index, part) in listed.iter().enumerate() {
        going(cancel)?;
        if gathered.is_full() {
            gathered.is_cut();
            break;
        }
        let at = number(index + 1);
        let read = match part {
            Some(part) => slide(&mut parts, part, at, &mut deck, gathered, cancel),
            None => Err(NotMade::Broken),
        };
        match read {
            Ok(true) => {}
            Err(why @ (NotMade::Cancelled | NotMade::TooLarge)) => return Err(why),
            // It may be damaged, where the others are not.
            Ok(false) | Err(_) => gathered.no_text_on(at),
        }
    }
    if !listed.is_empty() && deck.read == 0 {
        return Err(NotMade::Broken);
    }
    margins::of_slides(&mut parts, &deck.layouts, &deck.comments, gathered, cancel)?;
    margins::of_file(&mut parts, gathered, cancel)
}

/// What the slides of a file share, and what came of them so far.
#[derive(Default)]
struct Deck {
    /// How many could be read.
    read: usize,
    /// The parts that what is on all slides is in, and those with what people said to them.
    layouts: BTreeSet<String>,
    comments: BTreeSet<String>,
}

/// Keeps the words of the slide `number`, and tells whether it shows any: one that is not shown has no
/// fewer than it should.
fn slide(
    parts: &mut Parts<'_>,
    part: &str,
    number: u32,
    deck: &mut Deck,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<bool, NotMade> {
    let mut words = Drawn::new(gathered.left());
    let mut reader = parts.reader(part)?;
    let read = drawn(&mut reader, Leaves::Nothing, &mut words, cancel);
    drop(reader);
    let links = margins::links(parts, part, gathered);
    for part in of_kind(&links, &["diagramData"]) {
        let read = parts
            .reader(part)
            .and_then(|mut reader| drawn(&mut reader, Leaves::Nothing, &mut words, cancel));
        margins::beside(read, gathered)?;
    }
    let is_hidden = words.is_hidden;
    let has_words = words.put(&Place::Slide(number), false, gathered);
    match read {
        Err(NotMade::Broken) if has_words => gathered.is_cut(),
        read => read?,
    }
    deck.read += 1;
    for part in of_kind(&links, &["notesSlide"]) {
        let mut notes = Drawn::new(gathered.left());
        let read = parts
            .reader(part)
            .and_then(|mut reader| drawn(&mut reader, Leaves::Number, &mut notes, cancel));
        notes.put(&Place::Notes(number), is_hidden, gathered);
        margins::beside(read, gathered)?;
    }
    let own = |kind| of_kind(&links, &[kind]).into_iter().map(str::to_owned);
    deck.layouts.extend(own("slideLayout"));
    deck.comments.extend(own("comments"));
    Ok(has_words || is_hidden)
}
