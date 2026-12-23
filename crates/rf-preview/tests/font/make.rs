//! Makes small font files for the tests: every letter is a square, or is made of others.

#![allow(dead_code, reason = "no test needs all of it")]

/// How wide a letter is, in thousandths of its size. One of Korean is twice as wide.
const WIDE: u16 = 500;

/// What a letter shows.
pub enum Shape {
    /// A square of 400 thousandths, 50 from the left, on the base line.
    Square,
    Nothing,
    /// Other letters of the font, by their number, each where it stands itself.
    Of(Vec<u16>),
}

#[derive(Default)]
pub struct Make {
    /// The letters from number 1 on. Number 0 is the one for what is missing.
    pub letters: Vec<(char, Shape)>,
    /// What the font calls itself: the language (0x409 is English, 0x412 Korean), what it names,
    /// and the name.
    pub names: Vec<(u16, u16, &'static str)>,
}

impl Make {
    /// A font with the letters of `text`.
    pub fn new(text: &str) -> Make {
        let mut letters: Vec<char> = text.chars().collect();
        letters.sort_unstable();
        letters.dedup();
        let shape = |letter: &char| match letter {
            ' ' => Shape::Nothing,
            _ => Shape::Square,
        };
        let letters = letters.iter().map(|letter| (*letter, shape(letter)));
        Make {
            letters: letters.collect(),
            names: vec![(0x409, 1, "Squares"), (0x409, 2, "Regular")],
        }
    }

    pub fn done(&self) -> Vec<u8> {
        self.at(0)
    }

    /// A file with this font `count` times.
    pub fn collection(&self, count: u32) -> Vec<u8> {
        let first = 12 + 4 * count;
        let mut all = b"ttcf\0\x01\0\0".to_vec();
        all.extend(count.to_be_bytes());
        for _ in 0..count {
            all.extend(first.to_be_bytes());
        }
        all.extend(self.at(first));
        all
    }

    /// The font, for a file with `before` bytes in front of it.
    fn at(&self, before: u32) -> Vec<u8> {
        let (glyf, loca) = self.outlines();
        let tables = [
            (b"cmap", self.map()),
            (b"glyf", glyf),
            (b"head", head()),
            (b"hhea", self.lines()),
            (b"hmtx", self.widths()),
            (b"loca", loca),
            (b"maxp", self.most()),
            (b"name", self.named()),
        ];
        let mut directory = vec![0, 1, 0, 0];
        directory.extend(words(&[8, 128, 3, 0]));
        let mut body = Vec::new();
        for (tag, table) in tables {
            let start = before + number(12 + 16 * 8 + body.len());
            directory.extend(tag);
            directory.extend([0; 4]);
            directory.extend(start.to_be_bytes());
            directory.extend(number(table.len()).to_be_bytes());
            body.extend(&table);
            body.resize(body.len().next_multiple_of(4), 0);
        }
        directory.extend(body);
        directory
    }

    fn outlines(&self) -> (Vec<u8>, Vec<u8>) {
        let (mut glyf, mut loca) = (Vec::new(), Vec::new());
        let shapes = self.letters.iter().map(|(_, shape)| shape);
        for shape in std::iter::once(&Shape::Square).chain(shapes) {
            loca.extend(number(glyf.len()).to_be_bytes());
            match shape {
                Shape::Nothing => {}
                Shape::Square => {
                    // One line around it, from its corner at the left on the base line.
                    glyf.extend(words(&[1, 50, 0, 450, 400, 3, 0]));
                    glyf.extend([1; 4]);
                    glyf.extend(words(&[50, 0, 400, 0]));
                    glyf.extend(words(&[0, 400, 0, u16::MAX - 399]));
                }
                Shape::Of(others) => {
                    glyf.extend(words(&[u16::MAX, 50, 0, 450, 400]));
                    for (at, other) in others.iter().enumerate() {
                        let more = if at + 1 < others.len() { 0x20 } else { 0 };
                        glyf.extend(words(&[0x3 | more, *other, 0, 0]));
                    }
                }
            }
        }
        loca.extend(number(glyf.len()).to_be_bytes());
        (glyf, loca)
    }

    fn map(&self) -> Vec<u8> {
        let mut table = words(&[0, 1, 3, 10, 0, 12, 12, 0]);
        let groups = number(self.letters.len());
        for part in [16 + 12 * groups, 0, groups] {
            table.extend(part.to_be_bytes());
        }
        for (glyph, (letter, _)) in (1_u32..).zip(&self.letters) {
            for part in [u32::from(*letter), u32::from(*letter), glyph] {
                table.extend(part.to_be_bytes());
            }
        }
        table
    }

    /// The number of the letters, that of what is missing with them.
    fn count(&self) -> u16 {
        u16::try_from(self.letters.len() + 1).expect("a few letters")
    }

    fn lines(&self) -> Vec<u8> {
        let mut table = words(&[1, 0, 880, u16::MAX - 119, 0, 2 * WIDE]);
        table.extend(words(&[0; 11]));
        table.extend(words(&[self.count()]));
        table
    }

    fn widths(&self) -> Vec<u8> {
        let wide = |letter: &char| if letter.is_ascii() { WIDE } else { 2 * WIDE };
        let letters = self.letters.iter().map(|(letter, _)| wide(letter));
        let all = std::iter::once(WIDE).chain(letters);
        all.flat_map(|wide| words(&[wide, 50])).collect()
    }

    fn most(&self) -> Vec<u8> {
        let mut table = words(&[1, 0, self.count(), 100, 10, 100, 10, 1]);
        table.extend(words(&[0; 6]));
        table.extend(words(&[100, 100]));
        table
    }

    fn named(&self) -> Vec<u8> {
        let count = u16::try_from(self.names.len()).expect("a few names");
        let mut table = words(&[0, count, 6 + 12 * count]);
        let mut texts = Vec::new();
        for (language, what, name) in &self.names {
            let text: Vec<u16> = name.encode_utf16().collect();
            let length = u16::try_from(2 * text.len()).expect("a short name");
            let start = u16::try_from(texts.len()).expect("a few names");
            table.extend(words(&[3, 1, *language, *what, length, start]));
            texts.extend(words(&text));
        }
        table.extend(texts);
        table
    }
}

fn head() -> Vec<u8> {
    let mut table = words(&[1, 0, 1, 0, 0, 0, 0x5f0f, 0x3cf5, 0, 1000]);
    table.extend([0; 16]);
    table.extend(words(&[0, 0, 1000, 1000, 0, 8, 2, 1, 0]));
    table
}

fn words(words: &[u16]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_be_bytes()).collect()
}

fn number(size: usize) -> u32 {
    u32::try_from(size).expect("a small font")
}
