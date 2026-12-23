//! Makes PDF files for the tests, object by object.

#![allow(dead_code, reason = "no test needs all of it")]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;

/// A file in the making. Object 1 is its root, object 2 the list of its pages.
pub struct Make {
    pub objects: Vec<Vec<u8>>,
    pages: Vec<usize>,
    /// What the root says besides.
    pub root: String,
}

impl Make {
    pub fn new() -> Make {
        Make {
            objects: vec![Vec::new(), Vec::new()],
            pages: Vec::new(),
            root: String::new(),
        }
    }

    /// Adds an object and gives its number.
    pub fn object(&mut self, body: impl Into<Vec<u8>>) -> usize {
        self.objects.push(body.into());
        self.objects.len()
    }

    /// The number the next object gets.
    pub fn next(&self) -> usize {
        self.objects.len() + 1
    }

    pub fn stream(&mut self, dict: &str, data: &[u8]) -> usize {
        let mut body = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend(data);
        body.extend(b"\nendstream");
        self.object(body)
    }

    /// A page of 600 × 800 points, which draws `content`; `more` is what its dictionary says
    /// besides, and may say another size.
    pub fn page(&mut self, content: &str, resources: &str, more: &str) -> usize {
        let content = self.stream("", content.as_bytes());
        let size = if more.contains("/MediaBox") {
            ""
        } else {
            "/MediaBox [0 0 600 800]"
        };
        let page = self.object(format!(
            "<< /Type /Page /Parent 2 0 R {size} /Contents {content} 0 R \
             /Resources << {resources} >> {more} >>"
        ));
        self.pages.push(page);
        page
    }

    /// A font whose letters are those of `text`, 500 thousandths wide each and 1000 for wide ones.
    /// Gives the font, and what writes a text of these letters.
    pub fn font(&mut self, text: &str, down: bool) -> (usize, impl Fn(&str) -> String + use<>) {
        let letters: Vec<char> = text.chars().collect::<BTreeSet<_>>().into_iter().collect();
        let mut map = String::from(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
             /CMapName /Test def /CMapType 2 def\n\
             1 begincodespacerange <0000> <ffff> endcodespacerange\n",
        );
        let mut wide = String::new();
        let _ = writeln!(map, "{} beginbfchar", letters.len());
        for (at, letter) in letters.iter().enumerate() {
            let code = at + 1;
            let _ = write!(map, "<{code:04x}> <");
            for unit in letter.encode_utf16(&mut [0; 2]) {
                let _ = write!(map, "{unit:04x}");
            }
            map.push_str(">\n");
            let width = if letter.is_ascii() { 500 } else { 1000 };
            let _ = write!(wide, "{code} [{width}] ");
        }
        map.push_str("endbfchar endcmap end end");
        let map = self.stream("", map.as_bytes());
        let way = if down { 'V' } else { 'H' };
        let about = self.object(
            "<< /Type /FontDescriptor /FontName /Test /Flags 4 /FontBBox [0 -200 1000 900] \
             /ItalicAngle 0 /Ascent 880 /Descent -120 /CapHeight 700 /StemV 80 >>",
        );
        let of = self.object(format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Test /CIDSystemInfo \
             << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> \
             /FontDescriptor {about} 0 R /W [{wide}] >>"
        ));
        let font = self.object(format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /Identity-{way} \
             /DescendantFonts [{of} 0 R] /ToUnicode {map} 0 R >>"
        ));
        let write = move |text: &str| {
            let code = |letter: char| letters.iter().position(|known| *known == letter);
            let codes = text.chars().map(|letter| {
                let code = code(letter).expect("a letter of the font") + 1;
                format!("{code:04x}")
            });
            format!("<{}>", codes.collect::<String>())
        };
        (font, write)
    }

    pub fn done(mut self) -> Arc<Vec<u8>> {
        let kids: Vec<String> = self
            .pages
            .iter()
            .map(|page| format!("{page} 0 R"))
            .collect();
        let (kids, count) = (kids.join(" "), self.pages.len());
        let more = std::mem::take(&mut self.root);
        self.objects[0] = format!("<< /Type /Catalog /Pages 2 0 R {more} >>").into_bytes();
        self.objects[1] = format!("<< /Type /Pages /Kids [{kids}] /Count {count} >>").into_bytes();
        let mut file = b"%PDF-1.7\n".to_vec();
        let mut table = String::new();
        for (at, body) in self.objects.iter().enumerate() {
            let _ = writeln!(table, "{:010} 00000 n ", file.len());
            file.extend(format!("{} 0 obj\n", at + 1).bytes());
            file.extend(body);
            file.extend(b"\nendobj\n");
        }
        let (begin, count) = (file.len(), self.objects.len() + 1);
        let end = format!(
            "xref\n0 {count}\n0000000000 65535 f \n{table}trailer\n\
             << /Size {count} /Root 1 0 R >>\nstartxref\n{begin}\n%%EOF\n"
        );
        file.extend(end.bytes());
        Arc::new(file)
    }
}
