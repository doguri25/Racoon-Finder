//! The languages whose words are told apart: one row of a table for each.

use super::Tone;

/// How the letters between two quotes are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Quote {
    pub open: &'static str,
    pub close: &'static str,
    pub escapes: Escapes,
    /// They go on over the end of a line.
    pub lines: bool,
}

/// How the letter that ends them is written within letters between quotes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Escapes {
    /// Not at all.
    No,
    /// `\` takes the letter after it with it.
    Slash,
    /// Twice.
    Twice,
    /// Twice by the rules, but many write `\'`: it is meant so where the letters go on after it.
    Either,
}

/// How a language writes lines of text that go on up to a word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Here {
    No,
    /// `<<WORD`, `<<- 'any word'`.
    Shell,
    /// `<<WORD`, `<<~word`; with a blank after the `<<` it is another sign.
    Script,
    /// `<<<WORD`; the word that ends them may have code after it.
    Php,
}

/// Where the mark of a comment that ends with its line counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Anywhere,
    /// After a blank, or first of all: `$#` and `a#b` are none.
    Apart,
    /// Before anything else of the line.
    First,
}

/// What only some languages do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Habit {
    /// Comments may be in comments.
    Nested,
    /// Small and large letters are the same.
    Caseless,
    /// `'` is also what a lifetime begins with, and `r#"` letters without escapes.
    Lifetimes,
    /// `/` also begins a pattern.
    Patterns,
}

/// Where a language has keys: names that something is given to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Keys {
    No,
    /// First in a line, up to one of these signs.
    First(&'static [char]),
    /// Before any `:`.
    Colon,
}

/// What a text is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// Words, numbers, quotes and comments.
    Words,
    /// Text with tags in it.
    Tags,
    /// Lines that came and went.
    Changes,
}

/// A language whose words are told apart.
#[derive(Debug)]
pub struct Language {
    /// How its files are named: whole names, and what follows the last dot.
    names: &'static [&'static str],
    endings: &'static [&'static str],
    /// The programs that run it, as `#!` names them.
    runs: &'static [&'static str],
    pub(super) way: Way,
    /// The marks of a comment that ends with its line, and where they count.
    pub(super) comments: &'static [&'static str],
    pub(super) place: Place,
    /// What a comment is between.
    pub(super) block: Option<(&'static str, &'static str)>,
    pub(super) quotes: &'static [Quote],
    /// The words of the language, with blanks between.
    pub(super) words: &'static str,
    /// What the signs mean that begin a word, as `$` and `@` do.
    pub(super) signs: &'static [(char, Tone)],
    pub(super) keys: Keys,
    pub(super) here: Here,
    habits: &'static [Habit],
}

const NONE: Language = Language {
    names: &[],
    endings: &[],
    runs: &[],
    way: Way::Words,
    comments: &[],
    place: Place::Anywhere,
    block: None,
    quotes: &[],
    words: "",
    signs: &[],
    keys: Keys::No,
    here: Here::No,
    habits: &[],
};

/// With `//` and `/* */`, and letters between `"` and between `'`.
const BRACES: Language = Language {
    comments: &["//"],
    block: Some(("/*", "*/")),
    quotes: &[DOUBLE, SINGLE],
    ..NONE
};

/// With `#`, and letters between `"` and between `'`.
const SCRIPT: Language = Language {
    comments: &["#"],
    place: Place::Apart,
    quotes: &[DOUBLE, SINGLE],
    ..NONE
};

const DOUBLE: Quote = quote("\"", "\"", true, false);
const SINGLE: Quote = quote("'", "'", true, false);
const DOUBLE_LONG: Quote = quote("\"", "\"", true, true);
/// Whose `\` is a letter like any other.
const DOUBLE_RAW: Quote = quote("\"", "\"", false, true);
const SINGLE_RAW: Quote = quote("'", "'", false, true);
const THREE_DOUBLE: Quote = quote("\"\"\"", "\"\"\"", true, true);
const THREE_SINGLE: Quote = quote("'''", "'''", true, true);
const BACK: Quote = quote("`", "`", true, true);
const BACK_RAW: Quote = quote("`", "`", false, true);

const SINGLE_TWICE: Quote = twice("'", "'", Escapes::Twice);
const DOUBLE_TWICE: Quote = twice("\"", "\"", Escapes::Twice);

const fn quote(open: &'static str, close: &'static str, slash: bool, lines: bool) -> Quote {
    Quote {
        open,
        close,
        escapes: if slash { Escapes::Slash } else { Escapes::No },
        lines,
    }
}

const fn twice(open: &'static str, close: &'static str, escapes: Escapes) -> Quote {
    Quote {
        open,
        close,
        escapes,
        lines: true,
    }
}

const DOLLAR: &[(char, Tone)] = &[('$', Tone::Tag)];
const AT: &[(char, Tone)] = &[('@', Tone::Tag)];
const HASH: &[(char, Tone)] = &[('#', Tone::Keyword)];
const SHEET: &[(char, Tone)] = &[('@', Tone::Keyword), ('$', Tone::Tag), ('#', Tone::Number)];

impl Language {
    pub(super) fn has(&self, habit: Habit) -> bool {
        self.habits.contains(&habit)
    }

    /// The language of a file called `name` whose first line is `first`.
    pub fn of(name: &str, first: &str) -> Option<&'static Language> {
        let name = name.to_lowercase();
        let ending = name.rsplit_once('.').map(|(_, ending)| ending);
        let named = |it: &&Language| it.names.contains(&name.as_str());
        let ends = |it: &&Language| ending.is_some_and(|ending| it.endings.contains(&ending));
        let told = LANGUAGES.iter().find(named);
        told.or_else(|| LANGUAGES.iter().find(ends))
            .or_else(|| Language::told(first))
    }

    /// The language a document calls `name`, as by one of its endings or by its own name.
    pub(super) fn called(name: &str) -> Option<&'static Language> {
        let name = name.to_lowercase();
        let ending = match name.as_str() {
            "rust" => "rs",
            "c++" | "objc" => "cpp",
            "c#" | "csharp" => "cs",
            "kotlin" => "kt",
            "golang" => "go",
            "javascript" | "typescript" => "js",
            "python" => "py",
            "ruby" => "rb",
            "perl" => "pl",
            "shell" | "console" => "sh",
            "powershell" => "ps1",
            "batch" => "bat",
            "make" | "makefile" => "mk",
            other => other,
        };
        let ends = |it: &&Language| it.endings.contains(&ending);
        LANGUAGES.iter().find(ends).filter(|_| !ending.is_empty())
    }

    /// The language the first line of a file tells.
    fn told(first: &str) -> Option<&'static Language> {
        let first = first.trim_start_matches('\u{feff}').trim();
        let Some(line) = first.strip_prefix("#!") else {
            let start: String = first.chars().take(14).collect::<String>().to_lowercase();
            let tags = ["<?xml", "<!doctype html", "<html"];
            let tagged = tags.iter().any(|tag| start.starts_with(tag));
            let is = |it: &&Language| it.endings.contains(&"html");
            return LANGUAGES.iter().find(is).filter(|_| tagged);
        };
        let mut words = line.split_whitespace();
        let program = |word: &str| {
            let word = word.rsplit('/').next().unwrap_or(word);
            let version = |c: char| c.is_ascii_digit() || c == '.';
            word.trim_end_matches(version).to_owned()
        };
        let mut run = program(words.next()?);
        if run == "env" {
            // `env -S node --flag`
            run = program(words.find(|word| !word.starts_with('-'))?);
        }
        let runs = |it: &&Language| it.runs.contains(&run.as_str());
        LANGUAGES.iter().find(runs)
    }
}

pub(super) static LANGUAGES: &[Language] = &[
    Language {
        endings: &["rs"],
        quotes: &[DOUBLE_LONG],
        habits: &[Habit::Nested, Habit::Lifetimes],
        words: "as async await break const continue crate dyn else enum extern false fn for if impl \
                in let loop match mod move mut pub ref return self Self static struct super trait \
                true type union unsafe use where while",
        ..BRACES
    },
    Language {
        endings: &[
            "c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx", "ino", "m", "mm",
        ],
        signs: HASH,
        words: "alignas alignof auto bool break case catch char class co_await co_return co_yield \
                concept const consteval constexpr constinit continue decltype default delete do \
                double dynamic_cast else enum explicit export extern false final float for friend \
                goto if inline int long mutable namespace new noexcept nullptr operator override \
                private protected public register reinterpret_cast requires restrict return short \
                signed sizeof static static_assert static_cast struct switch template this \
                thread_local throw true try typedef typeid typename union unsigned using virtual \
                void volatile wchar_t while NULL",
        ..BRACES
    },
    Language {
        endings: &["cs"],
        signs: HASH,
        quotes: &[
            THREE_DOUBLE,
            twice("@\"", "\"", Escapes::Twice),
            twice("$@\"", "\"", Escapes::Twice),
            DOUBLE,
            SINGLE,
        ],
        words: "abstract as async await base bool break byte case catch char checked class const \
                continue decimal default delegate do double else enum event explicit extern false \
                finally fixed float for foreach get goto if implicit in init int interface \
                internal is lock long namespace new null object operator out override params \
                partial private protected public readonly record ref required return sbyte sealed \
                set short sizeof static string struct switch this throw true try typeof uint \
                ulong unchecked unsafe ushort using var virtual void volatile when where while \
                with yield",
        ..BRACES
    },
    Language {
        endings: &["java"],
        signs: AT,
        quotes: &[THREE_DOUBLE, DOUBLE, SINGLE],
        words: "abstract assert boolean break byte case catch char class const continue default do \
                double else enum extends false final finally float for goto if implements import \
                instanceof int interface long native new null package permits private \
                protected public record return sealed short static strictfp super switch \
                synchronized this throw throws transient true try var void volatile while yield",
        ..BRACES
    },
    Language {
        endings: &["kt", "kts"],
        signs: AT,
        quotes: &[THREE_DOUBLE, DOUBLE, SINGLE],
        habits: &[Habit::Nested],
        words: "abstract actual annotation as break by catch class companion const constructor \
                continue crossinline data do else enum expect external false final finally for fun \
                get if import in infix init inline inner interface internal is it lateinit noinline \
                null object open operator out override package private protected public reified \
                return sealed set super suspend tailrec this throw true try typealias val var \
                vararg when where while",
        ..BRACES
    },
    Language {
        endings: &["groovy", "gradle"],
        names: &["jenkinsfile"],
        signs: AT,
        quotes: &[THREE_DOUBLE, THREE_SINGLE, DOUBLE, SINGLE],
        words: "abstract as assert boolean break case catch class const continue def default do \
                double else enum extends false final finally float for goto if implements import in \
                instanceof int interface long new null package private protected public return \
                static super switch this throw throws trait true try var void while",
        ..BRACES
    },
    Language {
        endings: &["scala", "sc"],
        signs: AT,
        quotes: &[THREE_DOUBLE, DOUBLE, SINGLE],
        habits: &[Habit::Nested],
        words: "abstract case catch class def do else enum export extends extension false final \
                finally for given if implicit import inline lazy match new null object open \
                override package private protected return sealed super then this throw trait true \
                try type using val var while with yield",
        ..BRACES
    },
    Language {
        endings: &["swift"],
        signs: &[('@', Tone::Tag), ('#', Tone::Keyword)],
        quotes: &[THREE_DOUBLE, DOUBLE],
        habits: &[Habit::Nested],
        words: "actor any as associatedtype async await break case catch class continue convenience \
                default defer deinit do else enum extension fallthrough false fileprivate final for \
                func get guard if import in indirect init inout internal is lazy let mutating nil \
                nonisolated open operator override private protocol public repeat required rethrows \
                return self Self set some static struct subscript super switch throw throws true \
                try typealias unowned var weak where while",
        ..BRACES
    },
    Language {
        endings: &["go"],
        quotes: &[DOUBLE, SINGLE, BACK_RAW],
        words: "any bool break byte case chan complex64 complex128 const continue default defer \
                else error fallthrough false float32 float64 for func go goto if import int int8 \
                int16 int32 int64 interface iota map nil package range return rune select string \
                struct switch true type uint uint8 uint16 uint32 uint64 uintptr var",
        ..BRACES
    },
    Language {
        endings: &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"],
        runs: &["node", "deno", "bun"],
        signs: AT,
        quotes: &[DOUBLE, SINGLE, BACK],
        habits: &[Habit::Patterns],
        words: "abstract any as async await boolean break case catch class const constructor \
                continue debugger declare default delete do else enum export extends false finally \
                for from function get if implements import in infer instanceof interface is keyof \
                let namespace never new null number object of private protected public readonly \
                return satisfies set static string super switch symbol this throw true try type \
                typeof undefined unknown var void while with yield",
        ..BRACES
    },
    Language {
        endings: &["dart"],
        signs: AT,
        quotes: &[THREE_DOUBLE, THREE_SINGLE, DOUBLE, SINGLE],
        habits: &[Habit::Nested],
        words: "abstract as assert async await base bool break case catch class const continue \
                covariant default deferred do double dynamic else enum export extends extension \
                external factory false final finally for Function get if implements import in int \
                interface is late library mixin new null num on operator part required rethrow \
                return sealed set show static String super switch sync this throw true try typedef \
                var void when while with yield",
        ..BRACES
    },
    Language {
        endings: &["php"],
        runs: &["php"],
        comments: &["//", "#"],
        signs: DOLLAR,
        here: Here::Php,
        habits: &[Habit::Caseless],
        words: "abstract and array as bool break callable case catch class clone const continue \
                declare default do echo else elseif empty enum extends false final finally float fn \
                for foreach function global goto if implements include include_once instanceof \
                insteadof int interface isset list match mixed namespace new null object or print \
                private protected public readonly require require_once return self static string \
                switch throw trait true try unset use var void while xor yield",
        ..BRACES
    },
    Language {
        endings: &["py", "pyw", "pyi"],
        runs: &["python"],
        comments: &["#"],
        signs: AT,
        quotes: &[THREE_DOUBLE, THREE_SINGLE, DOUBLE, SINGLE],
        words: "and as assert async await break case class continue def del elif else except False \
                finally for from global if import in is lambda match None nonlocal not or pass \
                raise return self True try type while with yield",
        ..NONE
    },
    Language {
        endings: &["rb", "rake", "gemspec"],
        names: &["gemfile", "rakefile", "podfile", "fastfile"],
        runs: &["ruby"],
        signs: AT,
        here: Here::Script,
        words: "alias and begin break case class def defined do else elsif end ensure extend false \
                for if in include module next nil not or private protected public raise redo \
                require require_relative rescue retry return self super then true undef unless \
                until when while yield",
        ..SCRIPT
    },
    Language {
        endings: &["pl", "pm"],
        runs: &["perl"],
        signs: &[('$', Tone::Tag), ('@', Tone::Tag), ('%', Tone::Tag)],
        here: Here::Script,
        words: "and bless die do else elsif eq for foreach ge given gt if last le local lt my ne \
                next no not or our package print redo require return sub undef unless until use \
                warn when while xor",
        ..SCRIPT
    },
    Language {
        endings: &["lua"],
        runs: &["lua", "luajit"],
        comments: &["--"],
        block: Some(("--[[", "]]")),
        quotes: &[DOUBLE, SINGLE, quote("[[", "]]", false, true)],
        words: "and break do else elseif end false for function goto if in local nil not or repeat \
                return then true until while",
        ..NONE
    },
    Language {
        endings: &["r"],
        runs: &["rscript", "Rscript"],
        comments: &["#"],
        words: "break else FALSE for function if in Inf library NA NaN next NULL repeat require \
                return TRUE while",
        ..SCRIPT
    },
    Language {
        endings: &["sql"],
        comments: &["--"],
        block: Some(("/*", "*/")),
        quotes: &[twice("'", "'", Escapes::Either), DOUBLE_TWICE],
        habits: &[Habit::Caseless],
        words: "add all alter and any as asc begin between bigint boolean by cascade case cast char \
                check column commit constraint create cross current_timestamp database date decimal \
                declare default delete desc distinct drop else end except exec execute exists false \
                float for foreign from full function grant group having if in index inner insert \
                int integer intersect into is join key left like limit not null numeric offset on \
                or order outer over partition primary procedure references replace returning \
                returns revoke right rollback row rows select set table text then timestamp to \
                transaction trigger true union unique update using values varchar view when where \
                while with",
        ..NONE
    },
    Language {
        endings: &["sh", "bash", "zsh", "ksh", "fish", "command"],
        names: &[
            ".bashrc",
            ".bash_profile",
            ".profile",
            ".zshrc",
            ".zprofile",
            "pkgbuild",
        ],
        runs: &["sh", "bash", "zsh", "dash", "ksh", "fish", "ash"],
        signs: DOLLAR,
        quotes: &[quote("$'", "'", true, true), DOUBLE_LONG, SINGLE_RAW],
        here: Here::Shell,
        words: "alias break case cd continue do done echo elif else end esac eval exec exit export \
                false fi for function if in local printf read readonly return set shift source \
                test then trap true unset until while",
        ..SCRIPT
    },
    Language {
        endings: &["ps1", "psm1", "psd1"],
        runs: &["pwsh"],
        comments: &["#"],
        place: Place::Apart,
        block: Some(("<#", "#>")),
        signs: DOLLAR,
        quotes: &[
            quote("@\"", "\"@", false, true),
            quote("@'", "'@", false, true),
            DOUBLE_TWICE,
            SINGLE_TWICE,
        ],
        habits: &[Habit::Caseless],
        words: "begin break catch class continue data do dynamicparam else elseif end enum exit \
                filter finally for foreach from function hidden if in param process return static \
                switch throw trap try until using while",
        ..NONE
    },
    Language {
        endings: &["bat", "cmd"],
        comments: &["::", "rem ", "@rem "],
        place: Place::First,
        quotes: &[quote("\"", "\"", false, false)],
        habits: &[Habit::Caseless],
        words: "call cd choice copy del do echo else endlocal equ errorlevel exist exit for geq goto \
                gtr if in leq lss md mkdir move neq not nul off on pause popd pushd rd ren rmdir \
                set setlocal shift start title type",
        ..NONE
    },
    Language {
        endings: &[
            "html", "htm", "xhtml", "xml", "xsd", "xsl", "xslt", "svg", "plist", "vue", "svelte",
            "csproj", "vcxproj", "props", "targets", "xaml", "resx", "config", "rss", "atom",
        ],
        way: Way::Tags,
        block: Some(("<!--", "-->")),
        quotes: &[DOUBLE_RAW, SINGLE_RAW],
        ..NONE
    },
    Language {
        endings: &["css"],
        comments: &[],
        signs: SHEET,
        keys: Keys::Colon,
        ..BRACES
    },
    Language {
        endings: &["scss", "less"],
        signs: SHEET,
        keys: Keys::Colon,
        ..BRACES
    },
    Language {
        endings: &["json", "jsonc", "json5", "webmanifest", "geojson", "ipynb"],
        names: &[".prettierrc", ".babelrc", ".eslintrc"],
        keys: Keys::Colon,
        words: "true false null",
        ..BRACES
    },
    Language {
        endings: &["yaml", "yml"],
        keys: Keys::First(&[':']),
        words: "true false null yes no on off",
        ..SCRIPT
    },
    Language {
        endings: &["toml"],
        names: &["cargo.lock", "poetry.lock"],
        comments: &["#"],
        keys: Keys::First(&['=']),
        quotes: &[THREE_DOUBLE, THREE_SINGLE, DOUBLE, SINGLE],
        words: "true false inf nan",
        ..NONE
    },
    Language {
        endings: &[
            "ini",
            "cfg",
            "conf",
            "properties",
            "env",
            "desktop",
            "reg",
            "inf",
        ],
        names: &[".env", ".gitconfig", ".editorconfig", ".npmrc"],
        comments: &[";", "#"],
        place: Place::First,
        keys: Keys::First(&['=', ':']),
        habits: &[Habit::Caseless],
        words: "true false yes no on off",
        ..NONE
    },
    Language {
        endings: &["dockerfile"],
        names: &["dockerfile", "containerfile"],
        signs: DOLLAR,
        words: "ADD ARG AS CMD COPY ENTRYPOINT ENV EXPOSE FROM HEALTHCHECK LABEL MAINTAINER ONBUILD \
                RUN SHELL STOPSIGNAL USER VOLUME WORKDIR",
        ..SCRIPT
    },
    Language {
        endings: &["mk", "mak"],
        names: &["makefile", "gnumakefile"],
        runs: &["make"],
        signs: DOLLAR,
        keys: Keys::First(&['=', ':']),
        quotes: &[],
        words: "define else endef endif export ifdef ifeq ifndef ifneq include override unexport",
        ..SCRIPT
    },
    Language {
        endings: &["cmake"],
        names: &["cmakelists.txt"],
        comments: &["#"],
        quotes: &[DOUBLE_LONG],
        signs: DOLLAR,
        habits: &[Habit::Caseless],
        words: "add_compile_options add_custom_command add_custom_target add_definitions \
                add_executable add_library add_subdirectory add_test cmake_minimum_required else \
                elseif endforeach endfunction endif endmacro endwhile find_library find_package \
                foreach function if include include_directories install list macro message option \
                project return set set_target_properties string target_compile_definitions \
                target_compile_options target_include_directories target_link_libraries while \
                and or not on off true false public private interface",
        ..NONE
    },
    Language {
        endings: &["diff", "patch"],
        way: Way::Changes,
        ..NONE
    },
];
