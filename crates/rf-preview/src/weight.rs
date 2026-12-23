//! What reading a drawing takes, told before it is read.
//!
//! The library that reads a drawing follows its references and copies what they lead to: a mask is
//! read anew for each shape it is on, and a shape used ten times by one that is used ten times is
//! there a hundred times. A drawing of some kilobytes can ask for more memory than there is, and
//! one whose references lead back to where they began ends the program. So the text is walked
//! first, each element once, telling what it becomes with its references followed: how much memory
//! that holds, how much there is to do, and how deep it goes. Whatever is not certain counts as
//! more, never as less.

use std::collections::HashMap;
use std::str::FromStr as _;

use resvg::usvg::roxmltree::{self, Document, Node, NodeId, ParsingOptions};
use simplecss::{AttributeOperator, DeclarationTokenizer, PseudoClass, StyleSheet};
use svgtypes::{FontShorthand, Length, LengthUnit, PathParser, PathSegment};

use crate::Refused;

/// What a drawing becomes.
#[derive(Clone, Copy, Debug)]
pub struct Weight {
    /// The most bytes it holds once it is read.
    pub held: f64,
    /// What there is to do, in the bytes it would hold if nothing in it were kept for its next use.
    pub work: f64,
    /// Whether there are words in it, or may be: they need the fonts.
    pub words: bool,
}

/// The most elements and texts between them.
const NODES: u32 = 1_000_000;
/// The most bytes the names a drawing gives to texts (`&name;`) may add to it.
const NAMED: usize = 16 * 1024 * 1024;
/// The most such names.
const NAMES: usize = 1000;
/// The most bytes of the style sheets that say what a style is for, and the most declarations once
/// each style is written out for each thing it is for.
const SELECTORS: usize = 1024 * 1024;
const DECLARATIONS: usize = 1_000_000;
/// The most looks at a style or at a byte of a value.
const LOOKS: usize = 200_000_000;
/// How deep it may go: an element inside another, and what a reference leads to inside the element
/// that has it.
const DEEPEST: u32 = 1000;

/// What an element holds, and one that is only a part of another.
const ELEMENT: f64 = 1500.0;
const PART: f64 = 100.0;
/// What a byte of a value holds: a path has a point in as few as two.
const VALUE: f64 = 15.0;
/// What a value holds besides its bytes, in bytes of it.
const SAID: usize = 8;
/// What a letter holds: its outline.
const LETTER: f64 = 2000.0;
/// What a piece of an arc holds: a large one is cut into many.
const PIECE: f64 = 150.0;
/// How many powers of ten a size told in parts of another (`50%`, `2em`) may be from one.
const SPAN: f64 = 7.0;
/// What trying a style on an element takes.
const STYLE: f64 = 50.0;

/// The XML of a drawing, within bounds.
pub fn parse(text: &str) -> Result<Document<'_>, Refused> {
    if !names_fit(text) {
        return Err(Refused::TooLarge);
    }
    let options = ParsingOptions {
        allow_dtd: true,
        nodes_limit: NODES,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(text, options).map_err(|error| match error {
        roxmltree::Error::NodesLimitReached => Refused::TooLarge,
        _ => Refused::Broken,
    })
}

/// What the drawing `xml` becomes. One whose references lead back to where they began is
/// [`Refused::Broken`].
pub fn weigh(xml: &Document<'_>) -> Result<Weight, Refused> {
    let mut scale = Scale::new(xml)?;
    scale.look()?;
    let reach = scale.visit(xml.root_element(), 1)?;
    if scale.relative && scale.span + reach.growth > SPAN {
        return Err(Refused::TooLarge);
    }
    Ok(Weight {
        held: reach.held,
        work: reach.work,
        words: scale.words,
    })
}

/// Whether the texts `text` gives names to stay within bounds where the names stand.
fn names_fit(text: &str) -> bool {
    let mut names: HashMap<&str, usize> = HashMap::new();
    for (at, word) in text.match_indices("<!ENTITY") {
        let rest = text[at + word.len()..].trim_start();
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '>'));
        let (name, rest) = rest.split_at(end.unwrap_or(rest.len()));
        let Some(start) = rest.find(['"', '\'']) else {
            continue;
        };
        let quote = &rest[start..=start];
        let value = &rest[start + 1..];
        let value = &value[..value.find(quote).unwrap_or(value.len())];
        // A name inside what another stands for: nobody writes that but to make it grow.
        let nested = value.split('&').skip(1).any(|after| {
            let known = ["#", "amp;", "lt;", "gt;", "quot;", "apos;"];
            !known.iter().any(|known| after.starts_with(known))
        });
        if nested || names.len() >= NAMES {
            return false;
        }
        let longest = names.entry(name).or_default();
        *longest = value.len().max(*longest);
    }
    if names.is_empty() {
        return true;
    }
    let mut added = 0;
    for (at, _) in text.match_indices('&') {
        let rest = &text[at + 1..];
        let name = rest.find(';').map(|end| &rest[..end]);
        added += name.and_then(|name| names.get(name)).copied().unwrap_or(0);
        if added > NAMED {
            return false;
        }
    }
    true
}

/// Whether the style sheet `css` stays within bounds once each of its styles is written out for
/// each thing it is for: `a,a,a{b:c;b:c;b:c}` is nine declarations.
fn styles_fit(css: &str) -> bool {
    let count = |part: &str, of: char| part.matches(of).count();
    let pieces: Vec<&str> = css.split_inclusive(['{', '}']).collect();
    // As it should be: what a style is for, then the style, by turns, with no brace hidden in a
    // comment or a string.
    let regular = pieces.iter().enumerate().all(|(at, piece)| {
        let last = at + 1 == pieces.len() && !piece.ends_with(['{', '}']);
        let turn = piece.ends_with(if at % 2 == 0 { '{' } else { '}' });
        let even = |quote| count(piece, quote) % 2 == 0;
        let comments = piece.matches("/*").count() == piece.matches("*/").count();
        (turn || last) && even('"') && even('\'') && comments
    });
    let (mut selectors, mut declarations) = (0, 0);
    if regular {
        for pair in pieces.chunks(2) {
            selectors += pair[0].len();
            let body = pair.get(1).map_or(0, |body| count(body, ':'));
            declarations += (count(pair[0], ',') + 1).saturating_mul(body);
        }
    } else {
        selectors = css.len();
        declarations = (count(css, ',') + count(css, '{')).saturating_mul(count(css, ':'));
    }
    selectors <= SELECTORS && declarations <= DECLARATIONS
}

/// The properties that lead to another element: where they are in [`Own::leads`].
const FILL: usize = 0;
const STROKE: usize = 1;
const START: usize = 2;
const MID: usize = 3;
const END: usize = 4;
/// Those before it are taken from the element around when an element does not say them.
const INHERITED: usize = 5;
const MASK: usize = 5;
const CLIP: usize = 6;
const FILTER: usize = 7;

/// Where the elements a property leads to are in [`Scale::sets`].
type Set = usize;
const NOWHERE: Set = 0;

/// What an element says itself, or takes from those around it.
#[derive(Clone, Copy, Default)]
struct Own {
    leads: [Set; 8],
    /// The bytes of the dashes of its line, and of the names of its fonts.
    dashes: usize,
    fonts: usize,
    /// The bytes of all its values but those of its references.
    values: usize,
    /// The bytes of its references: a picture it carries is in one.
    carried: usize,
    /// How many powers of ten it makes the sizes in it larger or smaller by.
    growth: f64,
}

/// What an element becomes with all that is in it and all it leads to.
#[derive(Clone, Copy, Default)]
struct Reach {
    held: f64,
    work: f64,
    /// The shapes in it that take the paint of what is around them, and their points.
    shapes: f64,
    points: f64,
    height: u32,
    growth: f64,
}

impl Reach {
    /// `other` is there too, `times` times. One that is `shared` is held once, where it stands.
    fn takes(&mut self, other: Reach, times: f64, shared: bool) {
        if !shared {
            self.held += other.held * times;
        }
        self.work += other.work * times;
        self.height = self.height.max(other.height);
        self.growth = self.growth.max(other.growth);
    }

    fn hold(&mut self, bytes: f64) {
        self.held += bytes;
        self.work += bytes;
    }
}

#[derive(Clone, Copy)]
enum State {
    New,
    /// What it leads to is being told.
    Open,
    Told(Reach),
}

struct Scale<'a, 'input> {
    xml: &'a Document<'input>,
    styles: StyleSheet<'a>,
    /// The first and the last element of each name: the library takes the one or the other.
    names: HashMap<&'a str, [NodeId; 2]>,
    own: Vec<Own>,
    sets: Vec<Vec<NodeId>>,
    states: Vec<State>,
    words: bool,
    /// Whether a shape may take the paint of what uses it, which is then copied for it.
    context: bool,
    /// Whether the size of a round shape is told in parts of another size.
    relative: bool,
    /// How many powers of ten the sizes others are parts of are from one.
    span: f64,
    looks: usize,
}

impl<'a, 'input> Scale<'a, 'input> {
    fn new(xml: &'a Document<'input>) -> Result<Self, Refused> {
        let nodes = xml.descendants().count();
        let mut styles = StyleSheet::new();
        let sheets = xml
            .descendants()
            .filter(|node| node.tag_name().name() == "style");
        let mut all = 0;
        for text in sheets.filter_map(|sheet| sheet.text()) {
            all += text.len();
            if !styles_fit(text) || styles.rules.len() > SELECTORS / 8 {
                return Err(Refused::TooLarge);
            }
            styles.parse_more(text);
        }
        let mut names: HashMap<&str, [NodeId; 2]> = HashMap::new();
        for node in xml.descendants() {
            for id in node.attributes().filter(|value| value.name() == "id") {
                let places = names.entry(id.value()).or_insert([node.id(); 2]);
                places[1] = node.id();
            }
        }
        Ok(Scale {
            xml,
            styles,
            names,
            own: vec![Own::default(); nodes],
            sets: vec![Vec::new()],
            states: vec![State::New; nodes],
            words: false,
            context: xml.input_text().contains("context-"),
            relative: false,
            span: 0.0,
            looks: all,
        })
    }

    /// Reads what each element says.
    fn look(&mut self) -> Result<(), Refused> {
        for node in self.xml.descendants().filter(Node::is_element) {
            let around = node.parent().map_or(0, |parent| parent.id().get_usize());
            let own = self.says(node, self.own[around])?;
            self.own[node.id().get_usize()] = own;
            let drawing = |value: roxmltree::Attribute<'_, '_>| {
                let start = value.value().get(..40).unwrap_or(value.value());
                start.contains("svg") || start.contains("text/plain")
            };
            self.words |= node.tag_name().name() == "text"
                || node
                    .attributes()
                    .any(|value| value.name() == "href" && drawing(value));
        }
        Ok(())
    }

    /// What `node` says, inside an element that says `around`.
    fn says(&mut self, node: Node<'a, 'input>, around: Own) -> Result<Own, Refused> {
        let mut own = Own {
            values: 0,
            carried: 0,
            growth: 0.0,
            ..around
        };
        own.leads[INHERITED..].fill(NOWHERE);
        let mut said = [false; 8];
        let styles = std::mem::take(&mut self.styles);
        self.looks += styles.rules.len();
        let matching = styles
            .rules
            .iter()
            .filter(|rule| rule.selector.matches(&Element(node)));
        let sheet = matching.flat_map(|rule| &rule.declarations);
        let sheet = sheet.map(|said| (said.name, said.value));
        let style = node.attribute("style").unwrap_or_default();
        let style = DeclarationTokenizer::from(style).map(|said| (said.name, said.value));
        let values = node.attributes().map(|said| (said.name(), said.value()));
        for (name, value) in values.chain(sheet).chain(style) {
            self.looks += value.len();
            if self.looks > LOOKS {
                return Err(Refused::TooLarge);
            }
            let leads = match name {
                "fill" => FILL..=FILL,
                "stroke" => STROKE..=STROKE,
                "marker" => START..=END,
                "marker-start" => START..=START,
                "marker-mid" => MID..=MID,
                "marker-end" => END..=END,
                "mask" => MASK..=MASK,
                "clip-path" => CLIP..=CLIP,
                "filter" => FILTER..=FILTER,
                "href" => {
                    own.carried += value.len();
                    continue;
                }
                name => {
                    own.values += value.len() + SAID;
                    match name {
                        "stroke-dasharray" => own.dashes = own.dashes.max(value.len()),
                        "font" | "font-family" => own.fonts = own.fonts.max(value.len()),
                        _ => {}
                    }
                    own.growth += self.grows(node, name, value);
                    continue;
                }
            };
            own.values += value.len() + SAID;
            for lead in leads {
                let mut set = if value.trim() == "inherit" {
                    self.sets[around.leads[lead]].clone()
                } else {
                    self.places(value)
                };
                // Which of two sayings holds is not looked at: both do.
                if std::mem::replace(&mut said[lead], true) {
                    set.extend(&self.sets[own.leads[lead]]);
                }
                own.leads[lead] = self.keep(set);
            }
        }
        self.styles = styles;
        Ok(own)
    }

    /// How many powers of ten the value `value` of `name` makes the sizes in `node` larger or
    /// smaller by.
    fn grows(&mut self, node: Node<'_, '_>, name: &str, value: &str) -> f64 {
        let view = matches!(node.tag_name().name(), "svg" | "symbol" | "use");
        let size = match name {
            "font" => FontShorthand::from_str(value).map_or("", |font| font.font_size),
            "font-size" => value,
            "width" | "height" if view => value,
            "viewBox" => {
                let sizes = value.split([' ', ',', '\t', '\n', '\r']);
                let sizes = sizes.filter_map(|size| size.parse::<f64>().ok());
                self.span = sizes.map(powers).fold(self.span, f64::max);
                return 0.0;
            }
            _ => return 0.0,
        };
        match Length::from_str(size.trim()) {
            Ok(size) => {
                let (size, relative) = measured(size);
                if relative {
                    return powers(size);
                }
                self.span = self.span.max(powers(size));
                0.0
            }
            // `larger`, or one by its name.
            Err(_) => 0.1,
        }
    }

    fn keep(&mut self, set: Vec<NodeId>) -> Set {
        if set.is_empty() {
            return NOWHERE;
        }
        self.sets.push(set);
        self.sets.len() - 1
    }

    /// The elements each `url(#name)` in `value` leads to.
    fn places(&self, value: &str) -> Vec<NodeId> {
        let mut places = Vec::new();
        for (at, start) in value.match_indices("url(") {
            let rest = value[at + start.len()..].trim_start();
            let quote = rest.starts_with(['"', '\'']);
            let rest = rest.trim_start_matches(['"', '\'']).trim_start();
            let end = rest.find(|c| matches!(c, '"' | '\'') || (!quote && matches!(c, ' ' | ')')));
            let name = rest[..end.unwrap_or(rest.len())].trim_end();
            places.extend(name.strip_prefix('#').map(|name| self.named(name)));
        }
        places.into_iter().flatten().collect()
    }

    /// The elements called `name`, each once.
    fn named(&self, name: &str) -> impl Iterator<Item = NodeId> + use<> {
        let [first, last] = match self.names.get(name) {
            Some([first, last]) => [Some(*first), (first != last).then_some(*last)],
            None => [None, None],
        };
        first.into_iter().chain(last)
    }

    /// The elements the `href` of `node` leads to, when it is of a kind that is followed.
    fn linked(&self, node: Node<'_, '_>) -> Vec<NodeId> {
        const FOLLOWED: [&str; 8] = [
            "use",
            "tref",
            "textPath",
            "feImage",
            "pattern",
            "linearGradient",
            "radialGradient",
            "filter",
        ];
        if !FOLLOWED.contains(&node.tag_name().name()) {
            return Vec::new();
        }
        let values = node.attributes().filter(|value| value.name() == "href");
        let names = values.filter_map(|value| {
            let name = value.value().trim_start().strip_prefix('#')?;
            Some(self.named(name.split(' ').next()?))
        });
        names.flatten().collect()
    }

    /// What `node` becomes, `depth` deep.
    fn visit(&mut self, node: Node<'a, 'input>, depth: u32) -> Result<Reach, Refused> {
        let index = node.id().get_usize();
        let height = match self.states[index] {
            State::Open => return Err(Refused::Broken),
            State::Told(reach) => reach.height,
            State::New => 0,
        };
        if depth + height > DEEPEST {
            return Err(Refused::TooLarge);
        }
        if let State::Told(reach) = self.states[index] {
            return Ok(reach);
        }
        self.states[index] = State::Open;
        let mut reach = self.weigh(node, depth)?;
        reach.height += 1;
        reach.growth += self.own[index].growth;
        self.states[index] = State::Told(reach);
        Ok(reach)
    }

    #[allow(clippy::cast_precision_loss, reason = "a bound needs no last digit")]
    fn weigh(&mut self, node: Node<'a, 'input>, depth: u32) -> Result<Reach, Refused> {
        let own = self.own[node.id().get_usize()];
        let tag = node.tag_name().name();
        let mut reach = Reach::default();
        reach.hold(if tag == "stop" { PART } else { ELEMENT });
        reach.hold(own.values as f64 * VALUE + own.carried as f64);
        reach.work += self.styles.rules.len() as f64 * STYLE;
        for child in node.children().filter(Node::is_element) {
            let child = self.visit(child, depth + 1)?;
            reach.takes(child, 1.0, false);
            reach.shapes += child.shapes;
            reach.points += child.points;
        }
        for lead in [MASK, CLIP, FILTER] {
            for place in self.sets[own.leads[lead]].clone() {
                self.follow(&mut reach, place, 1.0, depth)?;
            }
        }
        // The shapes here that take a paint, and the points a marker may be on.
        let (mut shapes, mut points) = (0.0, 0.0);
        match tag {
            "path" | "polyline" | "polygon" | "rect" | "circle" | "ellipse" | "line" => {
                let (pieces, relative) = pieces(node, tag);
                self.relative |= relative;
                reach.hold(pieces * PIECE);
                shapes = 1.0;
                points = numbers(node) as f64 + 16.0 + pieces;
            }
            "text" | "tspan" | "tref" | "textPath" | "a" => {
                let mut letters = letters(node.children());
                for place in self.linked(node) {
                    if tag == "tref" {
                        let place = self.place(place)?;
                        letters += self.letters_in(place)?;
                    } else {
                        self.follow(&mut reach, place, 1.0, depth)?;
                    }
                }
                reach.hold(letters as f64 * LETTER + own.fonts as f64 * VALUE);
                // Each letter may stand alone, with a line under, over and through it.
                shapes = (letters as f64 + 1.0) * 4.0;
            }
            _ => {
                for place in self.linked(node) {
                    let place = self.place(place)?;
                    let used = self.visit(place, depth + 1)?;
                    reach.takes(used, 1.0, false);
                    if tag == "use" {
                        shapes = used.shapes + 1.0;
                        points = used.points;
                    }
                }
            }
        }
        if shapes > 0.0 {
            reach.shapes += shapes;
            reach.points += points;
            self.paint(&mut reach, node, (shapes, points), depth)?;
        }
        Ok(reach)
    }

    /// The paints and markers that `shapes` shapes with `points` points take from `node`.
    #[allow(clippy::cast_precision_loss, reason = "a bound needs no last digit")]
    fn paint(
        &mut self,
        reach: &mut Reach,
        node: Node<'a, 'input>,
        (shapes, points): (f64, f64),
        depth: u32,
    ) -> Result<(), Refused> {
        let own = self.own[node.id().get_usize()];
        reach.hold(own.dashes as f64 * VALUE * shapes);
        // What is used stands inside `node`, and its paint inside that.
        let mut below = Reach::default();
        let paints = [FILL, STROKE].map(|lead| self.sets[own.leads[lead]].clone());
        for place in paints.iter().flatten() {
            self.follow(&mut below, *place, shapes, depth)?;
        }
        for (lead, times) in [(START, shapes), (MID, points), (END, shapes)] {
            for place in self.sets[own.leads[lead]].clone() {
                // One on a shape of its own is not painted again.
                let place = self.place(place)?;
                if node.ancestors().any(|around| around == place) {
                    continue;
                }
                let marker = self.visit(place, depth + 1)?;
                below.takes(marker, times, false);
                if self.context {
                    for paint in paints.iter().flatten() {
                        self.follow(&mut below, *paint, times * marker.shapes, depth)?;
                    }
                }
            }
        }
        reach.held += below.held;
        reach.work += below.work;
        reach.height += below.height;
        reach.growth += below.growth;
        Ok(())
    }

    /// `reach` leads to the element `place`, `times` times.
    fn follow(
        &mut self,
        reach: &mut Reach,
        place: NodeId,
        times: f64,
        depth: u32,
    ) -> Result<(), Refused> {
        let place = self.place(place)?;
        let other = self.visit(place, depth + 1)?;
        reach.takes(other, times, self.shared(place));
        Ok(())
    }

    fn place(&self, place: NodeId) -> Result<Node<'a, 'input>, Refused> {
        self.xml.get_node(place).ok_or(Refused::Broken)
    }

    /// Whether what `node` becomes is kept for its next use: not when it fits itself to each shape.
    fn shared(&self, node: Node<'_, '_>) -> bool {
        const USER: &str = "userSpaceOnUse";
        let values = |name| {
            let values = node.attributes().filter(move |value| value.name() == name);
            values.map(|value| value.value())
        };
        // One that says nothing fits itself to the shape, or does not.
        let user = |name| values(name).next().is_some() && values(name).all(|value| value == USER);
        let not_shape = |name| values(name).all(|value| value == USER);
        let alone = values("href").next().is_none();
        match node.tag_name().name() {
            "clipPath" => not_shape("clipPathUnits"),
            "mask" => user("maskUnits") && not_shape("maskContentUnits"),
            "filter" => alone && user("filterUnits") && not_shape("primitiveUnits"),
            "pattern" => {
                let user = user("patternUnits") && not_shape("patternContentUnits");
                alone && user && !self.context
            }
            "linearGradient" | "radialGradient" => alone && user("gradientUnits") && !self.context,
            _ => false,
        }
    }

    /// The bytes of all the texts in `node`.
    fn letters_in(&mut self, node: Node<'_, '_>) -> Result<usize, Refused> {
        self.looks += node.descendants().count();
        if self.looks > LOOKS {
            return Err(Refused::TooLarge);
        }
        Ok(letters(node.descendants()))
    }
}

/// The bytes of the texts among `nodes`.
fn letters<'a, 'input: 'a>(nodes: impl Iterator<Item = Node<'a, 'input>>) -> usize {
    let texts = nodes.filter(Node::is_text).filter_map(|node| node.text());
    texts.map(str::len).sum()
}

/// How many numbers say where the points of `node` are.
fn numbers(node: Node<'_, '_>) -> usize {
    let points = node
        .attributes()
        .filter(|value| matches!(value.name(), "d" | "points"));
    let count = |text: &str| {
        let mut inside = false;
        let starts = text.bytes().filter(|byte| {
            let number = byte.is_ascii_digit() || *byte == b'.';
            let starts = number && (!inside || *byte == b'.');
            inside = number;
            starts
        });
        starts.count()
    };
    points.map(|value| count(value.value())).sum()
}

/// How many powers of ten `size` is from one.
fn powers(size: f64) -> f64 {
    if size == 0.0 {
        0.0
    } else {
        size.abs().log10().abs()
    }
}

/// The largest `size` is on the canvas, or in the size it is a part of; whether it is such a part.
fn measured(size: Length) -> (f64, bool) {
    match size.unit {
        LengthUnit::Percent => (size.number / 100.0, true),
        LengthUnit::Em | LengthUnit::Ex => (size.number, true),
        LengthUnit::None | LengthUnit::Px => (size.number, false),
        // An inch is 96.
        _ => (size.number * 96.0, false),
    }
}

/// How many pieces the arcs of the shape `node` are cut into besides the usual four of each, and
/// whether a size of it is a part of another.
fn pieces(node: Node<'_, '_>, tag: &str) -> (f64, bool) {
    let sized = |names: &[&str]| -> Vec<(f64, bool)> {
        let values = node.attributes();
        let values = values.filter(|value| names.contains(&value.name()));
        let sizes = values.filter_map(|value| Length::from_str(value.value().trim()).ok());
        let sizes = sizes.map(measured).filter(|(size, _)| *size != 0.0);
        sizes.collect()
    };
    let (radii, others) = match tag {
        "path" => {
            let paths = node.attributes().filter(|value| value.name() == "d");
            return (paths.map(|path| arcs(path.value())).sum(), false);
        }
        "circle" => (sized(&["r"]), sized(&["cx", "cy"])),
        "ellipse" => (sized(&["rx", "ry"]), sized(&["cx", "cy"])),
        "rect" if !sized(&["rx", "ry"]).is_empty() => {
            (sized(&["rx", "ry", "width", "height"]), sized(&["x", "y"]))
        }
        _ => return (0.0, false),
    };
    let relative = radii.iter().chain(&others).any(|(_, relative)| *relative);
    let part = |relative: bool, power: f64| if relative { 10_f64.powf(power) } else { 1.0 };
    let largest = radii.iter().chain(&others);
    let largest = largest.map(|(size, relative)| size.abs() * part(*relative, SPAN));
    let largest = largest.fold(0.0, f64::max);
    let least = radii.iter();
    let least = least.map(|(size, relative)| size.abs() * part(*relative, -SPAN));
    let least = least.fold(f64::INFINITY, f64::min);
    // Where it stands is rounded, which moves the ends of an arc apart.
    (cut(largest, largest * 1e-6, least), relative)
}

/// How many pieces the arcs of the path `path` are cut into besides the usual four of each.
fn arcs(path: &str) -> f64 {
    if !path.contains(['a', 'A']) {
        return 0.0;
    }
    let mut pieces = 0.0;
    // How far from the middle the end of what is drawn is at most.
    let mut far = 0.0;
    for part in PathParser::from(path).map_while(Result::ok) {
        let (absolute, x, y) = match part {
            PathSegment::MoveTo { abs, x, y }
            | PathSegment::LineTo { abs, x, y }
            | PathSegment::CurveTo { abs, x, y, .. }
            | PathSegment::SmoothCurveTo { abs, x, y, .. }
            | PathSegment::Quadratic { abs, x, y, .. }
            | PathSegment::SmoothQuadratic { abs, x, y }
            | PathSegment::EllipticalArc { abs, x, y, .. } => (abs, x, y),
            // The other side stays where it is.
            PathSegment::HorizontalLineTo { x, .. } => (false, x, 0.0),
            PathSegment::VerticalLineTo { y, .. } => (false, 0.0, y),
            PathSegment::ClosePath { .. } => continue,
        };
        let step = x.abs() + y.abs();
        if let PathSegment::EllipticalArc { rx, ry, .. } = part {
            let (rx, ry) = (rx.abs(), ry.abs());
            let across = if absolute { step + far } else { step };
            pieces += cut(rx.max(ry), across, rx.min(ry));
        }
        far = if absolute { step } else { far + step };
    }
    pieces
}

/// How many pieces more than four an arc is cut into, whose larger radius is `largest`, whose
/// smaller one is `least`, and whose ends are `across` from each other at most: radii too small
/// for that are made larger, both by as much.
fn cut(largest: f64, across: f64, least: f64) -> f64 {
    if least == 0.0 {
        return 0.0;
    }
    let radius = largest * (across / least).max(1.0);
    ((radius * 11.2).powf(1.0 / 6.0) - 4.0).max(0.0)
}

/// An element as a style sheet looks at it.
struct Element<'a, 'input>(Node<'a, 'input>);

impl simplecss::Element for Element<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Element)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Element)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: AttributeOperator<'_>) -> bool {
        self.0
            .attribute(name)
            .is_some_and(|value| operator.matches(value))
    }

    fn pseudo_class_matches(&self, class: PseudoClass<'_>) -> bool {
        matches!(class, PseudoClass::FirstChild) && self.prev_sibling_element().is_none()
    }
}
