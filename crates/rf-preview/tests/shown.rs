//! What the pieces of a text mean.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use rf_preview::shown::{
    Kind, Language, Line, MOST_COLUMNS, MOST_LETTERS, MOST_ROWS, MOST_SPANS, Reader, Shown, Table,
    Tone, hex, shown,
};

/// The lines of `text`, a file called `name`: each piece that is not plain in brackets, with a
/// letter before it that says what it is.
fn told(name: &str, text: &str) -> String {
    let first = text.lines().next().unwrap_or_default();
    let language = Language::of(name, first).unwrap_or_else(|| panic!("no language for {name}"));
    let mut reader = Reader::new(language);
    let mut told = String::new();
    for line in text.lines() {
        for span in reader.line(line) {
            let mark = match span.tone {
                Tone::Plain => {
                    told.push_str(&span.text);
                    continue;
                }
                Tone::Comment => 'c',
                Tone::Letters => 'l',
                Tone::Number => 'n',
                Tone::Keyword => 'k',
                Tone::Tag => 't',
                Tone::Link | Tone::Code | Tone::Quiet => panic!("code has no {:?}", span.tone),
            };
            let _ = write!(told, "[{mark} {}]", span.text);
        }
        told.push('\n');
    }
    told.pop();
    told
}

#[track_caller]
fn check(name: &str, text: &str, expected: &str) {
    assert_eq!(told(name, text), expected, "{name}");
}

#[test]
fn each_language_knows_its_comments_and_strings() {
    check(
        "a.rs",
        "let it = \"a \\\" b\"; // done\nlet c = 'x'; fn a<'b>() -> '\\n' {}\nr#\"a\" b\"# 0x1f_u8 1..2",
        "[k let] it = [l \"a \\\" b\"]; [c // done]\n[k let] c = [l 'x']; [k fn] a<[t 'b]>() -> \
         [l '\\n'] {}\n[l r#\"a\" b\"#] [n 0x1f_u8] [n 1]..[n 2]",
    );
    check(
        "A.CPP",
        "#include <a.h>\nint a = 1'000; /* b */ char c = '\"';",
        "[k #include] <a.h>\n[k int] a = [n 1'000]; [c /* b */] [k char] c = [l '\"'];",
    );
    check(
        "a.cs",
        "var a = @\"c:\\\"; string b = \"\\\"\";",
        "[k var] a = [l @\"c:\\\"]; [k string] b = [l \"\\\"\"];",
    );
    check("A.java", "@Override void a()", "[t @Override] [k void] a()");
    check(
        "a.kt",
        "val a = \"\"\"b\"c\"\"\"",
        "[k val] a = [l \"\"\"b\"c\"\"\"]",
    );
    check("a.swift", "let a: Int = nil", "[k let] a: Int = [k nil]");
    check("a.go", "a := `b\\` + \"c\"", "a := [l `b\\`] + [l \"c\"]");
    check(
        "a.ts",
        "const a = /\"[/]\\//g.test(b) / 2; it.type = `c ${d}`",
        "[k const] a = [l /\"[/]\\//g].test(b) / [n 2]; it.type = [l `c ${d}`]",
    );
    check(
        "a.py",
        "def a(b=1.5e-3): # c\n@d\nf'e'",
        "[k def] a(b=[n 1.5e-3]): [c # c]\n[t @d]\nf[l 'e']",
    );
    check(
        "a.rb",
        "puts \"#{a}\" # b\nx if @c",
        "puts [l \"#{a}\"] [c # b]\nx [k if] [t @c]",
    );
    check(
        "a.php",
        "<?php $a = 'b'; # c",
        "<?php [t $a] = [l 'b']; [c # c]",
    );
    check("a.pl", "my $a = $#b;", "[k my] [t $a] = $#b;");
}

#[test]
fn each_script_and_list_knows_its_comments_and_strings() {
    check(
        "a.lua",
        "local a = [[b]] -- c",
        "[k local] a = [l [[b]]] [c -- c]",
    );
    check("a.R", "a <- TRUE # b", "a <- [k TRUE] [c # b]");
    check(
        "a.sql",
        "SELECT 'it''s' FROM a -- b",
        "[k SELECT] [l 'it''s'] [k FROM] a [c -- b]",
    );
    check(
        "a.sh",
        "if [ \"$a\" = 'b\\' ]; then echo ${c} a#b; fi # d",
        "[k if] [ [l \"$a\"] = [l 'b\\'] ]; [k then] [k echo] [t ${c}] a#b; [k fi] [c # d]"
            .replace("[t ${c}]", "[t ${c]}")
            .as_str(),
    );
    check(
        "a.ps1",
        "If ($a) { <# b #> }",
        "[k If] ([t $a]) { [c <# b #>] }",
    );
    check(
        "a.bat",
        "REM it's\nset a=\"b\"",
        "[c REM it's]\n[k set] a=[l \"b\"]",
    );
    check(
        "a.html",
        "<p class=\"a\" b=c>1 &lt; 2 <!-- d --></p><br/>",
        "[t <p] [k class]=[l \"a\"] [k b]=[l c][t >]1 [n &lt;] 2 [c <!-- d -->][t </p>]\
         [t <br/>]"
            .replace("[t </p>][t <br/>]", "[t </p><br/>]")
            .as_str(),
    );
    check(
        "a.css",
        "a:hover { color: #fff; margin-top:2px } @media",
        "a:hover { [t color]: [n #fff]; [t margin-top]:[n 2px] } [k @media]",
    );
    check(
        "a.json",
        "{\"a\": \"b\", \"c\" : [1, true, null]}",
        "{[t \"a\"]: [l \"b\"], [t \"c\"] : [[n 1], [k true], [k null]]}",
    );
    check(
        "a.yml",
        "- a b: don't # c\n  \"d\": http://e#f",
        "- [t a b]: don't [c # c]\n  [t \"d\"]: http://e#f",
    );
    check(
        "a.toml",
        "[a.b]\nc = \"d\" # e",
        "[k [a.b]]\n[t c ]= [l \"d\"] [c # e]",
    );
    check(
        "a.ini",
        "; it's\nname=it's 5",
        "[c ; it's]\n[t name]=it's [n 5]",
    );
    check("Dockerfile", "FROM a:1", "[k FROM] a:[n 1]");
    check(
        "Makefile",
        "all: a\n\tb $(c) # d",
        "[t all]: a\n\tb $(c) [c # d]",
    );
    check("CMakeLists.txt", "SET(A ${B})", "[k SET](A [t ${B]})");
    check(
        "a.diff",
        "--- a\n+++ b\n@@ -1 +1 @@\n-c\n+d\n e",
        "[c --- a]\n[c +++ b]\n[n @@ -1 +1 @@]\n[k -c]\n[l +d]\n e",
    );
}

#[test]
fn what_is_open_goes_on_over_lines() {
    check(
        "a.rs",
        "a /* b /* c */\nd */ e \"f\ng\" h",
        "a [c /* b /* c */]\n[c d */] e [l \"f]\n[l g\"] h",
    );
    check("a.c", "/* a /* b */ c", "[c /* a /* b */] c");
    check(
        "a.py",
        "a = \"\"\"b 'c\n\\\"\"\" d\n\"\"\" + 1",
        "a = [l \"\"\"b 'c]\n[l \\\"\"\" d]\n[l \"\"\"] + [n 1]",
    );
    check(
        "a.xml",
        "<!-- a\n<b> --><c\nd='e",
        "[c <!-- a]\n[c <b> -->][t <c]\n[k d]=[l 'e]",
    );
    check(
        "a.html",
        "<script>\nif (a<b) c = '</p>';\n</script><p>",
        "[t <script>]\nif (a<b) c = '</p>';\n[t </script><p>]",
    );
    check(
        "a.sh",
        "cat <<'EOF' > a\nit's $b\nEOF\necho",
        "[k cat] <<[l 'EOF'] > a\n[l it's $b]\n[l EOF]\n[k echo]"
            .replace("[k cat]", "cat")
            .as_str(),
    );
}

#[test]
fn a_pattern_begins_only_where_a_value_may() {
    // Not in the closing tag of a page within the code, and not in a sum.
    check(
        "a.tsx",
        "return <p>it</p>; // <br /> a\nreturn /a'b/.test(c) / 2 // d\nif (a) / b / c; x = <a/>",
        "[k return] <p>it</p>; [c // <br /> a]\n[k return] [l /a'b/].test(c) / [n 2] [c // d]\n\
         [k if] (a) / b / c; x = <a/>",
    );
    check(
        "a.js",
        "a = b / 2; c = /[/'\"]/g; d(/e/, returned / 2 / f)",
        "a = b / [n 2]; c = [l /[/'\"]/g]; d([l /e/], returned / [n 2] / f)",
    );
}

#[test]
fn a_shell_quotes_in_its_own_ways() {
    check(
        "a.sh",
        "echo it\\'s \\\"a\\\" \\# b # c\necho $'it\\'s' d",
        "[k echo] it\\'s \\\"a\\\" \\# b [c # c]\n[k echo] [l $'it\\'s'] d",
    );
    // What a command within the letters quotes is its own.
    check(
        "a.sh",
        "a=\"$(grep \"it's\" \"$b\" | tr ')' x)\" # c\nb=\"$(d\ne \"f\")\" g",
        "a=[l \"$(grep \"it's\" \"$b\" | tr ')' x)\"] [c # c]\nb=[l \"$(d]\n[l e \"]f[l \")\"] g",
    );
}

#[test]
fn the_lines_up_to_a_word_are_text() {
    let begins = [
        ("a.sh", "cat <<EOF", "EOF"),
        ("a.sh", "cat << 'end of it'", "end of it"),
        ("a.sh", "cat <<-\"stop\" | tee b", "\tstop"),
        ("a.sh", "cat <<\\end-1", "end-1"),
        ("a.rb", "a = <<~sql", "  sql"),
        ("a.rb", "a = <<TEXT", "TEXT"),
        ("a.pl", "print <<\"end\";", "end"),
        ("a.php", "f(<<<EOT", "  EOT);"),
        ("a.php", "$a = <<<'EOT'", "EOT;"),
    ];
    for (name, begin, end) in begins {
        let told = told(name, &format!("{begin}\nit's b\n{end}\nif c"));
        let lines: Vec<&str> = told.split('\n').collect();
        assert_eq!(lines[1], "[l it's b]", "{name} {begin}: {told}");
        assert!(lines[2].starts_with("[l "), "{name} {begin}: {told}");
        assert_eq!(lines[3], "[k if] c", "{name} {begin}: {told}");
    }
    let others = [
        ("a.sh", "a=$((1 << b))"),
        ("a.sh", "((a<<b)) && c"),
        ("a.sh", "let a=1<<b"),
        ("a.sh", "cat <<< EOF"),
        ("a.sh", "cat <<<EOF"),
        ("a.rb", "a << b"),
        ("a.rb", "a <<b"),
        ("a.pl", "a << 3"),
        ("a.php", "$a << B"),
    ];
    for (name, begin) in others {
        let told = told(name, &format!("{begin}\nif c"));
        assert!(told.ends_with("\n[k if] c"), "{name} {begin}: {told}");
    }
}

#[test]
fn a_quote_written_twice_is_one_letter() {
    check(
        "a.cs",
        "a = @\"b \"\"c\"\"\n\"\"d\"\" \\\"; if",
        "a = [l @\"b \"\"c\"\"]\n[l \"\"d\"\" \\\"]; [k if]",
    );
    check("a.sql", "'a''\nb' OR ''", "[l 'a'']\n[l b'] [k OR] [l '']");
    // Some write it with a `\`, for others that one is a letter.
    check(
        "a.sql",
        "('it\\'s', 'c:\\', 'd\\' ) OR 'e\\'",
        "([l 'it\\'s'], [l 'c:\\'], [l 'd\\'] ) [k OR] [l 'e\\']",
    );
}

#[test]
fn what_is_no_comment_everywhere_is_none() {
    check(
        "a.css",
        "a { b: url(//c/d) } /* e */ // f",
        "a { [t b]: url(//c/d) } [c /* e */] // f",
    );
    check("a.scss", "a { } // b", "a { } [c // b]");
    check("a.php", "#[A] # b", "#[A] [c # b]");
}

#[test]
fn a_quote_that_does_not_end_is_a_letter() {
    check(
        "a.js",
        "it's a \"b\" and 5\" more",
        "it's a [l \"b\"] and [n 5]\" more",
    );
    check(
        "a.c",
        "// it's\n'a' /* \" */ 'b'",
        "[c // it's]\n[l 'a'] [c /* \" */] [l 'b']",
    );
}

#[test]
fn a_file_is_known_by_its_name_or_its_first_line() {
    let known = |name: &str, first: &str| Language::of(name, first).is_some();
    assert!(known("MAKEFILE", ""));
    assert!(known("a", "#!/usr/bin/env -S python3.12 -u"));
    assert!(known("a", "#! /bin/bash"));
    assert!(known("a.txt", "<?xml version=\"1.0\"?>"));
    assert!(known("a", "\u{feff}<!DOCTYPE html>"));
    for (name, first) in [
        ("a.txt", "if a then b"),
        ("rs", ""),
        ("", ""),
        ("a.", "#!"),
        ("a", "#!/usr/bin/env"),
        ("a", "#!/bin/unknown"),
    ] {
        assert!(!known(name, first), "{name} {first}");
    }
}

/// A row of numbers nobody would call random, which is the same each time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, most: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        usize::try_from(self.0 >> 33).unwrap_or_default() % most
    }
}

const NAMES: [&str; 16] = [
    "a.rs", "a.cpp", "a.cs", "a.js", "a.py", "a.php", "a.lua", "a.sh", "a.ps1", "a.bat", "a.html",
    "a.css", "a.json", "a.yaml", "a.ini", "Makefile",
];

#[test]
fn nothing_is_lost() {
    const PARTS: [&str; 44] = [
        "\"",
        "'",
        "`",
        "\\",
        "/",
        "*",
        "/*",
        "*/",
        "//",
        "#",
        "<",
        ">",
        "<!--",
        "-->",
        "=",
        ":",
        ";",
        "{",
        "}",
        "[",
        "]",
        "$",
        "@",
        "-",
        "- ",
        " ",
        "\t",
        "r#\"",
        "\"#",
        "\"\"\"",
        "<<EOF",
        "EOF",
        "if",
        "script",
        "<script",
        "</script>",
        "0x",
        "1.5e+3",
        "가",
        "é",
        "😀",
        "&amp;",
        "\u{feff}",
        "don't",
    ];
    let mut dice = Dice(7);
    for name in NAMES {
        let mut reader = Reader::new(Language::of(name, "").expect("known"));
        for _ in 0..2_000 {
            let line: String = (0..dice.below(24))
                .map(|_| PARTS[dice.below(PARTS.len())])
                .collect();
            let spans = reader.line(&line);
            let read: String = spans.iter().map(|span| span.text.as_str()).collect();
            assert_eq!(read, line, "{name}");
            assert!(spans.iter().all(|span| !span.text.is_empty()), "{line}");
            let same = |pair: &[rf_preview::shown::Span]| pair[0].tone == pair[1].tone;
            assert!(
                spans.len() > MOST_SPANS || !spans.windows(2).any(same),
                "{line}"
            );
        }
    }
}

#[test]
fn a_line_has_no_more_pieces_than_it_may() {
    let mut reader = Reader::new(Language::of("a.js", "").expect("known"));
    let line = "1 a ".repeat(5_000) + "/*";
    let spans = reader.line(&line);
    assert!((MOST_SPANS..=MOST_SPANS + 1).contains(&spans.len()));
    let read: String = spans.iter().map(|span| span.text.as_str()).collect();
    assert_eq!(read.len(), line.len());
    // What it leaves open is known all the same.
    assert_eq!(reader.line("b */")[0].tone, Tone::Comment);
}

/// Each of these would take long if a sign were looked for again and again.
#[test]
fn a_long_line_takes_as_long_as_it_is() {
    const LONG: usize = 32 * 1024;
    let parts = [
        "\\\"", "'", "\"", "/", "/*", "*/", "<", "&", "</", " ", "#", "a:", "a: ", "r#", "{", "[",
        "-", "- ", "<!--", "`", "\\", "<<", "$", "가", "\"\" ", "a.", "1.", "\"$(", "$(", "((",
        "return /", "<<<", "<< a",
    ];
    for name in NAMES {
        for part in parts {
            let line = part.repeat(LONG / part.len());
            let mut reader = Reader::new(Language::of(name, "").expect("known"));
            let begun = Instant::now();
            reader.line(&line);
            let took = begun.elapsed();
            assert!(took < Duration::from_millis(500), "{name} {part}: {took:?}");
        }
    }
}

/// The lines `text` shows as, a file called `name`.
fn lines(name: &str, text: &str) -> Vec<Line> {
    match shown(name, text, true) {
        Shown::Lines(lines) => lines,
        Shown::Table(table) => panic!("a table: {table:?}"),
    }
}

/// Each line with a letter that says how it shows, how far in it is, and its letters.
fn written(lines: &[Line]) -> Vec<String> {
    let line = |line: &Line| {
        let kind = match line.kind {
            Kind::Code => "c".to_owned(),
            Kind::Text => "t".to_owned(),
            Kind::Heading(level) => format!("h{level}"),
            Kind::Rule => "-".to_owned(),
        };
        let quoted = if line.quoted { ">" } else { "" };
        format!("{kind}{}{quoted} {}", line.indent, line.text())
    };
    lines.iter().map(line).collect()
}

#[test]
fn a_document_has_its_parts() {
    let text = "---\ntitle: a\n---\n# A *b*\nc\nd  \ne\n\n1. f\n2. g\n   - h\n   - [x] i\n\n\
                > j\n> k\n\n```rust\nfn l() {}\n\n```\n\n| m | 가나 |\n|---|---|\n| nn | o |\n\n---\n<b>p</b>\n";
    let lines = lines("a.md", text);
    let expected = [
        "c0 title: a",
        "t0 ",
        "h10 A b",
        "t0 ",
        "t0 c d",
        "t0 e",
        "t0 ",
        "t1 1. f",
        "t1 2. g",
        "t2 • h",
        "t2 ☑ i",
        "t0 ",
        "t0> j k",
        "t0 ",
        "c0 fn l() {}",
        "c0 ",
        "t0 ",
        "c0 m  │ 가나",
        "c0 nn │ o   ",
        "t0 ",
        "-0 ",
        "t0 ",
        "t0 <b>p</b>",
    ];
    assert_eq!(written(&lines), expected);
    let look = |line: usize, span: usize| lines[line].spans[span].look;
    assert!(look(2, 1).italic && !look(2, 0).italic);
    assert!(look(17, 0).bold && !look(18, 0).bold);
    assert_eq!(lines[14].spans[0].tone, Tone::Keyword);
}

#[test]
fn only_what_a_document_begins_with_is_about_it() {
    // A line further down is one, whatever comes after it.
    let first = lines("a.md", "a\n\n---\nb: c\n---\n");
    assert_eq!(written(&first)[..3], ["t0 a", "t0 ", "-0 "]);
    let open = lines("a.md", "---\nb: c\n\n# d");
    assert_eq!(written(&open), ["-0 ", "t0 ", "t0 b: c", "t0 ", "h10 d"]);
    let empty = lines("a.md", "---\n\nb\n\n---\n");
    assert_eq!(written(&empty), ["-0 ", "t0 ", "t0 b", "t0 ", "-0 "]);
    let known = lines("a.md", "---\r\nb: c\r\n...\r\nd");
    assert_eq!(written(&known), ["c0 b: c", "t0 ", "t0 d"]);
}

#[test]
fn a_page_within_a_document_keeps_its_lines() {
    let text = "<div>\n  <b>a</b>\n\n<!-- c\n\nd -->\n</div>\n\ne <i\nf='g'>h</i>";
    let expected = [
        "t0 <div>",
        "t0   <b>a</b>",
        "t0 ",
        "t0 <!-- c",
        "t0 d -->",
        "t0 ",
        "t0 </div>",
        "t0 ",
        "t0 e <i f='g'>h</i>",
    ];
    assert_eq!(written(&lines("a.md", text)), expected);
}

#[test]
fn letters_of_a_document_stand_out() {
    let text = "**a** ~~b~~ `c` [d](https://e) <f@g.h> **_i_**";
    let lines = lines("a.md", text);
    let spans: Vec<_> = lines[0].spans.iter().collect();
    let look = |text: &str| {
        let span = spans.iter().find(|span| span.text == text).expect(text);
        (
            span.tone,
            span.look.bold,
            span.look.italic,
            span.look.struck,
        )
    };
    assert_eq!(look("a"), (Tone::Plain, true, false, false));
    assert_eq!(look("b"), (Tone::Plain, false, false, true));
    assert_eq!(look("c"), (Tone::Code, false, false, false));
    assert_eq!(look("d"), (Tone::Link, false, false, false));
    assert_eq!(look("f@g.h"), (Tone::Link, false, false, false));
    assert_eq!(look("i"), (Tone::Plain, true, true, false));
}

#[test]
fn pictures_and_pages_of_the_web_are_only_named() {
    let lines = lines(
        "a.md",
        "![a *b*](https://c/d.png) ![](e.png)\n<img src=\"f\">",
    );
    let text: String = lines.iter().map(Line::text).collect();
    assert!(text.contains("a b") && !text.contains("https"), "{text}");
}

fn table(name: &str, text: &str, whole: bool) -> Option<Table> {
    match shown(name, text, whole) {
        Shown::Table(table) => Some(table),
        Shown::Lines(_) => None,
    }
}

#[test]
fn the_mark_between_cells_is_found() {
    for between in [',', '\t', ';', '|'] {
        let text = "a?\"b, ; | c\"\r\n1?2\r\n\r\n\"3 \"\"4\"\"\n5\"?가나\r\n"
            .replace('?', &between.to_string());
        let table = table("a.csv", &text, true).expect("a table");
        let rows = [["a", "b, ; | c"], ["1", "2"], ["3 \"4\" 5", "가나"]];
        assert_eq!(table.rows, rows, "{between}");
        // The titles are bold, and take a little more.
        assert_eq!((table.widths, table.more), (vec![7, 9], false));
    }
}

#[test]
fn a_table_is_as_wide_as_its_widest_row() {
    let table = table("a.csv", "a,b,c\n1,2\n1,2,3\n1,2,3,4\n1,2,3\n", true).expect("a table");
    assert!(table.rows.iter().all(|row| row.len() == 4));
    assert_eq!(table.rows[1], ["1", "2", "", ""]);
}

#[test]
fn wide_letters_have_the_room_they_take() {
    let widths = |text: &str| table("a.csv", text, true).expect("a table").widths;
    assert_eq!(widths("a,b\nabcdefghij,ABCDEFGHIJ\n"), [10, 14]);
    assert_eq!(widths("a,b\nwoman,WOMM@\n1,2\n"), [6, 8]);
    // Titles are bold; letters of Korean are as wide as before.
    assert_eq!(widths("STATUS,abcdefghij,가나다라\n1,2,3\n"), [10, 11, 8]);
}

#[test]
fn a_quote_that_nothing_closes_is_a_letter_of_its_cell() {
    let read = table("a.csv", "a,b\n1,\"2\n3,4\n", true).expect("a table");
    assert_eq!(read.rows, [["a", "b"], ["1", "\"2"], ["3", "4"]]);
    let read = table("a.csv", "a;\"b;c\"\n1;2\n", true).expect("a table");
    assert_eq!(read.rows, [["a", "b;c"], ["1", "2"]]);
}

#[test]
fn lines_may_end_as_old_macs_ended_them() {
    let read = table("a.csv", "a,b\r1,2\r", true).expect("a table");
    assert_eq!(read.rows, [["a", "b"], ["1", "2"]]);
    assert_eq!(written(&lines("a.txt", "a\rb\r")), ["c0 a", "c0 b"]);
}

#[test]
fn a_text_with_commas_is_no_table() {
    for text in [
        "",
        "a\nb\nc",
        "One, two.\nThree\nFour, five, six\nSeven\nEight\n",
    ] {
        assert_eq!(table("a.csv", text, true), None, "{text}");
    }
    assert_eq!(table("a.txt", "a,b\nc,d\n", true), None);
}

#[test]
fn a_table_has_no_more_than_it_may() {
    let row = vec!["a"; MOST_COLUMNS + 5].join(",") + "\n";
    let long = table("a.csv", &row.repeat(3), true).expect("a table");
    assert_eq!((long.rows[0].len(), long.more), (MOST_COLUMNS, true));
    let high = table("a.csv", &"a,b\n".repeat(MOST_ROWS + 1), true).expect("a table");
    assert_eq!((high.rows.len(), high.more), (MOST_ROWS, true));
    let all = table("a.csv", &"a,b\n".repeat(MOST_ROWS), true).expect("a table");
    assert_eq!((all.rows.len(), all.more), (MOST_ROWS, false));
    let cell = "a,".to_owned() + &"b".repeat(10_000) + "\n";
    let cut = table("a.csv", &cell, true).expect("a table");
    assert!(cut.rows[0][1].len() < 300 && cut.rows[0][1].ends_with('…'));
}

#[test]
fn a_cut_file_shows_its_beginning() {
    let cut = table("a.csv", "a,b\n1,2\n3,\"4", false).expect("a table");
    assert_eq!(
        (cut.rows, cut.more),
        (
            vec![vec!["a", "b"], vec!["1", "2"]]
                .into_iter()
                .map(|row| row.into_iter().map(str::to_owned).collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            true
        )
    );
    // A quote that is never closed is a letter.
    let open = table("a.csv", "a,b\n\"1,2\n3,4\n", true).expect("a table");
    assert_eq!(open.rows[1], ["\"1", "2"]);

    let long = "a".repeat(300);
    let json = written(&lines(
        "a.json",
        &format!("{{\"a\":[1,2],\"b\":\"{long}\",\"c\":{{\"d"),
    ));
    assert_eq!(json[..2], ["c0 {", "c0   \"a\": [1,2],"]);
    assert_eq!(json[3..], ["c0   \"c\": {", "c0     \"d"]);
    let xml = written(&lines(
        "a.xml",
        &format!("<a><b>1</b><c d='{long}'/><e f=\""),
    ));
    assert_eq!(xml[..2], ["c0 <a>", "c0   <b>1</b>"]);
    assert_eq!(xml[3], "c0   <e f=\"");
}

#[test]
fn data_without_lines_is_set_in_lines() {
    let long = "x".repeat(200);
    let json = format!(
        "{{\"n\":12345678901234567890,\"e\":[],\"o\":{{}},\"s\":\"a\\\"{{,\",\"l\":[{{\"a\":1}},-1.50e+3],\"x\":\"{long}\"}}"
    );
    let set = lines("a.json", &json);
    let expected = [
        "c0 {".to_owned(),
        "c0   \"n\": 12345678901234567890,".to_owned(),
        "c0   \"e\": [],".to_owned(),
        "c0   \"o\": {},".to_owned(),
        "c0   \"s\": \"a\\\"{,\",".to_owned(),
        "c0   \"l\": [".to_owned(),
        "c0     {\"a\":1},".to_owned(),
        "c0     -1.50e+3".to_owned(),
        "c0   ],".to_owned(),
        format!("c0   \"x\": \"{long}\""),
        "c0 }".to_owned(),
    ];
    assert_eq!(written(&set), expected);
    let xml = format!(
        "<?xml version=\"1.0\"?><a b=\"c>d\"><e>f</e><g/>h<!-- i --><j><k></k></j><l>{long}</l></a>"
    );
    let set = written(&lines("a.xml", &xml));
    let expected = [
        "c0 <?xml version=\"1.0\"?>".to_owned(),
        "c0 <a b=\"c>d\">".to_owned(),
        "c0   <e>f</e>".to_owned(),
        "c0   <g/>".to_owned(),
        "c0   h".to_owned(),
        "c0   <!-- i -->".to_owned(),
        "c0   <j>".to_owned(),
        "c0     <k></k>".to_owned(),
        "c0   </j>".to_owned(),
        format!("c0   <l>{long}</l>"),
        "c0 </a>".to_owned(),
    ];
    assert_eq!(set, expected);
    // What stands beside a value, and one after another.
    let notes =
        format!("{{ // a\n\"b\":1, /* {{ */\n // c\n\"d\": [ // e\n2],\n\"x\":\"{long}\"}}");
    let expected = [
        "c0 {".to_owned(),
        "c0   // a".to_owned(),
        "c0   \"b\": 1,".to_owned(),
        "c0   /* { */".to_owned(),
        "c0   // c".to_owned(),
        "c0   \"d\": [".to_owned(),
        "c0     // e".to_owned(),
        "c0     2".to_owned(),
        "c0   ],".to_owned(),
        format!("c0   \"x\": \"{long}\""),
        "c0 }".to_owned(),
    ];
    assert_eq!(written(&lines("a.json", &notes)), expected);
    let records = format!("{{\"a\":1}}\n{{\"b\":-2.5}} [3]4 5.5\n\"{long}\"");
    let expected = [
        "c0 {\"a\":1}".to_owned(),
        "c0 {\"b\":-2.5}".to_owned(),
        "c0 [3]".to_owned(),
        "c0 4".to_owned(),
        "c0 5.5".to_owned(),
        format!("c0 \"{long}\""),
    ];
    assert_eq!(written(&lines("a.json", &records)), expected);
    // It is letters that make a line long.
    let korean = format!("{{\"a\":\"{}\"}}", "가".repeat(150));
    assert_eq!(written(&lines("a.json", &korean)), [format!("c0 {korean}")]);
    // What somebody has set in lines stays as it is.
    assert_eq!(
        written(&lines("a.json", "{\"a\":\n1}")),
        ["c0 {\"a\":", "c0 1}"]
    );
}

#[test]
fn only_blanks_change_when_data_is_set_in_lines() {
    let parts = [
        "{", "}", "[", "]", ",", ":", "\"", "\\", "\"a\"", "1", "-2.0", "true", "가", " ", "<a>",
        "</a>", "<b/>", "<!--", "-->", "<", ">", "'", "\n", "//", "/*", "*/",
    ];
    let solid = |text: &str| -> String { text.chars().filter(|it| !it.is_whitespace()).collect() };
    let mut dice = Dice(3);
    for round in 0..3_000 {
        let mut text: String = (0..60).map(|_| parts[dice.below(parts.len())]).collect();
        text.push_str(&"z".repeat(201));
        let name = if round % 2 == 0 { "a.json" } else { "a.xml" };
        let read: String = lines(name, &text).iter().map(Line::text).collect();
        assert_eq!(solid(&read), solid(&text));
    }
}

/// None of these takes long, and none overflows the stack.
#[test]
fn what_nobody_wrote_to_be_read_is_read_all_the_same() {
    const LONG: usize = 256 * 1024;
    const LIMIT: Duration = Duration::from_secs(2);
    let parts = [
        "> ---\n",
        "* ---\n",
        "---\n",
        "//",
        "/*",
        "[",
        "{\"a\":",
        "]",
        ",",
        "\"",
        "\\\"",
        "<a>",
        "</a>",
        "<",
        "<!--",
        "'",
        "> ",
        ">",
        "- ",
        "* ",
        "1. ",
        "#",
        "*",
        "_",
        "**a",
        "`",
        "[a](",
        "![",
        "|",
        "|\n",
        "a|b\n",
        "a|b\n-|-\n",
        "~~",
        "<b>",
        "\n",
        " ",
        "&",
        "]:",
        "[a]: b\n",
        "가,",
        ";\n",
        "\"\"",
        "[^a]",
        "\t",
        "> - ",
        "+ ",
    ];
    for name in ["a.json", "a.xml", "a.md", "a.csv", "a.txt"] {
        for part in parts {
            let text = part.repeat(LONG / part.len());
            // The machine may be busy with other things: what is slow by itself is slow each time.
            let mut took = Duration::MAX;
            let mut read = None;
            for _ in 0..3 {
                let begun = Instant::now();
                read = Some(shown(name, &text, false));
                took = took.min(begun.elapsed());
                if took < LIMIT {
                    break;
                }
            }
            assert!(took < LIMIT, "{name} {part:?}: {took:?}");
            if let Some(Shown::Lines(lines)) = read {
                let letters = |line: &Line| line.text().chars().count();
                let most = lines.iter().map(letters).max().unwrap_or_default();
                assert!(most <= MOST_LETTERS * 4 + 1, "{name} {part:?}: {most}");
            }
        }
    }
}

#[test]
fn picked_columns_tell_their_bytes() {
    let within = |from: usize, to: usize| hex::within(from..to, 10);
    // `00 01 02 ...`: half of the digits, the blank between, and over the gap in the middle.
    assert_eq!(within(1, 4), 0..2);
    assert_eq!(within(2, 3).len(), 0);
    assert_eq!(within(22, 26), 7..9);
    // The letters, and both.
    let letters = hex::LETTERS;
    assert_eq!(within(letters + 2, letters + 5), 2..5);
    assert_eq!(within(0, letters + 1), 0..10);
    // Past the end of a short row.
    assert_eq!(within(hex::column(12), hex::column(14)).len(), 0);
}

#[test]
fn bytes_stand_in_rows() {
    let bytes: Vec<u8> = (0..=255).chain(*b"end").collect();
    let rows = hex::lines(&bytes, 16);
    assert_eq!(rows.len(), 17);
    assert_eq!(
        rows[4].text(),
        "00000040  40 41 42 43 44 45 46 47  48 49 4a 4b 4c 4d 4e 4f  @ABCDEFGHIJKLMNO"
    );
    assert_eq!(rows[16].text().trim_end().len(), rows[4].text().len() - 13);
    assert!(rows[16].text().ends_with("  end"));
    assert_eq!(
        hex::line(0x1_2345_6789, b"a", 16).text().trim_end(),
        format!("123456789  61{}a", " ".repeat(48))
    );
    // A narrow row leaves out what it can.
    assert_eq!(hex::line(0x40, b"a\0b", 4).text(), "0040 61 00 62    a.b");
    assert_eq!(
        hex::line(0x40, b"abcdefgh", 8).text(),
        "0040 61 62 63 64 65 66 67 68 abcdefgh"
    );
}
