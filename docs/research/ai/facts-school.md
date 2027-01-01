# Facts: how teachers in Korean schools work with files (T1 to T5)

Date of the search: 2027-01-01 (UTC).

**How far to trust each line**
- **[S]** = a search result said it (the engine's summary and short quotes of the page). The pages themselves could NOT be opened: only one GitHub gist was read. So no [S] line is a quotation checked in the original.
- **[G]** = the gist that was opened and read.
- **[K]** = general knowledge, not checked here. Searches for class list layouts, NEIS exports and Korean class apps found nothing useful, so sections 1 to 3 are mostly [K]. Section 10 lists what to ask a teacher.
- **[R]** = read in the repo at 8e70e84 (file:line).
- **[T]** = run here with a small Python script on invented samples. It shows that the patterns do what is written, not how often they are wrong on real school documents.

Design advice is marked "Advice". It is a proposal, not a fact.

---

## 1. What a 명렬표 looks like when pasted (T1)

A copy from Excel or 한셀 arrives as text with a TAB between cells and a line end (CRLF) after each row; a cell with a line break, TAB or quote inside is put in `"…"` with `""` for a quote [K]. Merged cells: the value is in the first cell, the others come as empty [K]. A table copied from 한글 or a web page may come with one cell per line and no TABs [K, unsure].

### Shapes to accept [K]

| Shape | Example (`→` = TAB) | What to do |
|---|---|---|
| Plain | `1→김하늘` | number, name |
| With a header | `번호→이름→성별→비고` | find columns by header |
| Header words | 번호 / 번 / 출석번호 / 연번 / 순 / No; 이름 / 성명 / 학생명 / 학생이름; 성별; 학년; 반 / 학급; 학번; 비고; 생년월일 | match after removing all spaces: `성  명` and `이 름` are usual in forms |
| Title rows first | `2027학년도 3학년 2반 명렬표` in a merged cell | skip rows until a header or a number + name row; take class from it as a proposal |
| School columns | `3→2→15→김하늘→남` | 학년, 반, 번호 are all small numbers: the header decides; else see below |
| 학번 in one column | `30215→김하늘` | 학년 1 + 반 2 + 번호 2 digits (middle and high schools) |
| Two blocks side by side | `1→김하늘→→16→이바다` | repeat of the same header or number/name pair: read block 1 down, then block 2 |
| Boys left, girls right | `1→김하늘→→1→이바다` | the same number twice: must ask, see below |
| One cell "번호 이름" | `1. 김하늘`, `1번 김하늘`, `01 김하늘` | split the number off |
| Names only | `김하늘` per line | number 1, 2, 3… as a PROPOSAL and say so |
| A row of numbers over a row of names | horizontal seating or check sheets | offer "가로로 된 표" (transpose); do not guess |
| Totals | `계→30`, `합계`, `남 15 여 15`, `재적 30`, `담임 ○○○` | skip: no valid number, or the "name" is a word of this list. Show as skipped |
| Notes | 비고: `전출 (5.12.)`, `전입`, `특수`, `유예`, `휴학` | keep as note; 전출 proposes "빼기", never silently |
| Contact columns | 보호자 연락처, 주소, 주민번호 | **do not take or keep them**: say "번호와 이름만 가져옵니다" |

**Telling columns apart without a header (Advice).** The name column = most cells are 2 to 5 Hangul syllables and nearly all differ. The number column = integers that rise, with the most different values (학년 and 반 stay the same down the list). 남/여 column = 성별. Always show a small table with a choice above each column; the person confirms. Nothing is stored before that.

### Numbers
- **결번**: after a pupil leaves, the number stays empty and is not given again in that year; a pupil who comes later gets the next number at the end [K; the search found no rule text]. So numbers have holes, the last number is greater than the count of pupils. Never renumber; no "missing number 7" error. A row with a number and an empty name is 결번: skip it.
- Some schools number girls from a fixed offset (51, 41, 31) [K, unsure how common today]. Do not limit numbers to 40; accept 1 to 99.
- The same number twice in one class: show both, ask, do not store silently. Duplicates are normal when the paste holds several classes: split by the 반 column and offer to make several classes.
- Excel may hold numbers as `1.0`, `01`, `1번`, full-width `１`. Normalise.

### Names

| Case | Example (invented) | Consequence |
|---|---|---|
| Padding in forms | `김 하늘`, `김　하늘` (U+3000), `이   솔`, NBSP U+00A0 | for comparing: remove all white space and zero-width characters (U+200B, U+FEFF) if the name is all Hangul; for showing: no spaces. 2-letter names are very often spread out to fill the cell |
| Two letters | `이솔`, `한별` | the most false hits (section 4) |
| Four letters | 남궁하늘, 선우솔, 황보별, 제갈솔, 독고솔, 사공별; or 1 + 3: 김하늘솔 | surname cannot be told by length |
| Ambiguous 복성 | `선우솔`: 선우+솔, or 선+우솔; `남궁솔` | do not store a split. Treat a split only as a guess when searching the given name alone |
| Long Korean | given names up to 5 letters without the surname; for a child of a Korean and a foreign parent the limit ended on 2025-06-20; the longest reported is 17 letters [S: lawtimes 209125, fnnews 202507090655316630] | no upper limit near 5; cap at e.g. 100 characters only as a guard |
| Pupils from abroad | 학교생활기록부 takes the name as in the proof document, in Latin letters OR Hangul; Chinese characters are not accepted there [S: star.moe.go.kr Q&A]. The public standard writes `SURNAME GIVEN` in capitals with a space [S: korea.kr 148933140, seoul.co.kr] | `NGUYEN THI HANEUL`, `응우옌 티 하늘`, `하늘 존 스미스`. A space here is part of the name: keep for showing, compare without spaces and case. Also Cyrillic or Chinese in home-made lists: accept any letters |
| Order and short forms | files say `Haneul`, `Smith 하늘`, `응우옌하늘` | let each pupil have "다른 이름" (aliases) that the person adds, or that are offered after assigning a file by hand |
| Same name in a class | `김하늘A`, `김하늘B`; `김하늘(남)`; `김하늘1`; `큰하늘` | keep the mark as part of the shown name but store the base name too. A file saying only `김하늘` with two of them: ASK, offering both. The number settles it |
| Spelling slips by others | 류/유, 이/리, 하늘/하눌 | offer as "혹시 …?", never assign on its own |
| Latin letters with accents | `NGUYỄN` | compare also without the accents, as a weaker match |

**NFD.** `김하늘` can arrive as eight separate letters (jamo) instead of three syllables: Mac programs can hand over names with split letters. The repo knows it already: `rf_vfs::composed` (used at crates/rf-rename/src/template.rs:10), I18N-04 in docs/PRD.md:506 [R]. But `NamePattern` joins the letters only on macOS and other systems match as is (crates/rf-search/src/pattern.rs:54-60 and its tests 165-193) [R]. So the roster must normalise BOTH sides itself, on every system. Order: NFC → full-width digits and Latin letters to ASCII → drop zero-width → collapse or remove spaces → lower case. Apply the same to text from documents. Do not run NFKC over the whole text without a map of positions: offsets change and the replaced text must be put back.

**Keeping (Advice).** Only class name, number, name, mark/alias, note. School year in the class name (`2027 3-2`). Offer to delete old classes at a new school year (March): a list kept for no purpose is what the law warns about. Keep it out of the settings backup by default, or say that it is in.

---

## 2. How pupils name the files they hand in (T3) [K unless marked]

| Kind | Examples |
|---|---|
| number + name | `15 김하늘.hwp`, `15번 김하늘`, `15김하늘`, `15.김하늘`, `15_김하늘`, `(15)김하늘` |
| class + number + name | `3-2-15 김하늘`, `3학년 2반 15번 김하늘`, `3-2 김하늘` (no number!), `3215 김하늘` |
| 학번 | `30215 김하늘`, `30215_과제`, `30215` alone |
| name only | `김하늘.hwpx`, `하늘이꺼.pptx`, `김하늘 최종 진짜최종.hwp` |
| task + name | `독서감상문_김하늘`, `독서감상문(김하늘)`, `[국어]독후감-김하늘` |
| no name at all | `제목 없음.hwp`, `제목 없는 문서.docx`, `Untitled`, `문서1.docx`, `새 문서`, `프레젠테이션1.pptx`, `과제.hwp`, `IMG_1234.HEIC`, `20260305_101112.jpg`, `KakaoTalk_20260305_101112345.jpg`, `KakaoTalk_Photo_2026-03-05-…`, `Screenshot_…`, `스크린샷 …`, `image.png`, `스캔…` |
| group work | `1모둠`, `1모둠 김하늘 이바다 최솔`, `김하늘,이바다 발표` |

One web guide for students recommends 과목명, 과제명, 학번, 이름 [S: thinkyou.co.kr 7245]; it is for universities.

**What the ways of handing in do to names**
- **Google Classroom**, "make a copy for each student": the copy gets the pupil's name added to the title [S: two blogs, differing on the exact form]. Usually `원본제목` then a separator and the ACCOUNT name; the brief's example `김하늘 - 과제` is the reverse order. Accept both orders. The account name may be `30215김하늘`, `김하늘(학생)`, `하늘 김`, a school-domain nickname: [K]. Files that pupils upload on their own keep their own names [K]. No built-in bulk renaming was found [S].
- Google documents fetched from Drive as a ZIP become `.docx/.pptx/.xlsx`, and several files of one name get `(1)`, `(2)` [K].
- **하이클래스, 클래스팅, e학습터, 패들렛**: nothing found about what their downloads are called. Unsure; treat as "any prefix or suffix". Ask a teacher for real file names with invented pupils.
- Browsers add ` (1)`; Windows copy adds ` - 복사본`, ` - 복사본 (2)`; macOS ` 복사본`, ` 2`; Windows ZIP/mail keep names [K].
- Mail and old ZIPs may break Korean names (CP949). The archive part of the app handles ZIP names already; a broken name must just fall into "누구 것인지 모름".
- USB from a Mac: split letters and extra files `._김하늘.hwp`, `.DS_Store`. Office lock files `~$김하늘.docx`, `Thumbs.db`, `desktop.ini`. **Leave all these out**, or `~$` counts as a second copy.

**Same work twice, or several parts?** `김하늘.hwp` + `김하늘 (1).hwp` = probably handed in again. `김하늘_1.jpg … _4.jpg` or `.hwp` + `.pdf` = one work in parts. The app cannot know. Advice: call it "여러 개" and show names, size, time; no verdict, no deletion. Mark "내용이 같음" when the bytes are equal (the app has duplicate finding).

---

## 3. Reading a file name: order of evidence (Advice, parts [T])

Clean first: NFC; drop extension; drop endings ` (n)`, ` - 복사본`, ` 복사본`, `최종`, `수정`; split at `_ - . , ( ) [ ] +`, spaces, and at each change Hangul/digit/Latin.

Take dates and times out BEFORE looking for numbers: `(19|20)YYMMDD`, `YYMMDD`, `hhmmss`, and everything of `KakaoTalk_…`, `IMG_…`, `Screenshot…`.

Numbers, at the start of the name or right beside a name (checked [T] on the samples of section 2):

```
([1-6]) ?학년 ?([0-9]{1,2}) ?반 ?([0-9]{1,2}) ?번?
([1-6])[-_. ]([0-9]{1,2})[-_. ]([0-9]{1,2})
([1-6])([0-9]{2})([0-9]{2})        five digits, 학번
([0-9]{1,2}) ?번?
```
The next character must be no digit. `1. 과제` and `3-2-15` (could be a month-day or a chapter) match too [T]: a **number alone never decides**, only proposes. `3215` (four digits) and six digits: only if 학년/반 of the class are known and agree.

| Evidence | Result |
|---|---|
| full name + the same pupil's number | sure |
| full name, one such pupil, no number | sure |
| 학번 whose 학년 and 반 are this class's, no name | sure; if the class has no 학년/반: proposal |
| full name + ANOTHER pupil's number | **ask** (number typed wrong is common; the name is likelier right) |
| name of two pupils with the same name, no number | ask |
| full names of two or more pupils | group work: counts for all, shown as such |
| given name only (`하늘이꺼`), one pupil has it | proposal |
| number only | proposal |
| one letter different | proposal |
| nothing | "누구 것인지 모름"; offer: open preview, assign by click; look for the name in the first page (local text of M3-08) |

Longer names first: with `김하` and `김하늘` in one class, `김하늘` takes the letters.

If pupils' folders are used (T2), the folder a file is in is evidence as strong as the name. An EMPTY pupil folder = not handed in.

---

## 4. Names inside other words (T4 and T5)

Surname + two syllables rarely hides in other words; two-syllable full names often do: 이수(증), 정의, 전부, 이상, 하나, 우리, 고려, 신지, 주의, 강산, 한글, 조사, 유리, 안내, 공부, 신고, 이사랑(어린이사랑) [K]. Given names alone: 하늘, 사랑, 가을, 바다, 나라, 은혜, 지혜, 보라, 아름, 한결 are everyday words.

**Rule (Advice, [T])**. Look in joined (NFC) text. Hit = full name, and:
- **left**: not Hangul before it, or the text before ends in `…번`, `…반`, `학생`, `이름`, `성명`;
- **right**: the run of Hangul after it is empty or is EXACTLY one of:
  `이 가 은 는 을 를 의 에 에게 에게서 께 한테 와 과 랑 이랑 도 만 이는 이가 이를 이의 이도 이와 이에게 이랑 야 아 님 군 양 학생 어린이 처럼 보다 이다 입니다` (extend: `이나 부터 까지 이라고 라고 이네 으로 로`).
- left and right both hold: sure. Otherwise: ask.

Results [T]: `김하늘은`, `15번김하늘`, `김하늘이는`, NFD `15김하늘.hwp` → sure; `이수증`, `박김하늘`, `어린이사랑반` (이사랑), `김하늘누리과제` → ask.

**What this rule gets WRONG** [T]: `정의와 진리` for a pupil 정의, `과정 이수` for 이수, `하늘이 맑다` for the given name: called sure, but are words. So:
- a **two-syllable full name** is sure only with a second sign near: its number, `학생`/`이름`/`성명`, a table cell holding nothing else, or another class name in the same row. Else ask.
- a **given name alone** is never sure. Offer it as a choice: "이름만 쓴 곳도 찾기", per pupil.
- a short built-in list of words (data file, not source) lowers a hit to ask.

Spaced names `김 하늘`, `김　하늘`: allow white space between the letters only if the whole is a cell or line of its own, or stands after `이름/성명`; otherwise `이 수` hits everywhere. A name may also be cut by a line end in PDFs: try the text with single line ends removed.

**When to ask** is different for the two tools:
- T4 (searching): too much is only tiring. Group: 확실 / 확인 필요.
- T5 (before sending): a MISSED name leaks, a wrong replacement only makes the text odd. So **replace also the "ask" hits by default** in T5, show them in another colour, and let the person turn a single one off.

---

## 5. Replacing names before sending, putting them back (T5)

Findings the plan does not have:
1. **`학생1` is a prefix of `학생10`**. Put back with a check that no digit follows, longest first.
2. **Particles change.** `김민수는` → `학생1는`; the AI will write `학생1은` (일 ends in a consonant) → put back gives `김민수은`. On putting back, correct the pairs 은/는, 이/가, 을/를, 과/와, 이랑/랑, 아/야, 으로/로 (ㄹ counts as a vowel for 로) by the last syllable of the real name. For non-Hangul names leave as is.
3. The number must **not be the 출석번호** (else "3학년 2반 학생15" points at the child). Number by order of appearance, new each time.
4. The text may hold `학생1` already. Then choose another word (`가명1` …); check before sending.
5. Two pupils with one name cannot be told apart in the text: both get one token; putting back is then right anyway.
6. The AI may drop, join or invent tokens (`학생 1`, `학생1님`, `학생99`). Accept a space; unknown tokens stay visible and are marked. In strict JSON (rename proposals) an unknown or changed token makes that line invalid.
7. File NAMES hold names too, as do parents' (`김하늘 어머니`), teachers' and siblings' names. Names not in the class list are not found. Say so: "명렬표에 없는 이름은 가리지 못합니다".
8. Number + class + story of a child still identify it. Also replace 학번, and by default all sure hits of section 6 (`[전화번호]`, `[주민등록번호]`): these are never put to use in the answer but can be put back likewise.
9. Names in pictures, scans, headers, comments and document properties (author) are not in the text. In the first stage only text is sent: say that only text goes.
10. Keep the table only in memory for that one question. The saved answer holds real names again: tell it.

Wording: this is 가명 (pseudonyms), not anonymous. Under the law pseudonymised data is still personal data [S: a blog; K: 개인정보 보호법 제2조 제1호 다목]. Never write "안전합니다" or "개인정보가 아닙니다".

---

## 6. Personal data: patterns, false hits, samples (T4)

**Rust's `regex` has no look-around and no back-references** (the repo uses `regex` 1.13.1: crates/rf-search/Cargo.toml:17 [R]). So check the neighbours in code:
`edge` = the characters before and after the match are no ASCII letter, no digit and no `-`. Hangul beside is allowed (`전화010-…번`). All patterns below were run with this check [T]. Classes are written `[0-9]` on purpose: `\d` takes other scripts' digits. Map full-width digits and the dashes `‐ ‑ – — − ~` first.

Three grades: **확실** (the form and a check agree, or a label stands near), **확인 필요**, and hidden (counted only). "Near" = same line or cell, or the header of the same column, or up to 30 characters before.

### 6.1 주민등록번호, 외국인등록번호

```
([0-9]{2})(0[1-9]|1[0-2])(0[1-9]|[12][0-9]|3[01])( ?[-] ?| )?([0-9])([0-9]{6}|[*●○•xX#]{6})
```
- 7th character: 1,2 = born 19xx; 3,4 = 20xx; 5,6 = foreigner 19xx; 7,8 = foreigner 20xx [G]; 9,0 = 18xx [K]: refuse, nobody lives. The date must exist (leap years) and not be in the future.
- Check digit for d1…d12, weights 2 3 4 5 6 7 8 9 2 3 4 5: `c = (11 − sum mod 11) mod 10` [G, S]. Foreigners: `(c + 2) mod 10`. The gist allows +2 for everybody without saying why [G]; that it belongs to foreigners is [K].
- **Since October 2020** new and CHANGED numbers have six random digits after the 7th [S: korea.kr 148836931 and press]; they need not pass the check [S: several developers' pages; the ministry's own word on the check digit was not found]. So: born on or after 2020-10-01 → never use the check. Born earlier and the check fails → still possible (number changed later) → 확인 필요, not "no".
  Pupils in 초1 in March 2027 are born in 2020: about a quarter of them, and all younger children, have numbers without a check. For elementary schools the check loses its worth year by year.
- Whether foreigners' numbers became random too: **not found, unsure**. Treat a failed check for 5 to 8 as 확인 필요.
- Grades: with a hyphen and a valid date: 확실 (check passed, or born ≥ 2020-10, or label 주민/주민등록번호/외국인등록번호), else 확인 필요. Thirteen digits WITHOUT a hyphen: 확실 only if the check passes AND a label is near; one of the two → 확인 필요; none → hide.
- Masked behind (`991231-3******`): report mildly as "가려진 주민등록번호 (생년월일은 보임)".
- **False hits**: 13 random digits have a valid date in 1.9 % of cases, and 0.3 % also pass or cannot be checked [T]. Times in milliseconds 3.2 % over a wide range [T]. Korean barcodes `8801…` read as 88-01-dd [T: `8801062000000` passes the date test]; 법인등록번호 is also 6-7 digits, and `110111-…` is a valid date [T, form K]. Lessen: label 법인등록번호/사업자/바코드/ISBN/계좌 near → hide; the EAN-13 check passes and no hyphen → hide.

Samples (a date in 2099: nobody has it. Give the checker `today` as an argument, 2100-01-01 in tests):
`991231-3000002` check passes; `991231-3000003` fails the sum, but by the rule for births since 2020-10 it is not checked; `991231-7000005` foreigner, passes; `9912313000002` bare; `991331-3000000`, `990229-3000000` no such date; all are refused with today = 2027-01-01 [T]. To test the branch "born before the change, check fails" without a number that could be somebody's, give the border date (2020-10-01) to the checker as an argument too and set it after 2099 in the test.

### 6.2 Mobile phones
```
(\+?82[ .-]?(\(0\) ?)?|0)1([016789]) ?[-.·)]? ?([0-9]{3,4}) ?[-.·]? ?([0-9]{4})
```
010 has 4+4 digits in practice, 011/016/017/018/019 are old [S: 010 only for new numbers since 2004; K]. Demand 8 digits after 010. False hits: 11-digit order numbers starting 010 (rare), placeholders `010-0000-0000`, `010-1234-5678` → hide. `2026010000012345` is refused by the edge check [T].
Samples: `010-0000-1234`, `01000001234`, `010 0000 1234`, `+82 10-0000-1234`, `010.0000.1234` [T]. That no subscriber has 010-0xxx is [K] (one wiki says 010-0XX is a satellite service [S]).

### 6.3 Landlines and others
```
\(?(02|03[1-3]|04[1-4]|05[1-5]|06[1-4])\)? ?[-.)]? ?([0-9]{3,4}) ?[-.] ?([0-9]{4})
(070|050[0-9]?) ?[-.] ?([0-9]{3,4}) ?[-.] ?([0-9]{4})
```
Area list [K; 02, 031, 051, 064 also S]; 9 to 11 digits with the 0 [S: Wikipedia]. Demand a separator: bare `0310001234` is not reported unless a label (전화, 연락처, ☎, Tel) is near. 080, 15xx-, 16xx-, 18xx- are companies: leave out.
**False hits**: the school's own numbers, in every 가정통신문 and at the foot of every 공문 (`전화번호 (031)000-1234 / 팩스번호 …`). Lessen: near 교무실, 행정실, 보건실, 급식실, 팩스, FAX, 전송, 대표, 문의, 담당 → "기관 번호로 보임", folded away; a list "우리 학교 번호" that the person fills by clicking "이 번호는 괜찮음"; the same number in three or more files → offer that. `02-2026-0305` matches [T]: hide if digits read as a date and no label.
Samples: `02-000-1234`, `(031) 000-1234`, `031)000-1234`, `070-0000-1234`, `0505-000-1234`.

### 6.4 이메일
`[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,24}` with Hangul allowed right behind [T]. False hits: the school's and offices' addresses (`…go.kr`, `…@korea.kr`, `sen.go.kr`) → "기관 주소로 보임"; `…es.kr/.ms.kr/.hs.kr` may be pupils' accounts: keep. Sample: `haneul@example.com` (reserved domain).

### 6.5 여권번호
`[MSRODG][0-9]{8}` or `[MSRODG][0-9]{3}[A-Z][0-9]{4}`. New form `M123A4567` since 2021-12-21 [S: 강남구청]; letters M S R O D [S: Microsoft Purview], G is [K]. No check digit is used. Product and document codes look alike: report only with a label (여권, passport) in the line or column. Samples: `M00000000`, `M000A0000`.

### 6.6 운전면허번호
`(1[1-9]|2[0-68]) ?- ?([0-9]{2}) ?- ?([0-9]{6}) ?- ?([0-9]{2})`. 12 digits (10 also exist) and no check digit according to Microsoft Purview [S]; the region numbers 11 to 26 and 28 are [K], not confirmed. With hyphens 2-2-6-2 the form is rare: 확인 필요, with a label 확실. Without hyphens only with a label. Old form with a region word (`서울 00-000000-00`) [K]: only with a label. Sample: `11-00-000000-00`.

### 6.7 카드번호
Four groups of four with the same separator (space, `-`) or none, first digit 2 to 6 or 9 (9 = domestic cards [K]); Amex 4-6-5 starting 34/37. Luhn must pass. In code: match `[0-9]{4}[ -]?…`, compare separators, run Luhn. A random number passes Luhn in 1 of 10: 16 bare digits without a label (카드, card) → 확인 필요. Sample: `4111-1111-1111-1111` (the well-known test number) passes, `4111111111111112` fails [T].

### 6.8 계좌번호
No common form. 국민 14 digits, 신한 12 appear in an article [S: dailian 1360170]; others were not found; 10 to 14 digits in 2 to 4 groups is [K]. There is no common check rule [S: banks each have their own]. So **only with a label** in the line or column: 계좌, 입금, 예금주, 통장, or a bank name (국민, 농협, 신한, 우리, 하나, 기업, 카카오뱅크, 토스뱅크, 케이뱅크, 새마을금고, 신협, 우체국, 수협, 대구/iM, 부산, 광주, 전북, 경남, 제주, SC제일, 씨티).
`[0-9]{2,6}(-[0-9]{2,7}){1,3}` or `[0-9]{10,14}`, 10 to 14 digits in all; refuse what is a phone, a date (`2026-03-02` matches the form [T]; it has 8 digits), a 사업자등록번호 (3-2-5). 우리 and 하나 are also common words: demand `은행` after them, or 계좌/입금 near. Sample: `000-00-0000-000` with `예금주 김하늘`.

### 6.9 주소
```
[가-힣]{1,10}(시|군|구) +([가-힣0-9]{1,10}(읍|면) +)?[가-힣0-9·]{1,15}(로|길) ?(지하 ?)?[0-9]{1,4}(-[0-9]{1,4})?
```
Road form; lot form `…동|리 123-4번지`. `새로 12`, `앞으로 3명` are refused [T]. Flat number (`101동 1203호`) near → 확실. False hits: the school's own address, museums for outings, 공문 foot (`우 00000`) → near 오시는 길, 장소, 주소 of the foot → 기관. Samples: `가나시 다라구 마바로 12, 101동 101호`.

### 6.10 생년월일
`((19|20)[0-9]{2}) ?[-./년] ?(0?[1-9]|1[0-2]) ?[-./월] ?(3[01]|[12][0-9]|0?[1-9]) ?[.일]?`. Every document is full of dates, so ONLY: label (생년월일, 생일, 출생, `년생`) near, a column with that header, or ≥ 5 dates in one column that lie 5 to 20 years back beside names. Six digits `140305` and eight `20140305`: only in such a column. Sample: `2099. 12. 31.` with today = 2100-01-01.

### 6.11 건강과 그 밖의 민감정보
The law lists 건강 among 민감정보 (제23조) with a stricter rule [S: easylaw/wikidocs; K for the list: 사상·신념, 노조·정당, 정치적 견해, 건강, 성생활; 시행령 제18조: 유전정보, 범죄경력, 생체인식, 인종·민족].
Words (data file): 알레르기, 천식, 아토피, 당뇨, 뇌전증, 간질, 심장, 복용, 투약, 진단, 진단서, 병명, 장애, 특수교육대상, ADHD, 우울, 불안, 자해, 자살, 상담, 정서행동, 관심군, 학교폭력, 학폭, 가해, 피해, 아동학대, 기초생활수급, 차상위, 한부모, 다문화, 교육급여, 내신등급, 성적.
(The last third is not "민감정보" in the law's sense but what hurts a child most. Call the group "민감할 수 있는 내용".) Words alone hit every 보건 letter and curriculum: count only when a **pupil's name stands in the same row, line or within about 50 characters**. Grade 확인 필요 at best.

### 6.12 Pupils' names
From the chosen class lists by section 4. Advice: three or more different names in one file = "명단으로 보임", a stronger sign than any single hit. Without a list, a column headed 성명/이름/학생명 with 2 to 5 Hangul letters per cell → "이름이 든 표".

### 6.13 Where school leaks come from
- A 2024 case in Jeju: a homeroom teacher put an Excel file in the class chat; a **hidden sheet** held names, classes and 내신등급 of all third-years [S: boannews 127774]. In May 2026 the ministry sent an Excel file where a hidden sheet with names and mobile numbers lacked its password [S: korea.kr 148929612; date unsure].
- The commission's 『홈페이지 개인정보 노출방지 안내서』 has a part on Excel functions that expose data [S].
So T4 must look INTO hidden sheets, hidden rows and columns, comments and, if it can, document properties, and **say "숨긴 시트에 있음"**. This needs the M3-08 reader to hand over a place (sheet name, hidden or not; page; slide notes), not just text. This is the most valuable single thing in T4.
Also: text in pictures, scans, charts' embedded tables and files with a password cannot be looked into: list these files as "살펴보지 못함", never as clean. End text: "찾지 못했습니다" and not "개인정보가 없습니다".

### 6.14 General false hits in schools
공문 numbers (`○○초등학교-1234`, `교육과정과-00000 (2026. 3. 5.)`), 학교 code, 사업자등록번호 (3-2-5), 법인등록번호, amounts (`1,234,000원`), ISBN `979-11-…`, class times, 성취기준 (`[4국01-02]`), phone numbers of offices. The edge check and labels take most of these [K]; not measured on a real collection.

---

## 7. What the rules say about reporting and keeping

- 고유식별정보 = 주민등록번호, 여권번호, 운전면허번호, 외국인등록번호 (개인정보 보호법 제24조, 시행령 제19조); 주민등록번호 may be handled only where the law says so, consent is not enough (제24조의2) [S: easylaw; K for the consent part].
- A leak of 1,000 people or more, or of 민감/고유식별정보 of anyone, or by illegal access is to be reported within 72 hours (시행령 제40조) [S: itwiki, easylaw]. One school document says one person is enough to report to the office above and the ministry [S: 서울시교육청/gnu]. Do not put legal thresholds in the app: say "학교 개인정보 보호 담당자에게 알리세요".

---

## 8. Pupils' data and AI services: what may be said truthfully

- Ministry of Education and 과학기술정보통신부 announced 『학교에서의 안전한 생성형 AI 활용 가이드』 on 2026-12-29, for 초등학생, 중·고등학생 and **교사**, given out from 2026-12-30. By the press: do not enter names, 학번, contacts, addresses, faces, 성적, 상담 내용; what is entered may be stored and used for training; the teachers' part also has a rule against entering personal data, and says that grades, 학교생활기록 and 상담 are judged by the teacher, AI only assisting [S: mt.co.kr 2026122909371278363, newsis NISX20261229_0003927230, etnews 20261229000198, khan 202612291222001]. Nobody here read the guide itself; the list of items is reported for the pupils' parts, for the teachers' part only the principle.
- 경기도교육청's teacher guide (Feb 2025) says to use a 가명 in place of personal data [S: goe.go.kr PDF].
- 국가정보원 has 「챗GPT 등 생성형 AI 활용 보안 가이드라인」 (June 2023) for public bodies, revised as an AI 보안 가이드북 with settings for ChatGPT, Claude and Gemini [S: cio.com 4103809]. The sentence forbidding 비공개 정보 and 개인정보 is widely known [K]; its text was not seen.
- 개인정보보호위원회's 안내서 (2025-08-06) treats linking a commercial service by API as a type of its own, with access control and filters for what goes in and out [S: shinkim 2941]. It is for organisations that build services.
- 학교생활기록부: AI text may not be entered as it is; polishing is allowed [S: a blog and press on the 2026 기재요령; original not seen].

**Wording for the app** (no claim beyond the above):

> 학생의 이름, 학번, 연락처, 성적, 상담 내용 같은 개인정보는 AI 서비스에 넣지 않는 것이 교육부 안내의 원칙입니다. 이 앱은 명렬표에 있는 이름을 바꾸어 보내지만, 명렬표에 없는 이름이나 내용으로 학생을 알아볼 수 있는 경우까지 막지는 못합니다. 보내기 전에 내용을 직접 확인하고, 학교와 교육청의 지침을 따르세요.

Also true and worth one line: the text goes to a company's servers, which may be abroad. Do not say what the company does with it in the app's own words; link its terms. Do not say "교육부가 허용한 방법" or "지침을 지킵니다".
Advice: when a document has 민감할 수 있는 내용 (6.11) or a 고유식별정보, show a second, stronger question before sending; sure hits of 6.1, 6.5, 6.6 are replaced with no way to switch that off in the first stage.

---

## 9. What teachers would expect beyond the decisions [K, Advice]

**T2, a folder for each pupil**
- Two digits always (`01 김하늘`), else 10 sorts before 2. Pattern with a preview: `{번호} {이름}`, `{번호}_{이름}`, `{학번} {이름}`, `{이름}`.
- Run again after a transfer: make only what is missing, never touch what is there. A folder `1 김하늘` or `01_김하늘` already there is the same pupil: say so and do not make a second.
- The same subfolders in each (`1학기/국어`, `수행평가`), and/or a copy of one file in each (학습지 → `01 김하늘/학습지.hwp`), with the pupil's name added to it if wished. This is the next thing everybody asks after folders.
- Choose pupils (결번 and 전출 are out), and groups: folders per 모둠.
- The reverse: gather all files of one kind out of the pupils' folders into one, with name in front.
- Names from abroad and aliases may hold characters that Windows does not take, or end in a dot: use the existing check (crates/rf-jobs/src/preflight.rs) [R].
- One undo takes all away, but only folders that are still empty.

**T3, collecting**
- The order of the class list, not of the files, and a row for every pupil: 냈음 / 안 냄 / 여러 개 / 확인 필요; above it counts `27명 중 24명`.
- Copy in two forms: the names of those missing as a line (`3 이바다, 7 최솔`), and a **column of O/X in the order of the list** with blanks for 결번, to paste into a spreadsheet. With numbers only as a choice: a list for the whole class chat should show no names.
- Mark pupils as 제외 (결석, 전출, 특수 다른 과제) for this task.
- Assign by dragging or choosing a pupil for a file; the choice holds for this folder when opened again.
- Files in subfolders and in one level of pupils' folders; **ZIP files handed in** count as one file.
- Time of handing in: a file's date changes by download and copying. Show it, never call something late.
- Look again when new files come in (the panel is watched already or a button "다시 확인").
- Files of other classes in the same folder: several lists at once (전담, 중·고 교과교사 have 5 to 10 classes). Result per class. For middle and high schools this is the normal case, not an extra.
- Renaming: target `번호 이름 과제명`, separators to choose; several of one pupil get `(2)` or `_2`; those to check are left out until settled; the extension stays. The old name must be seen in the preview because pupils' own titles can hold meaning.
- 한글 and Office keep a file locked while it is open: renaming it then fails, and the error must name the file.

**What the existing rename part lacks for this** [R]: the rules take only values of the file itself: `Variable::ALL` has 14 (crates/rf-rename/src/template.rs:46), and `Item` has no room for a pupil (crates/rf-rename/src/apply.rs:22-34). So either ready new names are handed to the rename window and job, or variables for number, name and class are added. The first also serves the AI's names from contents (M3-08): one way in for both.

**T4**: runs on a selection, right-click "공유하기 전에 개인정보 찾기"; result per file with a place and a hidden middle (`991231-3******`), never the full number in lists, logs or exports; opens the file; lets one say "괜찮음". No automatic blanking inside documents in 1.0.

---

## 10. To ask a teacher, or still unsure
1. Real column order of a class list exported from 나이스 in 2026/27 (header row and one invented row are enough). Nothing found.
2. What file names 하이클래스, 클래스팅 and Google Classroom downloads really have. Form for Classroom copies differs between sources.
3. Does the school number girls from 51 or the like? Are numbers of pupils who left given again? No rule text found.
4. Foreigners' numbers after Oct 2020: random or with check digit? Not found.
5. The ministry's own statement that the check digit ended: not found, only developers' experience.
6. Licence region numbers, bank account forms, letters of passports beyond M S R O D: knowledge or second hand.
7. Wording of the teachers' guide of 2026-12-30 and of the NIS guide: read the originals before the warning's first sentence is final ("교육부 안내의 원칙" rests on press reports). If this cannot be done: write "개인정보를 AI 서비스에 넣지 않도록 안내하고 있습니다" without naming items.
8. Patterns were run on invented samples only; the rate of false hits in real school documents is unknown.

---

## 11. Sources (found by search; not opened unless marked)
- AI guide for schools: https://www.mt.co.kr/tech/2026/12/29/2026122909371278363 · https://www.newsis.com/view/NISX20261229_0003927230 · https://www.etnews.com/20261229000198 · https://www.khan.co.kr/article/202612291222001 · https://www.fnnews.com/news/202612291526373234
- 경기도교육청 teacher guide: https://www.goe.go.kr/resource/old/BBSMSTR_000000000126/BBS_202502240135524570.pdf
- NIS: https://www.cio.com/article/4103809/ · 2023 text: https://files-scs.pstatic.net/2024/12/02/Rm7SaIFUXG/ (PDF)
- 개인정보위 안내서: https://www.kisa.or.kr/2060301/form?postSeq=41 · https://www.shinkim.com/kor/media/newsletter/2941
- 학교생활기록부 and AI: https://findskill.ai/ko/blog/ (blog) · https://hangyo.com/mobile/article.html?no=110574
- 주민등록번호: https://www.korea.kr/briefing/policyBriefingView.do?newsId=148836931 · https://en.wikipedia.org/wiki/Resident_registration_number · https://helpdesk.heumtax.com/31193e52-b397-4e89-95b2-8d14f639b342 · https://okky.kr/questions/1402923 · https://insahelper.com/customer/board/read/notice/150 · code, OPENED: https://gist.github.com/gracefullight/332eb8102bca4b8ab840ec47f6a6d3d6
- Passport: https://www.gangnam.go.kr/contents/center_minwon/1/view.do?mid=ID03_030701 · https://learn.microsoft.com/purview/sit-defn-south-korea-passport-number
- Licence: https://learn.microsoft.com/en-us/purview/sit-defn-south-korea-drivers-license-number
- Phones: https://en.wikipedia.org/wiki/Telephone_numbers_in_South_Korea
- Accounts: https://www.dailian.co.kr/news/view/1360170
- Names: https://www.lawtimes.co.kr/news/209125 · https://www.fnnews.com/news/202507090655316630 · https://star.moe.go.kr/web/contents/m30103.do?id=113818&schM=view · https://www.korea.kr/news/policyNewsView.do?newsId=148933140
- Law: https://www.easylaw.go.kr/CSA/template/hwp/csm/1257/2-3-2-7/parsed/content.view.html · https://itwiki.kr/w/개인정보 보호법 시행령 제40조 · https://www.sen.go.kr/resources/www/data/infoprotect_3_14.pdf
- Leaks: https://m.boannews.com/html/detail.html?idx=127774 · https://www.korea.kr/briefing/actuallyView.do?newsId=148929612
- Classroom: https://alicekeeler.com/2015/11/19/google-classroom-stop-being-a-slave-to-the-copy-machine/ · https://www.alphr.com/google-classroom-how-to-make-a-copy-for-each-student/
- File names: https://thinkyou.co.kr/info_room/7245/
