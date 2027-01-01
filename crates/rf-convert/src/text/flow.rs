//! Text as it comes out of a file: lines, and the rows of tables.

/// Text in the making. Of a row whose cells have a line each these stand beside each other, with tabs
/// between them, as a workbook takes them. A table is also used as a frame around some text: there the
/// cells come one after another.
///
/// It holds a little more than `most` letters, and then nothing more: who keeps it cuts it where a letter
/// ends.
pub(super) struct Flow {
    text: Vec<u8>,
    /// How many letters there is room for.
    left: usize,
    is_cut: bool,
    /// How many lines have ended.
    lines: usize,
    rows: Vec<Row>,
}

/// A row that is not at its end.
#[derive(Default)]
struct Row {
    /// Where the cell at work begins, and how many lines had ended there.
    cell: (usize, usize),
    /// Where the cells before it end.
    ends: Vec<usize>,
    /// One of them has several lines.
    is_frame: bool,
}

impl Flow {
    pub fn new(most: usize) -> Flow {
        Flow {
            text: Vec::new(),
            left: most.saturating_add(64),
            is_cut: false,
            lines: 0,
            rows: Vec::new(),
        }
    }

    /// Adds `text`, or as much of it as there is room for.
    pub fn add(&mut self, text: &str) {
        if self.is_cut {
            return;
        }
        let mut kept = text;
        // No letter has no bytes.
        if text.len() > self.left {
            if let Some((end, _)) = text.char_indices().nth(self.left) {
                kept = &text[..end];
                self.is_cut = true;
            }
            self.left -= kept.chars().count();
        } else {
            self.left -= text.chars().count();
        }
        self.lines += kept.bytes().filter(|byte| *byte == b'\n').count();
        self.text.extend(kept.as_bytes());
    }

    /// Ends the line, when one has begun.
    pub fn end_line(&mut self) {
        if !self.text.is_empty() && !self.text.ends_with(b"\n") {
            self.add("\n");
        }
    }

    pub fn begin_row(&mut self) {
        self.end_line();
        self.rows.push(Row::default());
    }

    pub fn begin_cell(&mut self) {
        let at = (self.text.len(), self.lines);
        if let Some(row) = self.rows.last_mut() {
            row.cell = at;
        }
    }

    pub fn end_cell(&mut self) {
        let Some(row) = self.rows.last() else {
            return;
        };
        let (begin, lines) = row.cell;
        while !self.is_cut && self.text.len() > begin && self.text.ends_with(b"\n") {
            self.text.pop();
            self.lines -= 1;
            self.left += 1;
        }
        if let Some(row) = self.rows.last_mut() {
            row.is_frame |= self.lines > lines;
        }
        let end = self.text.len();
        self.add("\n");
        if !self.is_cut
            && let Some(row) = self.rows.last_mut()
        {
            row.ends.push(end);
        }
    }

    pub fn end_row(&mut self) {
        let Some(row) = self.rows.pop() else {
            return;
        };
        if let Some((_, ends)) = row.ends.split_last()
            && !row.is_frame
        {
            for end in ends {
                self.text[*end] = b'\t';
            }
            self.lines -= ends.len();
        }
    }

    /// Nothing more is taken.
    /// Takes that what was to come here is not all there.
    pub fn cut(&mut self) {
        self.is_cut = true;
    }

    pub fn is_cut(&self) -> bool {
        self.is_cut
    }

    pub fn into_text(self) -> String {
        String::from_utf8(self.text).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A table whose cells say what `rows` does.
    fn put_table(flow: &mut Flow, rows: &[&[&str]]) {
        for row in rows {
            flow.begin_row();
            for cell in *row {
                flow.begin_cell();
                flow.add(cell);
                flow.end_line();
                flow.end_cell();
            }
            flow.end_row();
        }
    }

    #[test]
    fn cells_of_a_line_each_stand_beside_each_other() {
        let mut flow = Flow::new(1000);
        flow.add("회비");
        put_table(&mut flow, &[&["이름", "낸 돈"], &["하늘", "", "3,000"]]);
        flow.add("끝");
        assert_eq!(flow.into_text(), "회비\n이름\t낸 돈\n하늘\t\t3,000\n끝");
    }

    #[test]
    fn a_frame_around_some_text_keeps_its_lines() {
        let mut flow = Flow::new(1000);
        put_table(&mut flow, &[&["첫째\n둘째", "옆"], &["a", "b"]]);
        assert_eq!(flow.into_text(), "첫째\n둘째\n옆\na\tb\n");
    }

    #[test]
    fn a_table_in_a_cell_is_within_it() {
        let mut flow = Flow::new(1000);
        flow.begin_row();
        flow.begin_cell();
        put_table(&mut flow, &[&["a", "b"]]);
        flow.end_cell();
        flow.begin_cell();
        put_table(&mut flow, &[&["c", "d"], &["e", "f"]]);
        flow.end_cell();
        flow.end_row();
        assert_eq!(flow.into_text(), "a\tb\nc\td\ne\tf\n");
    }

    #[test]
    fn no_more_than_it_may_is_held() {
        let mut flow = Flow::new(100);
        for _ in 0..1000 {
            put_table(&mut flow, &[&["하늘", "바다"]]);
        }
        flow.end_cell();
        flow.end_row();
        assert!(flow.is_cut());
        let count = flow.into_text().chars().count();
        assert!((100..=164).contains(&count), "{count}");

        let mut flow = Flow::new(0);
        flow.add(&"가".repeat(1000));
        assert!(flow.is_cut());
        assert_eq!(flow.into_text(), "가".repeat(64));
    }
}
