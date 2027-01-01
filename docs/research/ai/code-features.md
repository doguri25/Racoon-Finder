# Renaming many, searching, text out of files, asking about files: the code today

Checked by reading the repository at `8e70e84` (0.14.1), nothing built or run. Paths are below `crates/`.
"~" marks something read but whose behaviour was not tried. Design proposals are marked **Proposal**;
everything else is what the code says. What M3-07 has so far changes neither the search nor the batch files.

## 0. The short answers

| Feature | Enters at | Missing |
|---|---|---|
| Rules in words | `Batch::take(&[Rule], None)` `rf-ui/src/batch.rs:256` | a strict reader of the reply |
| Names from contents / a pupil list | per-row `Outcome` given to `judged()` `batch/plan.rs:360` | a source beside the rules, editing of a row |
| Search in words | `SearchDialog::fill(SearchForm, serial)` `dialogs.rs:599` | sentence field, reader of the reply |
| Document text | `rf-convert` (HWP, HWPX, PDF, XLSX as CSV), `rf-preview::pdf` words, `rf-preview::text` | DOCX and PPTX; an in-memory mode with a cap |
| Content search in documents | `holds()` `rf-search/src/walk.rs:381` | a text provider handed in from above |
| Picture to send | pixels by `rf_preview::read_small`, encoder in `rf-convert/src/encode.rs` | a public encode **without** camera data |
| Ask window | pattern of `controller/text.rs`, `controller/dups.rs` | everything of its own; selectable long text |
| Long work | `Newest` `controller/newest.rs:58` | nothing |

## 1. Renaming many

### 1.1 What is there

**`rf-rename`, pure, no disk**
- `rule.rs:6` `MAX_RULES = 30`, `:8` `MAX_TEXT = 1_000`.
- `:12` `struct Rule { on: bool, #[serde(flatten)] act: Act }`, `:29` `enum Act`, serde `tag = "do"`, kebab-case tags,
  snake_case fields:
  `name{text}`, `replace{find,with,regex,match_case,first_only,part}`,
  `number{start:u32,step:u32,digits:u8,between,place,per_folder}`, `insert{text,place}`, `remove{from,count,back}`,
  `case{to,part}`, `extension{to}`, `tidy{spaces,signs}`, `compose`.
- `:72` `Part` = `stem|extension|whole`; `:83` `Place` = `"front"|"back"|{"at":n}`; `:94` `Letters` = `lower|upper|title|sentence`; `:106` `Problem`.
- `apply.rs:16` `LONGEST = 4_096`; `:22` `Item`; `:38` `enum Outcome { Same, New(String), Bare(String), Lacks(Variable), Reading, NotText, TooLong }`.
- `apply.rs:119` `Rules::new(rules: &[Rule]) -> Result<Rules, Vec<(usize, Problem)>>` (a pattern takes 1 MiB compiled at most, `:18`); `:138` `reads_files(&self) -> bool`; `:149` `apply(items, stop) -> Vec<Outcome>`.
- `template.rs:42` `Variable::ALL` (14), `:60` `word()`, `:80` `needs_file()`: name, extension, parent, number, modified, created; and from the file taken, camera, width, height, title, artist, album, track. Example `{taken:yyyy-MM-dd}`, `{number:001}`.

**Window state, `rf-ui/src/batch.rs`**
- `:23` `struct Batch`, `:57` `new(id, side, Chosen)`, `:77` `rules() -> Vec<Rule>`, `:92` `is_current()`, `:106` `can_apply()`, `:127` `takes_apply()`, `:133` `asks_again()`, `:256` `take(&mut self, rules: &[Rule], preset: Option<&str>)`, `:266` `answer(&mut self, Planned) -> bool`, `:288` `go_to_row`, `:293` `go_to_trouble`.
- `batch/form.rs:6,8` UI bounds `MOST_DIGITS = 20`, `FARTHEST = 4_096`; `:310` `is_odd`, `:315` `odd` report what is out of bounds.

**Preview, `rf-ui/src/batch/plan.rs`**
- `:24` `Chosen { rows: Vec<Row>, paths }`, `:54` `Look` (the folders), `:226` `enum Trouble { Empty, Dots, Twice, Taken, Bad(IssueKind) }`, `:241` `RowPlan { outcome, trouble }`, `:248` `Counts`, `:265` `Preview { rows, counts, names: Vec<NewName> }`, `:306` `Planned { id, number, found }`.
- `:314` `plan(rules: &[Rule], &Chosen, &Look, &Known, stop) -> Option<Result<Preview, Vec<(usize, Problem)>>>`. It makes outcomes, then calls
- `:360` private `judged(outcomes: Vec<Outcome>, &Chosen, &Look) -> Preview`: two to one name, name taken, folding of case, forbidden signs and names, path length (`in_the_way` `:441`). **It knows nothing about rules.** `names` stays empty while any row is in trouble, unread, or folders are still looked at.
- `:148` `Look::names` takes every `Outcome::New` as a `NewName`.

**Worker, `rf-ui/src/controller/batch.rs`**
- `:33` `PlanJob { id, number, rules: Vec<Rule>, window: Arc<Open> }`; `:86` `BatchPlace`; `follow` (`:131`) submits when `batch.number` changed; `:226` `work(...) -> Option<Planned>`; `:281` `connect`; `:376` `follow_batch`.

**Messages, `rf-ui/src/state/batch.rs`**
- `:44` `open_batch(side) -> bool` (needs at least 2 items; not in archives or shell places), `:80` `change_batch(impl FnOnce(&mut Batch))`, `:87` `batch_planned(Planned) -> Vec<Effect>`, `:97` `batch_failed(id, number)`, `:108` `batch_confirmed() -> Vec<Effect>`, `:135` `batch_taken(Option<usize>)`, `:160` `batch_keep()`.
- `batch_confirmed` writes `settings.last = window.rules()` and submits `JobSpec::RenameMany { items, before: None }`.

**Job and undo, `rf-jobs`**
- `spec.rs:203` `NewName { path: VPath, name: String }`, `spec.rs:541` `RenameMany { items, before }`, `exec/rename.rs:56` `run_rename_many(ctx, &[NewName], Option<&[Ring]>)`, journal `journal.rs:222`, undo `UndoRecord::RenamedMany`. Nothing here knows of rules, so undo works for any source of names.

**View, `rf-ui/ui/batch-dialog.slint`**
- structs `:19` `BatchRule`, `:37` `BatchField`, `:63` `BatchRow`, `:73` `BatchView`; callbacks `:429` `edited(int,string)`, `:433` `acted(string,int)`, `:436` `menu-wanted`, `:437-438`; keyboard stops `:442-450`; `:451` `composing`, `:454` `can-apply`. Rows are shown text only.

### 1.2 Rules in words: no change below the window

Reply `{"rules":[...]}` -> strict DTO -> `Vec<Rule>` -> `Rules::new` -> `batch.take(&rules, None)`. The person sees the ordinary rules, can change them, and the ordinary preview follows.

The DTO is needed because `Rule` is the settings format: it does not refuse unknown fields and does not check the window's bounds. Check:
- at most 30 rules, each text at most 1,000 characters, no control characters;
- `digits` 1..=20, `remove.from/count` and `place.at` at most 4,096, `start/step` at most 999,999,999;
- then `Draft::odd()` is `None` for each, and `Rules::new` is `Ok`. Any failure refuses the whole reply.

What to send: the sentence, the grammar of rules, the variable words. Names only when the person ticks it (a few examples): names may be personal.

`batch_confirmed` keeping these as `settings.last` is right here, they are real rules. The sentence should not be stored.

### 1.3 A proposal "row -> new name" that is no rule

**Proposal**, the least change found:

```rust
// rf-ui/src/batch.rs
pub enum Source { Rules, Given(Arc<Given>) }
/// By place in `Chosen::rows`. `None`: nothing proposed, the name stays.
pub struct Given { pub names: Vec<Option<String>> }

// rf-ui/src/batch/plan.rs
pub fn plan_given(given: &Given, chosen: &Chosen, look: &Look, stop: impl Fn() -> bool) -> Option<Preview>;
```

1. `Batch` gets `source`; whatever changes it calls `asks_again()` (`batch.rs:133`), so generations, late answers and 적용 work as now.
2. `PlanJob` carries the source in place of `rules`; `work` chooses `plan` or `plan_given`.
3. `plan_given` maps each row: old name not Unicode -> `NotText`; `None` or equal -> `Same`; over `LONGEST` -> `TooLong`; empty -> `Bare`; else NFC-joined -> `New`. Then `judged`.
4. `batch_confirmed` leaves `settings.last` alone for `Given`.
5. Job, progress, undo, journal: unchanged.

Editing by hand: `Batch::name_edited(row, &str)` changes `names[row]` and asks again. With `Source::Rules`, either allow editing only for `Given`, or have the first edit freeze the current preview into a `Given`. The first is smaller.
In Slint: a `Field` in the chosen row (F2/Enter/double click), callback `name-edited(row: int, text: string)`, one more stop, and its `composing` joined to `:451`, or Enter in the middle of a Hangul syllable would apply.

Reply format. Rows go out as numbers, and the model never sees a path:

```json
{"type":"object","additionalProperties":false,"required":["names"],"properties":{
  "names":{"type":"array","items":{"type":"object","additionalProperties":false,
    "required":["id","stem"],"properties":{
      "id":{"type":"integer"},
      "stem":{"type":["string","null"]}}}}}}
```

The app checks: each id known and at most once; missing ids are `None`, and said so; no `/ \ :` or control characters; **the app adds the old extension itself**, so a reply cannot turn a `.txt` into an `.exe`. `judged` refuses the rest.

The same source serves the teacher tool that gives handed-in files their names from a list (T3): the matcher makes a `Given`, no AI involved.

### 1.4 In the way
- One file: `open_batch` needs 2 (`state/batch.rs:44`); F2 on one opens `NameDialog`. Needs `open_batch_for(side, least)` or a button in `NameDialog`.
- The rows are captured when the window opens, and are the only id. Contents must be read for those paths, and an answer matched to `Batch.id` as well as the request number.
- `judged` is private; `plan_given` belongs in the same file.
- Windows forbids more signs than `in_the_way` lists by hand; `check_name` for the disk covers them. Good for untrusted names.
- The limit of 100 lines a function applies to `work`, `follow`, `connect`.

## 2. Search

### 2.1 Every condition of the window

`rf-ui/src/search.rs:108` `SearchForm` (all fields typed by the person are `String`), `:237` `read(&self, now: &Zoned) -> Result<Search, Vec<SearchError>>`, `:134` `SearchError`, `:176` `Search`, `:358` `now(&TimeZone) -> Zoned`.

| Field | Type | Values and bounds |
|---|---|---|
| `name` | String | at most 1,000 characters (`rf-search/src/pattern.rs:42`), 1 MiB compiled (`:48`). Matches the name only, not its folders |
| `name_by` | `FilterBy` (`settings.rs:516`) | `Wildcards` (`*`, `?`, `;` between patterns; without `*`/`?` found anywhere), `Text`, `Regex` |
| `content`, `content_regex` | String, bool | same bounds; files only; plain-text files only today |
| `match_case` | bool | for name and content together |
| `kind` | `SearchKind` (`:31`) | All, Files, Folders, Documents, Pictures, Videos, Audio, Archives. One of them |
| `size_min`, `size_max` | String | `read_size` `:372`: number and unit (b, kb, mb, gb, tb, kib...); both ends included; min <= max; not with Folders |
| `by_created` | bool | dates are of creation, else of change; says nothing without a date |
| `from`, `until` | String | `read_days` `:414`: `YYYY-MM-DD`, `YYYYMMDD`, `YYYY-MM`, `YYYY`, today, yesterday, "N days/weeks/months/years"; years 1900..=9998 (`:411`); both days included; from <= until |
| `readonly`, `hidden`, `system` | bool | each asks that the item **has** it; "not hidden" cannot be asked; `system` only on Windows (`has-system`) |
| `depth` | String -> u32 | empty all, 0 the folder alone |
| `excluded` | String | folder names as wildcards, `;` between, case ignored |

All conditions are joined by AND. At least one is needed (`SearchError::Nothing`); `Folders` with size or content is `FolderAsFile`. At most 200,000 results (`rf-search/src/walk.rs:17`).
Cannot be asked: OR across fields, NOT (but excluded folders), several kinds, duration, size of a picture, "largest 10", owner, sorting.

Coming with labels, planned only (`docs/superpowers/plans/2026-12-31-m3-07-labels-and-sizes.md:377-401`): `SearchForm.label: SearchLabel { Any, Some, Is(Label) }`, `tags: String` (commas, all needed), `Query.places: Option<KnownPlaces>`.

### 2.2 JSON schema for the reply

Written to be portable: every property required, "none" is `null`, no numeric or length bounds in the schema (the services differ in which they accept; see the three `facts-*.md`). The app checks the bounds.

```json
{
  "type": "object",
  "additionalProperties": false,
  "required": ["name","name_by","content","content_regex","match_case","kind","size_min_bytes",
    "size_max_bytes","date_by","from","until","readonly","hidden","system","depth","excluded","cannot"],
  "properties": {
    "name": {"type": ["string","null"]},
    "name_by": {"type": "string", "enum": ["wildcards","text","regex"]},
    "content": {"type": ["string","null"]},
    "content_regex": {"type": "boolean"},
    "match_case": {"type": "boolean"},
    "kind": {"type": "string", "enum": ["all","files","folders","documents","pictures","videos","audio","archives"]},
    "size_min_bytes": {"type": ["integer","null"]},
    "size_max_bytes": {"type": ["integer","null"]},
    "date_by": {"type": "string", "enum": ["modified","created"]},
    "from": {"type": ["string","null"], "description": "YYYY-MM-DD"},
    "until": {"type": ["string","null"], "description": "YYYY-MM-DD"},
    "readonly": {"type": "boolean"},
    "hidden": {"type": "boolean"},
    "system": {"type": "boolean"},
    "depth": {"type": ["integer","null"]},
    "excluded": {"type": "array", "items": {"type": "string"}},
    "cannot": {"type": "array", "items": {"type": "string"},
      "description": "Parts of the request no field can say, in the person's words"}
  }
}
```

With labels add `"label": {"type":["string","null"],"enum":["some", <label ids>, null]}` and `"tags": {"type":"array","items":{"type":"string"}}`. Names of labels and tags the person made would then be sent: say so, or match the words on this computer.

Checks: sizes 0..=u64 and min <= max; dates exactly `YYYY-MM-DD`; depth 0..=u32; `excluded` entries without `;`, the joined text at most 1,000; `system` dropped to `cannot` off Windows; `cannot` at most a few short lines, shown as plain text. Then `form.read(&now)` must be `Ok`; it does the rest.

### 2.3 Where it enters

`state/search.rs`: `:43` `open_search(side) -> Vec<Effect>`, `:78` `search_edited(SearchField, &str)`, `:83` `search_changed(impl FnOnce(&mut SearchForm))`, `:90` `search_cleared()`, `:101` `search_confirmed() -> Vec<Effect>` which gives `Effect::Load(tab.show_deep(Asked::Search(Arc<Search>)))`.

**Proposal**: a sentence field on top of the window. The answer becomes a `SearchForm`; `search_proposed(number, form, cannot)` does exactly what `search_cleared` does (`serial += 1; dialog.fill(form, serial)`, `dialogs.rs:599`). The person sees the filled fields and presses 찾기. No search runs by itself.

Sent: the sentence, today's date with weekday, the system (for `system`). Not the folder, not file names. Date comes from `AppState::time_zone()` (`state/search.rs:37`) and `search::now`.

### 2.4 In the way
- `serial` must go up or the Slint fields keep their old text.
- `read_size` reads by the person's number style: write plain digits without separators (empty unit means bytes here).
- `SearchDialog` (`dialogs.rs:557`) has no id; number the requests and drop an answer for a closed or refilled window. Refuse, or ask, when the person has typed since.
- `ui/search-dialog.slint`: `:17` `SearchView`, `:56-60` callbacks, `:65` `stop`, `:66` `stops: 19`, `:67` `composing`. The sentence field needs a stop and its composing flag. Labels (M3-07 Task 7) add a row to the same window, whose smallest size is tested in `ui_smoke`: do labels first, or both will collide.
- A regex from a model is bounded in size, and the `regex` crate has no catastrophic backtracking.

`state/finding.rs` is the find field of the text and PDF viewers (`Wording`, `Tally`, `Finding`), not this window; nothing to do there.

### 2.5 Content search into PDF, 한글 and Office files

`walk` (`rf-search/src/walk.rs:138`) and `look_again` (`:189`) both end at private `holds(provider, dir, entry, query, cancel) -> Result<Option<bool>>` (`:381`), which opens the file and calls `ContentPattern::found_in(&mut dyn Read, &CancelToken) -> io::Result<Found>` (`content.rs:256`). `OFFLINE` files are never read. The only app callers of the walk are in `rf-ui/src/loader.rs` (`:1203`).

`rf-search` cannot call the readers: `rf-preview` depends on `rf-search`, `rf-convert` on both. **Proposal**:

```rust
// rf-search
pub trait Texts: Send + Sync {
    /// The text of the file `entry` at `path`, when it is of a kind this reads. `None`: look at its bytes as now.
    fn text(&self, path: &VPath, entry: &Entry, cancel: &CancelToken) -> Option<Result<String, NoText>>;
}
```

Pass it as an argument of `walk`/`look_again`, not inside `Query`: `Query` is `PartialEq + Eq` and compared with its default. In `holds`, `Some(Ok(text))` -> `content.places_in(&text)` (`content.rs:209`) not empty. Unreadable -> `Ok(None)`, which is already counted as unread.

Costs: the walk is one thread; a child process per document would be slow, so keep one child for a whole search and start it again after it dies. Each file needs its own short time limit (the converter's 20 minutes is wrong here). `walk` already has 7 parameters; an eighth needs a struct or the same clippy `expect`/`allow` as `look_again`.

## 3. Text out of files

### 3.1 What exists

| Kind | Call | Process | Limits |
|---|---|---|---|
| Plain text, code, CSV | `rf_preview::text::TextFile::open(Box<dyn ReadStream>, Way) -> Result<TextFile, TextError>` `text/mod.rs:181`; `text(from, to, &cancel) -> Result<String, TextError>` `:355`; encoding found | app, worker | the caller's range |
| PDF, by pages | `rf_preview::pdf::Reader::open` `pdf/reader.rs:110`, `words(index, &cancel) -> Result<PageWords, NoPage>` `:199`, `PageWords::text(Range<usize>) -> String` `pdf/words.rs:95` | child `--read-file` | `Bounds::PAGES` `:20`: 15 s a step, 1,536 MiB |
| PDF, whole | `What::Text`, `rf-convert/src/pdf/read.rs:42` | child `--convert-files` | 2,560 MiB, silent 180 s |
| HWP, HWPX | `What::Text`, `document/hangul.rs:128` `to_text(bytes, passwords, cancel) -> Result<Vec<u8>, NotMade>` (rhwp 0.9.3) | same child | 2,560 MiB, silent **20 min** (`run.rs`, `LATEST_OF_DOCUMENTS`) |
| XLSX | `What::Csv`, `table/book.rs:54`: a CSV file for each shown sheet | same child | same |
| DOCX, PPTX | **no text**: `Kind::Office => PAGES` `lib.rs:154` | | |
| DOC, XLS, PPT | not read (OLE) | | |
| Scans, pictures | no text layer, no OCR | | |

HWP text comes from the page render tree: a paragraph a line, tabs between cells, running heads and feet left out. It lays out every page first, and cannot stop inside a page. There is no "first N characters".

Child processes: `apps/raccoon-finder/src/main.rs:73-80` calls `document::begin`, `apart::begin`, `rf_convert::begin` in that order. Shared pieces: `rf_preview::apart::{program, command, send, hear, STACK}` (`apart.rs:95,100,139,155,37`), public; `Work`, `once`, `Running` are `pub(crate)` (`:119,271,284`).
`--read-file` is given bytes through the pipe. `--convert-files` is given **paths** and writes files into an empty folder: `rf_convert::convert(&Order, into: &Path, tell, &cancel) -> Results` (`lib.rs:219`).

### 3.2 What to add

**Proposal**: one function in `rf-convert` (it is the only crate that may use all readers), in a child of its own:

```rust
pub struct TextWish { pub most_chars: usize, pub latest: Duration }
pub struct DocumentText { pub text: String, pub is_cut: bool, pub lacks: Lacks /* hidden sheets, pages without text */ }
pub fn text_of(bytes: Vec<u8>, name: &OsStr, wish: &TextWish, cancel: &CancelToken) -> Result<DocumentText, NotMade>;
```

- Bytes in, text out through `apart::send/hear`; no temporary folder, no document text left on the disk. Files in archives then work too, since the app reads through `Vfs`.
- A new option (for instance `--document-text`) with a loop over several files, for the content search.
- Calls `hangul::to_text`, the PDF words, the workbook reader; each is now written against `Work`/files, so the PDF and XLSX parts need a split into "make text" and "write file". `hangul::to_text` needs none, but a cap checked between pages.
- **DOCX/PPTX**: read `word/document.xml` (`w:p`, `w:t`, `w:tab`, `w:br`, `w:tr`, `w:tc`) and `ppt/slides/slideN.xml` (`a:p`, `a:t`) with the crate's own zip/XML helpers `parts.rs`: `Parts::of` `:40`, `reader_up_to` `:53`, `links` `:83`, `each` `:145`; `quick-xml` 0.41 is a dependency already. Slides in the order of `presentation.xml`. The bomb limits are in `document/office.rs` (20,000 files, 512 MiB together, 128 MiB an XML). No new dependency.
  Not advised: office2pdf -> PDF -> words (lays out everything, needs fonts); its parsers are `pub mod internal`, which promises nothing.
- Trackers of changes: text inside `w:del` uses `w:delText`, so reading only `w:t` leaves deleted words out. Comments are in another part and stay out.

### 3.3 In the way
- `OFFLINE`: reading downloads the file. `rf-ui/src/text.rs:61` refuses with `NoText::OnlineOnly`; do the same.
- Locked documents: `NotMade::Password`/`Locked`. First version: say so, no password window.
- Files in archives are unpacked into memory up to 64 MiB there (`text.rs:23` `LARGEST_IN_ARCHIVE`).
- Hidden sheets, hidden slides and notes may be sent without the person knowing: leave them out and say so.
- Without `apart::begin` (tests) a thread stands in for the child, without a memory limit.

## 4. Pictures to send

- Reading: `rf_preview::read_small(bytes, kind, Limits, side, &cancel) -> Result<Picture, Refused>` `picture.rs:40`, **already upright** by the Exif orientation. Load bytes with `rf_preview::load` `lib.rs:112`. Limits `limits.rs:22,29,36`: PREVIEW 50 MiB and 64 MP, VIEWER 256 MiB and 130 MP.
- Made smaller: `levels.rs:60` `smaller(rgba, from, to) -> Vec<u8>`.
- HEIC, AVIF, JPEG XL, camera raw: `rf_platform::pictures::read(bytes, Bounds) -> SystemPicture` by the system's codec. Windows needs the Store's HEIF/HEVC extension, Linux never has one: `Refused::NoCodec`. Say that it cannot be read.
- These decode in the app's process on a worker, with panics caught; only SVG, PDF and fonts go to the child.

**Do not use 바꾸기 (`What::Pictures`) for sending.** It keeps what the camera wrote, **GPS included**: `camera.rs:202` `anew` copies the directories HOW and WHERE (`:24-25`, `:213`), and a picture that already fits is passed on byte for byte (`is_in_place`, `picture.rs`).
The right piece exists but is private: `rf-convert/src/picture.rs:116` `pub(crate) fn encoded(&Pixels, PictureFormat, &cancel) -> Result<Vec<u8>, NotMade>` with `camera: None`; `encode.rs:128` `jpeg(&Pixels, quality, With { camera, most, cancel })` also keeps to a number of bytes (`most`).

**Proposal**: `rf_convert::picture_to_send(bytes, name, long_side, most_bytes, cancel) -> Result<(Vec<u8>, &'static str /* media type */), NotMade>`: decode, upright, sRGB, smaller, JPEG on white (PNG when there are few colours), always made anew. Test: put GPS, a comment and XMP into a JPEG, and find none in the result; a small JPEG is never returned as it was.
Exif is gone this way, but not what the picture shows (faces, name tags): that belongs into the notice before sending. In 1.0 pictures are only needed if "what is this file" takes them.

## 5. Asking

### 5.1 Item menu, keys, toolbar, quick look

- **Menu** `state/list_menus.rs`: `:55` `ListMenuFacts`, `:206` `Maker::command(id, title, key) -> MenuItem`, `:277` `viewer()`, `:302` `convert()`, `:326` `archive_items()`, `:385` `folder_items()`. Add the fact `ask: bool` and, after `viewer()`, `self.command("ask-ai", "command-ask-ai", "ask-ai")`. Facts are filled in `controller/menus.rs:756` `list_facts`. Show it only with a key and the switch on, and a file among the chosen; ids are listed in the header comment (`:28`) and words in `list_menus_words` (`:763`).
- **Command**: `keys.rs` `Command` and both key tables (Windows `:1433`, macOS `:1590` show `FindDups`), name -> command in `controller.rs:4415-4470`, `state/mod.rs:1098-1109` command -> effects, key shown by `ui_bridge.rs:2558` and `ui/shortcuts.slint`, 보기 menu `state/view_menu.rs:711`. `FindDups` is the pattern for all of these places; also `docs/ux/keyboard.md`.
- **Toolbar** `ui/app.slint:1668-1697`: the 바꾸기 button, with a menu below and a place to drop files. A button of this kind takes: `TextButton`, `Tr` words, an icon in `icons.slint`, and for dropping `DropPlace` and `state/convert.rs`. The bar is already tight (`compact`, `snug`, `bare`). Simplest is no button in 1.0, or one only while AI is on, without dropping.
- **Quick look** `ui/preview.slint:602`: its head has one `ToolButton` (close); another beside it is easy. The keys of quick look go through `QuickLookKey` (`keys.rs:700`), where the command has to be let through. `state/show_text.rs:42` `view_shown` shows how it opens something for the item under the cursor.

### 5.2 The window

The windows that are not modal (text, PDF, photos, compare, duplicates) share one pattern, best read in `controller/dups.rs`:
- `:59` `DupsPlace { open: RefCell<Option<Open>>, worker: Newest<Errand, _>, errand: Cell<u64>, kept: Rc<RefCell<WindowKept>> }`; `:315` `show_dups`, `:357` `new_dups_window`, `:673` `change_dups(FnOnce(&mut Duplicates) -> Vec<DupsEffect>)`, `:765` `reword_dups`, `:779` `close_dups`. Each main window has one; it closes with it.
- Opened by an effect: `state/mod.rs:261` `Effect::FindDups(Vec<VPath>)`, carried out in `controller.rs:4558` `open_folder_window`; two exhaustive matches (`:4890`, `:5087`) have to list a new effect.

**Proposal**: `Effect::Ask(Vec<VPath>)`; `state/ask.rs` (which files, allowed or not), `rf-ui/src/ask.rs` (pure state: files, task, question, what will be sent, going, answer, error), `controller/ask.rs`, `ui/ask-window.slint`, `i18n/{ko,en}/ask.ftl`. Not a `Modal` (`dialogs.rs:42`): the person wants to look at the files meanwhile, and job questions are modals too.

Sending has two steps: **read** (bytes -> text, count, cut) and show what would go out and about how much; then **send** on the button. Changing the files or the task makes a new number.

### 5.3 Text that can be selected and copied

There is none of several lines in the app today.
- `widgets.slint:776` `Field` is one line (`single-line: true`). `password.slint:142-152` shows `TextInput` with `read-only`.
- The text viewer draws each line itself and keeps the selection in Rust (`state/text_viewer.rs`), over a file: `OpenText` opens only a `VPath` (`rf-ui/src/text.rs:57` `open`). An answer would have to be a file first.
- Preview documents use `StyledText` (`preview.slint:142`), which is shown, not selected.

**Proposal**: a `TextInput { read-only: true; single-line: false; wrap: word-wrap; }` in a `Flickable`, in the colours of `Field`: mouse, Shift+arrows, select all and copy come with it. Slint's own `TextEdit` does the same (`read-only` passes to its `TextInput`) but brings its own look. Show the answer as plain text and ask the model for no Markdown. Nothing in it is a link, and no address in it is opened.

Copy button: the clipboard has its own worker. `ClipboardWork::PutPicked(PickedIn, String)` (`state/clipboard.rs:227`), `PickedIn { Text, Pdf }` (`:235`) gets `Answer`; the result comes back in `controller.rs:4734`. As in `controller/text.rs:486`.
Save: `Effect::SaveLog { report, folder }` is the pattern: `controller.rs:6130` `save_log` runs `jobs::save_log(&report, folder, &name)` on a worker (`spawn_worker`) and posts the name back to `log_saved`. The writing is ready for any text: `jobs.rs:587` `pub fn write_new(folder: &Path, name: &str, write: impl Fn(&mut File) -> io::Result<()>) -> io::Result<PathBuf>` never overwrites (takes `name (2)` and so on). Local folders only. New: an effect and a notice for it, the folder (the file's own, or the pane's) and the name.

### 5.4 Long work and stopping

- `controller/newest.rs`: `:25` `trait Job { type Ticket; fn slot(&self) -> u64; fn ticket(&self) -> Self::Ticket; }`, `:37` `Outcome { Done, Failed(ticket) }`, `:88` `Newest::new(name, delay, work: Fn(J, &CancelToken) -> Option<D>, deliver)`, `:114` `submit`, `:155` `stop`. A newer job of a slot cancels the one under way; panics come back as `Failed`. One thread a `Newest`, so the AI needs its own and must not share a preview's.
- Back to the UI: `ui_bridge.rs:111` `post(id, FnOnce(&Controller) + Send)`, `windows.rs:94` `with(id, ...)`. Every answer carries a number and is dropped when it is not the current one.
- Files that may hang on a dead share: `file_reader.rs` `FileReader<F: OpenFile>` has a thread for each file and lets go of old ones. `Newest` does wait for a hanging read; for network drives reading apart is safer.
- curl: `rf-update/src/fetch.rs` `finish` and `wait_or_stop(child, &AtomicBool, partial)` look every 100 ms (`:40`) and kill the child. Three things there do not fit AI calls: `stdin` is `null`, while the key and body have to go in through stdin (`--config -`) or a private file; `--location` follows redirects, which must be off with a key; `--fail` hides the service's error body. Its `failure` text is curl's own and could hold an address. So: the same find-by-absolute-path and wait loop, another set of arguments. Making `Curl` and `wait_or_stop` shared needs them public or moved.
- Closing the window, the main window or the app has to cancel: closing calls `stop()`, and the worker kills the child.
- Not through `rf-jobs`: jobs are kept in the journal and in reports, where neither question nor answer belongs.

## 6. Suggested order
1. `rf-convert::text_of`, with DOCX/PPTX (used by asking, names from contents, content search, the personal data finder).
2. `Source::Given`, `plan_given`, editing a row (useful without AI; also T3).
3. Rules in words; search in words (after M3-07 Task 7, same window).
4. The ask window.
5. `Texts` in `rf-search`.

Tests that already exist to lean on: `batch/plan.rs` tests (troubles), `state/tests/`, `controller/testkit.rs`, `tests/ui_smoke.rs`, `rf-search/tests/walk.rs`, `rf-convert/src/whole.rs:208` `trial`. None may reach a service: the sender has to be a trait with a stand-in, as `Fetch` is (`fetch.rs:43`).

## 7. Unsure
- Speed and quality of HWP text on long documents: not measured. No stop inside a page.
- `TextInput` with a very long answer (tens of thousands of characters) in Slint 1.18.1: speed not tried. Its built-in copy uses Slint's clipboard, not the app's worker; whether that can block the UI thread on a held clipboard was not checked.
- Colours: no turning to sRGB was found in `rf-preview/src/picture.rs` (only `rf_preview::profile` gives the profile); `rf-convert`'s `picture::read` (`picture.rs:157`) does it, so the proposal in 4 builds on that one.
- HEIC on a given Windows PC depends on the codec installed.
- Labels and tags in the search are only planned; names may change.
- Which JSON schema keywords each service takes (`null` unions, `enum` with null) is not checked here.
- The splits of the PDF and XLSX readers away from `Work` were judged from their signatures, not tried.
