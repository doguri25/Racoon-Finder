//! A sample of a font file (PRD VIEW-03): what it calls itself, and sentences in its letters.
//!
//! The program that reads for the app ([`apart`](crate::apart)) draws it: what draws a letter is a
//! program in the file. The letters are drawn as a mask, for the screen to give them its color.

use std::ffi::OsStr;
use std::path;
use std::time::Duration;

use resvg::tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, Transform};
use rf_vfs::CancelToken;
use serde::{Deserialize, Serialize};
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection, OutlinePen};
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};

use crate::apart::{Bounds, Gone, Work, once};
use crate::{Pixels, guarded};

/// How large the letters are, in pixels: each sentence is there once in each.
const SIZES: [f32; 3] = [56.0, 36.0, 24.0];
/// How many sentences are shown at most, and how many letters of a font that has none of them.
const SENTENCES: usize = 3;
const LETTERS: usize = 40;
/// How high the picture is at most.
const HIGHEST: f32 = 4000.0;
/// The room between two sizes, in letters of the larger one.
const GAP: f32 = 0.4;
/// What drawing it may take.
const BOUNDS: Bounds = Bounds {
    latest: Duration::from_secs(5),
    memory: 256 * 1024 * 1024,
};

/// What a sample is to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wish {
    /// How wide the picture is, in pixels.
    pub width: u16,
    /// The sentences, the best first: the first few the font has every letter of are shown.
    pub sentences: Vec<String>,
    /// The language to say its names in, when it has them in more than one (`ko`).
    pub language: String,
}

/// A font as it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    /// What the font calls itself, when it does.
    pub family: Option<String>,
    pub style: Option<String>,
    /// How many fonts the file has: the first is the one that shows.
    pub faces: usize,
    /// The sentences, black where the letters are and clear elsewhere; `None` when the font has no
    /// letters that are drawn (one of pictures).
    pub letters: Option<Pixels>,
}

/// Why there is no sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoFont {
    /// It is no font file, or it is damaged.
    Broken,
    /// It takes too much memory or time.
    TooMuch,
    /// The [`CancelToken`] stopped it.
    Stopped,
}

/// Whether a file called `name` is a font this module reads.
pub fn is_named(name: &OsStr) -> bool {
    let kind = path::Path::new(name).extension().and_then(OsStr::to_str);
    kind.is_some_and(|kind| {
        ["ttf", "otf", "ttc", "otc"]
            .iter()
            .any(|known| kind.eq_ignore_ascii_case(known))
    })
}

/// The sample of the font in `bytes`, as `wish` wants it.
pub fn sample(bytes: Vec<u8>, wish: Wish, cancel: &CancelToken) -> Result<Sample, NoFont> {
    match once::<Answer>(Work::Font(wish), bytes, BOUNDS, cancel) {
        Ok((Ok(told), rgba)) => Ok(Sample {
            family: told.family,
            style: told.style,
            faces: told.faces,
            letters: Pixels::sized(told.size, rgba),
        }),
        Ok((Err(why), _)) => Err(why),
        Err(Gone::Stopped) => Err(NoFont::Stopped),
        Err(Gone::Missing) => Err(NoFont::Broken),
        Err(Gone::Late | Gone::Ended) => Err(NoFont::TooMuch),
    }
}

type Answer = Result<Told, NoFont>;

/// What the program that reads tells; the pixels come with it.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Told {
    family: Option<String>,
    style: Option<String>,
    faces: usize,
    size: (u32, u32),
}

/// Draws the sample, in the program that reads.
pub(crate) fn serve(bytes: &[u8], wish: &Wish) -> (Answer, Vec<u8>) {
    match guarded(|| draw(bytes, wish)).flatten() {
        Some((told, rgba)) => (Ok(told), rgba),
        None => (Err(NoFont::Broken), Vec::new()),
    }
}

fn draw(bytes: &[u8], wish: &Wish) -> Option<(Told, Vec<u8>)> {
    let file = FileRef::new(bytes).ok()?;
    let faces = file.fonts().count();
    let font = file.fonts().find_map(Result::ok)?;
    let called = |ids: [StringId; 2]| ids.iter().find_map(|id| name(&font, *id, &wish.language));
    let mut told = Told {
        family: called([StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME]),
        style: called([
            StringId::TYPOGRAPHIC_SUBFAMILY_NAME,
            StringId::SUBFAMILY_NAME,
        ]),
        faces,
        size: (0, 0),
    };
    let Some(pixels) = Sheet::of(&font, wish).and_then(|sheet| sheet.paint()) else {
        // Of one without letters and without a name nothing is left.
        return told.family.is_some().then_some((told, Vec::new()));
    };
    told.size = (pixels.width(), pixels.height());
    Some((told, pixels.take_demultiplied()))
}

/// What the font says in `language` for `id`, or in English, or in the first language it has.
fn name(font: &FontRef<'_>, id: StringId, language: &str) -> Option<String> {
    /// The most letters of a name.
    const LONGEST: usize = 200;
    let mut all = font.localized_strings(id);
    let own = all.find(|it| it.language().is_some_and(|its| its.starts_with(language)));
    let it = own.or_else(|| font.localized_strings(id).english_or_first())?;
    let text: String = it.chars().take(LONGEST).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// The sentences as they stand on the picture.
struct Sheet<'a> {
    outlines: OutlineGlyphCollection<'a>,
    width: f32,
    height: f32,
    /// Each letter: how large it is, and where it stands.
    letters: Vec<(GlyphId, f32, (f32, f32))>,
}

impl<'a> Sheet<'a> {
    /// `None` when the font has nothing to show.
    fn of(font: &FontRef<'a>, wish: &Wish) -> Option<Sheet<'a>> {
        let outlines = font.outline_glyphs();
        outlines.format()?;
        let sentences = sentences(font, wish);
        let mut sheet = Sheet {
            outlines,
            width: f32::from(wish.width),
            height: 0.0,
            letters: Vec::new(),
        };
        for size in SIZES {
            for sentence in &sentences {
                sheet.write(font, sentence, size);
            }
            sheet.height += size * GAP;
        }
        (!sheet.letters.is_empty()).then_some(sheet)
    }

    /// Adds `sentence` below what is there: as many lines as it takes, parted at blanks where that
    /// goes.
    fn write(&mut self, font: &FontRef<'_>, sentence: &[Glyph], size: f32) {
        let metrics = font.metrics(Size::new(size), LocationRef::default());
        // What a damaged font says of itself puts no line out of sight.
        let ascent = metrics.ascent.clamp(size * 0.6, size * 1.6);
        let descent = (-metrics.descent).clamp(size * 0.1, size);
        let widths = font.glyph_metrics(Size::new(size), LocationRef::default());
        let wide = |glyph: &Glyph| {
            let width = widths.advance_width(glyph.id).unwrap_or(size / 2.0);
            width.clamp(0.0, size * 4.0)
        };
        let mut rest = sentence;
        while !rest.is_empty() && self.height + ascent + descent <= HIGHEST {
            let mut across = 0.0;
            let fits = rest.iter().take_while(|glyph| {
                across += wide(glyph);
                across <= self.width
            });
            let fits = fits.count().max(1);
            // The last blank of the line, when a word goes on past it.
            let blank = rest[..fits].iter().rposition(|glyph| glyph.blank);
            let ends = match blank {
                Some(blank) if fits < rest.len() && blank > 0 => blank + 1,
                _ => fits,
            };
            let (line, more) = rest.split_at(ends);
            let mut across = 0.0;
            for glyph in line {
                if !glyph.blank {
                    let at = (across, self.height + ascent);
                    self.letters.push((glyph.id, size, at));
                }
                across += wide(glyph);
            }
            self.height += ascent + descent;
            rest = more;
        }
    }

    /// `None` when not one letter can be drawn.
    fn paint(&self) -> Option<Pixmap> {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "both are within bounds"
        )]
        let side = |length: f32| length.ceil().clamp(1.0, HIGHEST) as u32;
        let mut canvas = Pixmap::new(side(self.width), side(self.height))?;
        let paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        let mut any = false;
        for (glyph, size, (left, base)) in &self.letters {
            // One letter that fails leaves the others.
            if let Some(path) = outline(&self.outlines, *glyph, *size) {
                let place = Transform::from_row(1.0, 0.0, 0.0, -1.0, *left, *base);
                canvas.fill_path(&path, &paint, FillRule::Winding, place, None);
                any = true;
            }
        }
        any.then_some(canvas)
    }
}

/// The outline of `glyph` at `size`, when it has one that can be drawn.
fn outline(outlines: &OutlineGlyphCollection<'_>, glyph: GlyphId, size: f32) -> Option<Path> {
    let mut pen = Pen(PathBuilder::new());
    let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
    outlines.get(glyph)?.draw(settings, &mut pen).ok()?;
    pen.0.finish()
}

/// A letter of the font.
struct Glyph {
    id: GlyphId,
    /// It shows nothing, and a line may end there.
    blank: bool,
}

/// The sentences of `wish` that `font` has every letter of, or the first letters it has.
fn sentences(font: &FontRef<'_>, wish: &Wish) -> Vec<Vec<Glyph>> {
    /// How many letters are looked at for those that show something.
    const LOOK: usize = 2000;
    let map = font.charmap();
    let written = |sentence: &String| {
        let glyph = |letter: char| {
            let id = map.map(letter).filter(|id| id.to_u32() != 0);
            let blank = letter == ' ';
            // A font without a blank has room for one all the same.
            let id = id.or(blank.then_some(GlyphId::NOTDEF))?;
            Some(Glyph { id, blank })
        };
        sentence.chars().map(glyph).collect::<Option<Vec<_>>>()
    };
    let known: Vec<_> = wish.sentences.iter().filter_map(written).collect();
    if !known.is_empty() {
        return known.into_iter().take(SENTENCES).collect();
    }
    let outlines = font.outline_glyphs();
    let shows = |id: &GlyphId| outline(&outlines, *id, SIZES[0]).is_some();
    let letters = map.mappings().map(|(_, id)| id).take(LOOK).filter(shows);
    let letters = letters.map(|id| Glyph { id, blank: false });
    vec![letters.take(LETTERS).collect()]
}

struct Pen(PathBuilder);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.0.quad_to(cx0, cy0, x, y);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.0.cubic_to(cx0, cy0, cx1, cy1, x, y);
    }

    fn close(&mut self) {
        self.0.close();
    }
}
