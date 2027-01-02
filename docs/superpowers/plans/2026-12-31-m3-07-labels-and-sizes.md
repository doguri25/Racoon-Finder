# M3-07: 라벨과 태그, 폴더 크기, 디스크 사용량 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

저장소에서의 자리: `docs/superpowers/plans/2026-12-31-m3-07-labels-and-sizes.md`

**Goal:** 파일과 폴더에 색 라벨과 태그를 붙이고, 그것으로 거르고 찾고 모아 본다. 앱 안에서 옮기거나 이름을 바꾸면 따라간다. 크기 열에는 폴더의 크기와 비율 막대가 저절로 나오고, 무엇이 디스크를 채웠는지 네모 그림으로 보고 들어간다(META-01·02·03·06·07).

**Architecture:**
- **라벨과 태그를 함께 "스티커"라고 부른다(코드의 이름).** `Signs`, `marks`, `tag`, `Entry.label`은 이미 다른 뜻으로 쓰인다. 화면의 말은 언제나 라벨과 태그다.
- **저장소는 `rf-ui`의 새 모듈 `stickers`다.** 순수한 데이터이고 메모리에 다 있다. 파일은 한 줄에 하나씩 쓰는 글 파일 하나다. 디스크를 묻는 일(볼륨의 ID, 파일 ID)은 모두 `loader`의 일꾼이 하고 답만 준다.
- **폴더를 세는 것은 `rf-ui`의 새 모듈 `counting`이다.** 지금 `properties.rs`에 있는 `Walk`를 옮겨 속성 창, 미리 보기, 크기 열, 디스크 사용량이 함께 쓴다.
- **디스크 사용량은 창 하나다.** 중복 찾기 창과 같은 꼴이다. 순수한 상태(`usage.rs`), 컨트롤러(`controller/usage.rs`), 창(`usage-window.slint`).

**Tech Stack:** 이미 있는 것뿐이다. `rf-ui`가 `serde_json`(rf-jobs, rf-ledger와 같은 판)을 더 쓴다. SQLite는 쓰지 않는다.

**Spec:** docs/PRD.md 5.14의 META-01, 02, 03, 06, 07. META-08은 있다. META-04(Finder 태그와 맞추기), META-05(자동 라벨 규칙), META-09(메타데이터 편집)는 넣지 않는다.

## 이 계획의 결정 (사용자가 맡긴 것)

### 붙이기

- **라벨은 하나, 태그는 여럿이다.** 라벨은 빨강, 주황, 노랑, 초록, 파랑, 보라, 회색의 7색이다. 이름을 붙일 수 있고("빨강" → "중요"), 비워 두면 색의 이름이다. 파일에는 번호가 아니라 색의 이름으로 남긴다. Finder의 번호와 순서가 달라 뒤에 헷갈리지 않게 한다.
- **붙이는 길 셋.** 항목 메뉴의 `라벨과 태그 ▸`, 키, 사이드바의 라벨로 끌어 놓기. 메뉴는 한 줄이다. 두 줄로 나누면 가장 작은 창(900×560)에서 메뉴가 넘칠 수 있다. 그 안에 일곱 라벨(색 네모, 이름, 키, 체크), 라벨 떼기, 태그 달기…, 많이 쓴 태그 다섯(체크), 라벨 이름 바꾸기…가 있다.
- **키.** Ctrl+1~7(macOS ⌃1~⌃7)이 라벨, Ctrl+0(⌃0)이 라벨 떼기, Ctrl+8(⌃8)이 태그 달기…다. 고른 것 모두에 이미 그 라벨이 있으면 뗀다. ⌘1~3은 보기 방식이 쓰고 있어 macOS도 ⌃를 쓴다.
- **태그 창.** 붙은 태그가 칩으로 보이고, 치면 있던 태그가 아래에 나온다. Enter가 더하고, 빈 칸에서 Enter가 확인이다. 한글을 조합하는 중의 Enter는 글자만 끝낸다. 여러 항목을 골랐을 때 일부에만 있는 태그는 흐린 칩에 "일부"라고 쓰고, 누르면 모두에 붙는다. 확인 한 번이 되돌리기 하나다.
- **태그의 이름.** 50자까지, 앞의 `#`과 앞뒤 빈칸은 뗀다. 쉼표는 태그를 나눈다. 대소문자와 풀어진 자모만 다르면 한 태그이고, 처음 쓴 꼴로 보인다. 항목 하나에 50개, 모두 1,000가지까지다.
- **붙일 수 있는 것은 디스크의 파일과 폴더다**(네트워크 폴더도 된다). 압축 파일 안, 휴지통, 내 PC의 드라이브에서는 메뉴가 흐리고, 키는 상태 표시줄에 까닭을 한 문장으로 알린다. 모두 10만 개까지이고, 넘으면 붙이지 않고 알린다.

### 보이기

- **이름 뒤의 색 띠.** 라벨이 있는 행은 이름 뒤에 그 색이 옅게 깔린다. 양쪽으로 6px 넓고 모서리가 둥글다. 이름의 자리와 글자색은 그대로다. 빛의 테마에서는 오른쪽으로 갈수록 스러진다. 행 전체를 칠하지 않는 까닭은 선택 띠와 섞이지 않게 하려는 것이다.
- **색만으로 말하지 않는다.** 이름 다음에 둥글지 않은 작은 네모(10px)가 같은 색으로 온다. Finder 태그는 지금처럼 동그라미이고 읽기만 한다. 화면 읽기 프로그램은 "라벨 중요, 태그 여행"이라고 읽는다. 고른 행은 띠 없이 네모만 보인다. 높은 대비에서는 띠가 없고, 테두리 있는 네모(14px) 안에 라벨의 번호(1~7)를 쓴다.
- **띠의 진하기는 앱이 정한다.** 밝은 테마 0.28, `dark.toml` 0.32, 어두운 빛의 테마 0.20에서 시작해, 일곱 색 모두에서 이름의 대비가 4.5:1이 될 때까지 0.02씩 낮춘다. 그래서 사용자가 만든 테마에서도 이름이 읽힌다. 테마 파일에 새 키는 없다. 색은 `theme.slint`에 있는 `tag-*`를 그대로 쓴다.
- **열 둘.** 라벨, 태그 열이 있고 처음에는 숨어 있다. 태그 열이 숨어 있으면 태그가 있는 행의 이름 뒤에 작은 꼬리표 그림이 온다.
- **정렬.** 라벨은 빨강부터 회색까지, 태그는 이름 순이고, 없는 것은 어느 방향이든 맨 뒤다. 라벨 순으로 보는 중에 라벨을 바꾼 행은 그 자리에 있다가, 다시 읽거나 열머리를 누르면 제자리로 간다. 누른 행이 손 밑에서 달아나지 않게 한다.

### 모아 보고 찾기

- **사이드바의 "라벨과 태그".** 쓰고 있는 라벨과, 많이 쓴 태그 15개가 이름 순으로 보인다. 쓰는 것이 없으면 머리도 없다. 접을 수 있다. 누르면 그것이 붙은 항목이 어느 폴더에 있든 한 목록에 나온다. 목록은 모음과 같이 움직인다.
- **거기서 Delete는 라벨이나 태그만 뗀다.** 원본은 그대로다. 원본을 지우는 길은 모음처럼 `원본을 휴지통으로 보내기`다. 사이드바의 메뉴에는 열기, 이름 바꾸기…, 모두에서 떼기…(몇 개인지 묻는다)가 있다. 태그를 이미 있는 이름으로 바꾸면 둘이 합쳐진다고 먼저 말한다.
- **거르기.** 필터 상자의 ▾ 메뉴에 `라벨·태그로 거르기 ▸`가 생긴다. 맨 위는 `라벨이나 태그가 있는 것 모두`이고, 그 아래에 이 폴더에 있는 것만 개수와 함께 나온다. 여럿을 고르면 그중 하나라도 있는 것이 보이고, 상자에 쓴 글과는 둘 다 맞는 것이 보인다. 고른 것은 상자 옆에 칩으로 보이고, 상태 표시줄도 말한다. Esc는 글과 함께 지운다. 상자에 `#`으로 쓰는 문법은 두지 않는다. `#1.jpg` 같은 이름과 빈칸이 있는 태그를 가를 수 없다.
- **찾기 창에 한 줄.** 라벨(아무거나, 있는 것 모두, 일곱 가지)과 태그(쉼표로 여럿, 모두 있어야 한다)가 다른 조건과 함께 든다. 이 조건이 있으면 디스크를 훑지 않는다. 붙은 곳을 이미 알고 있으므로 그것만 본다.

### 어디에 남기고 어떻게 따라가는가

- **SQLite 대신 글 파일 하나다.** `labels.jsonl`이 앱의 데이터 폴더에 있다. 까닭은 넷이다. SQLite는 C를 컴파일해야 하고(M3-06의 "순수 Rust 크레이트만"에 어긋난다), 데이터 폴더를 쓰는 앱은 언제나 하나이고, 10만 개(어림잡아 20 MB)를 메모리에 다 들 수 있고, 망가졌을 때 사람이 읽고 고칠 수 있다. PRD의 다섯 곳을 고친다.
- **경로가 먼저이고 파일 ID가 다음이다.** 그 자리에 있는 파일이 임자다. 문서 프로그램은 새 파일을 쓰고 이름을 바꿔치기하므로, ID를 앞세우면 저장할 때마다 라벨을 잃는다. ID는 그 자리에 없을 때만 쓴다.
- **앱 안에서.** 이동과 이름 바꾸기는 폴더째로 따라간다. 복사본, 압축, 풀기, 바꾸기의 결과는 라벨 없이 시작한다. 덮어쓴 자리에는 온 파일의 것이 있으면 그것이, 없으면 그 자리의 것이 남는다. 휴지통에 가면 숨겨 두었다가 되돌리거나 복원하면 돌아온다. 영구 삭제와 휴지통 비우기는 지운다.
- **앱 밖에서.** 폴더를 열 때 그 목록에, 자리를 잃은 스티커와 만든 시각이 같은 파일이 있으면 그 파일 하나만 열어 ID를 본다. 둘 다 같고 옛 자리에 아무것도 없으면 옮겨 준다. 폴더째 옮겨진 것은 그 폴더를 열 때 찾는다. 라벨 보기에 없는 항목이 있으면 그것이 있던 폴더를 한 번 읽어, 그 자리에서 이름만 바뀐 것을 찾는다. 디스크 전체를 ID로 뒤지지는 않는다.
- **경로로만 아는 곳.** 네트워크, FAT, exFAT, FUSE는 파일 ID가 바뀌거나 다시 쓰이므로 경로만 본다. 앱 안의 이동은 여기서도 따라간다.
- **디스크마다 따로다.** 자리는 디스크의 ID와 그 안의 경로로 남긴다. USB의 글자가 E:에서 F:로 바뀌어도 라벨이 있고, 같은 E:에 다른 USB를 꽂으면 앞의 것이 보이지 않는다.
- **되돌리기.** 붙이고 떼는 것마다 Ctrl+Z가 된다. 모음과 파일 작업과 한 줄로 선다. 그사이 다른 라벨이 된 자리는 건드리지 않는다. 태그의 이름 바꾸기와 모두에서 떼기도 한 번에 되돌린다. 라벨의 이름을 바꾼 것은 되돌리지 않는다(다시 바꾸면 된다).
- **망가진 파일.** 읽지 못한 줄은 건너뛰고, 파일을 `.bak` 사본으로 남기고, 한 번 알린다. 그날 처음 쓰기 전의 파일은 `labels.old.jsonl`로 남는다. 더 새 앱이 쓴 형식이면 읽지도 쓰지도 않고 까닭을 알린다.

### 폴더 크기

- **저절로 센다.** 이 컴퓨터의 디스크에서는 폴더를 열면 화면에 보이는 폴더부터 뒤에서 센다. 네트워크는 부를 때만 센다. `로컬 드라이브만`(처음), `어디서나`, `하지 않음`에서 고른다. 절전 중에는 저절로 세지 않는다.
- **칸이 말하는 것.** 세지 않았으면 비고, 세는 중이면 `…`, 다 셌으면 `1.2 GB`, 읽지 못한 곳이 있거나 멈췄으면 `1.2 GB+`다(화면 읽기 프로그램은 "1.2 GB 이상"). 다시 셀 때는 옛 값이 흐리게 있다가 바뀐다.
- **방해하지 않는다.** 목록이 나오고 0.3초 뒤에 시작한다. 앱 전체에서 둘, 디스크 하나에 하나만 센다. 폴더 하나에 30초, 한 번 방문에 3분을 넘으면 `+`로 멈춘다. 파일 작업이 도는 동안 쉬고, 떠나거나 숨거나 꺼낼 때 멈춘다. 손으로 시킨 것은 쉬지 않고 시간의 한도도 없다. 상태 표시줄에 "폴더 크기 계산 중 3/12 · 멈추기"가 보인다.
- **묻는 창을 띄우지 않는다.** macOS는 데스크탑, 문서, 다운로드, iCloud Drive, 사진 보관함, 다른 앱의 자료를 처음 읽을 때 사용자에게 묻는다. 저절로 세는 일은 전체 디스크 접근이 없으면 이런 폴더에 들어가지 않고 `+`를 붙인다. 사용자가 그 폴더를 열었으면 그 안은 센다. 손으로 시키면 들어가고, 그때는 OS가 물을 수 있다.
- **기억.** 앱이 켜져 있는 동안 5만 폴더까지, 센 폴더에서 네 단계 아래까지다. 파일로 남기지 않는다. 작업이 건드린 폴더와 그 위, 바뀌었다고 알려 온 폴더, F5는 낡은 것이 되고, 5분이 지난 것도 다시 들어가면 센다. 끊임없이 바뀌는 폴더라도 1분에 한 번만 다시 센다.
- **크기로 정렬.** 세는 동안에는 순서를 바꾸지 않고, 처음 다 끝났을 때 한 번 놓는다. 그 뒤에 다시 센 값은 순서를 바꾸지 않고, 다시 읽거나 열머리를 누르면 놓는다. 모르는 폴더는 폴더들의 맨 뒤다.
- **부르는 길.** 크기 열머리의 메뉴와 보기 ▸ 열에 `폴더 크기 ▸`(자동 계산 셋, 고른 폴더 계산, 이 목록 다시 계산, 계산 멈추기, 막대 보이기). 항목 메뉴에는 넣지 않는다. 속성이 이미 센다.
- **아직 내려받지 않은 클라우드 파일은 내려받지 않는다.** 온라인에만 있는 파일도 크기는 더한다(속성 창과 같다). 온라인에만 있는 폴더는 들어가지 않고 `+`를 붙인다.

### 막대와 디스크 사용량

- **막대.** 크기 칸의 아래에 3px 막대가 있다. 사이드바의 드라이브 막대와 같은 모양이다. 길이는 그 목록에서 가장 큰 항목에 견준 비율이다. 폴더를 다 센 뒤에 한 번에 나온다.
- **빛의 꼬리가 있는 네 테마(반딧불, 새벽, 심해, 이슬)에서는 꼬리가 그 일을 한다.** 폴더에도 꼬리가 생기고 막대는 꺼져 있다. 같은 말을 두 번 하지 않는다. 막대를 켜면 꼬리를 끈다. 다른 테마에서는 막대가 켜져 있다.
- **디스크 사용량을 여는 길.** 사이드바와 내 PC의 드라이브 메뉴, 폴더의 빈 곳 메뉴, 보기 ▸ 배치. 새 키는 없다.
- **네모 그림과 목록이 나란히 있다.** 한 번에 한 단계만 보인다. 큰 것 60개가 네모이고 나머지는 "그 밖 N개" 하나다. 네모 안에 이름, 크기, 비율을 쓴다. 폴더 네모를 누르면 들어가고, 위의 경로나 Backspace로 올라온다. 겹겹의 작은 네모를 그리지 않는 까닭은 이름을 읽을 수 없고 무엇을 누르는지 알 수 없기 때문이다.
- **색은 많이 차지한 종류의 색이다**(그림, 동영상, 소리, 문서, 코드, 압축, 그 밖). 색 이름표가 아래에 있고, 목록에도 종류를 글로 쓴다.
- **여기서는 지우지 않는다.** `패널에서 보기`가 활성 패널에 그 항목을 골라 보인다. 지우고 되돌리는 길을 하나로 둔다. 패널에서 지우면 창이 "내용이 바뀌었습니다. 다시 계산"을 보인다.
- **모르는 것을 말한다.** 드라이브 전체를 보면 "사용 중 412 GB 가운데 380 GB를 찾았습니다"라고 쓴다. 읽지 못한 폴더의 수와, 아직 내려받지 않은 폴더를 뺐다는 말도 있다.

## Global Constraints

- M3-04의 Global Constraints가 모두 그대로 든다. UI 스레드는 파일을 보지 않고, 디스크를 기다리지 않고, 파일을 읽거나 쓰지 않는다. 텍스트는 `i18n/{ko,en}/*.ftl`에만, 키는 `keys.rs`에만, 색은 테마 파일과 `theme.slint`에만 있다. 한글 문자열은 시험 밖의 Rust 코드에 없다. 오류의 말은 한 문장이다.
- `light.toml`, `dark.toml`, `high-contrast.toml`의 꼴은 그대로다. 테마 파일에 새 키가 없다.
- `unsafe`는 `rf-platform`과 `rf-ledger`의 뒷단에만 있다. 이 계획에는 새 `unsafe`가 없다.
- OS에 아무것도 쓰지 않는다. xattr, 대체 스트림, 레지스트리를 건드리지 않으므로 원장도 필요 없다.
- 설정의 새 키는 없으면 처음 값이고, 처음 값이면 쓰지 않는다. `SETTINGS_VERSION`은 3 그대로다.
- `labels.jsonl`은 앱의 자료다. `removal::backups`가 지우기 전에 함께 복사한다. 파일의 이름과 경로, 태그의 글은 로그에 쓰지 않는다.
- `Mount::numbers_last`의 뜻은 바꾸지 않는다. `rf-sync`와 `rf-jobs`가 기댄다.
- 제품의 이름은 새 코드에도 자료 파일에도 쓰지 않는다.
- 시험은 진짜 홈, 레지스트리, 휴지통, 네트워크를 건드리지 않는다. 디스크와 파일 ID는 시험용 답을 준다.
- 목표: 라벨을 쓰지 않는 사람에게는 아무것도 느려지지 않는다. UI 스레드는 한 번에 16 ms를 넘지 않는다. 앱의 시작은 PERF-01(400 ms), 메모리는 PERF-05, 설치 파일은 PERF-06(40 MB) 안이다.

## Review Focus

1. 라벨이 다른 파일에 붙는 길이 있는가: 같은 글자에 꽂은 다른 USB, 다시 쓰인 파일 ID, 휴지통에 보낸 뒤 같은 이름으로 만든 새 파일, 두 이름을 맞바꾼 일괄 이름 바꾸기(Task 2, 3).
2. 라벨을 잃는 길이 있는가: 쓰는 중의 정전, 더 새 앱의 파일, 읽지 못한 줄, 시작하자마자 바꾼 것, 창 둘에서 함께 바꾼 것(Task 1, 3).
3. 모음에 묻던 물음 약 50곳에서 하나를 빠뜨려, 라벨 보기의 Delete가 원본을 지우거나 붙여넣기가 엉뚱한 곳에 파일을 만드는가(Task 6).
4. 폴더를 세는 일이 파일 작업을 늦추거나, 꺼내기를 막거나, 클라우드 파일을 내려받거나, macOS의 묻는 창을 띄우거나, 답하지 않는 디스크에서 스레드를 쌓는가(Task 8, 9).
5. 10만 행의 목록에서 정렬, 거르기, 스크롤이 지금보다 느려지는가. 100만 파일의 디스크를 셀 때 메모리가 250 MB 안인가(Task 4, 9, 10).

---

## Task 1: 스티커의 저장소와 파일 (rf-ui)

**Files:**
- Create: `crates/rf-ui/src/stickers.rs`, `crates/rf-ui/src/stickers/{file,tests}.rs`, `crates/rf-ui/src/controller/stickers.rs`
- Modify: `crates/rf-ui/{Cargo.toml,src/{lib,removal,controller}.rs}`, `crates/rf-ui/i18n/{ko,en}/notices.ftl`, `docs/PRD.md`, `docs/superpowers/plans/README.md`

**Interfaces:**
```rust
// crates/rf-ui/src/stickers.rs
pub enum Label { Red, Orange, Yellow, Green, Blue, Purple, Gray }   // ALL, number() 1..=7, key() "red"
/// As it was first written; two that differ in case or form alone are one (`fold_name`).
pub struct Tag(Arc<str>);
pub enum BadTag { Empty, TooLong }
impl Tag { pub fn new(text: &str) -> Result<Tag, BadTag>; }
pub struct Sticker { pub label: Option<Label>, pub tags: Vec<Tag> }
/// What tells a file from another that has its place now.
pub struct Proof { pub file: Option<FileId>, pub made: Option<SystemTime> }
pub struct Item { pub sticker: Sticker, pub dir: bool, pub proof: Option<Proof>, extra: Map<String, Value> }
/// The items of one folder, by their names as the disk lists them.
pub struct Folder { items: HashMap<OsString, Item> }
/// One root of one disk. `folders` are found by their way from the root (`path_key` of it), in order, so
/// that all that is below a folder is one range.
pub struct Disk { id: Option<String>, root: VPath, keeps_ids: bool, here: bool,
                  folders: BTreeMap<Arc<str>, Arc<Folder>>, trashed: Vec<Trashed> }
pub struct Change { pub label: Option<Option<Label>>, pub add: Vec<Tag>, pub drop: Vec<Tag> }
/// Items of one folder: name, and whether it is a folder.
pub struct Targets { pub folder: VPath, pub names: Vec<(OsString, bool)> }
pub struct Changed { pub items: usize, pub over: usize }

impl Stickers {
    /// Another number, another content. Clones share all they can.
    pub fn serial(&self) -> u64;
    pub fn at(&self, path: &VPath) -> Option<&Sticker>;
    pub(crate) fn folder(&self, folder: &VPath) -> Option<&Arc<Folder>>;
    pub(crate) fn below(&self, folder: &VPath) -> impl Iterator<Item = (VPath, &Item)>;
    pub fn wearing(&self, what: &Wears) -> Vec<Kept>;          // `collections::Kept`
    pub fn used(&self) -> Used;                                // how many of each label and tag
    pub fn change(&mut self, targets: &[Targets], change: &Change) -> Changed;
    pub fn label_name(&self, label: Label) -> Option<&str>;    // None: the color's own name
    pub fn name_labels(&mut self, names: [Option<String>; 7]);
}
pub enum Wears { Label(Label), Tag(Tag) }

// stickers/file.rs
pub const FILE: ConfigFile;      // "labels.jsonl", 64 MiB, in `data_dir`
pub enum Read { Whole(Stickers), Damaged { stickers: Stickers, lines: usize }, Newer }
pub(crate) fn parse(text: &str) -> Read;
pub(crate) fn to_text(stickers: &Stickers) -> String;

// controller/stickers.rs, shared by the windows as `KeptCollections` is
pub struct KeptStickers { /* Arc<Stickers>, Saver, whether it was read */ }
```

파일의 꼴(한 줄에 하나, 순서는 언제나 같다):
```
{"format":1,"labels":{"red":"중요"}}
{"disk":"NTFS 1a2b3c4d","root":"C:\\","ids":true}
{"in":"Users\\a\\문서","items":[{"n":"보고서.hwp","l":"red","t":["여행"],"f":"0a1b","c":1767139200123456789}]}
{"trash":{"in":"Users\\a","n":"옛것","d":true,"at":1767139200,"items":[…]}}
{"end":4}
```
`disk` 줄이 그 아래 줄들의 디스크다. 글자가 아닌 이름은 `n` 대신 `x`에 16진수로 쓴다. `trash`의 `items`는 휴지통에 간 것과 그 아래의 것이고, `n`은 거기서부터의 길이다(자신은 빈 글). 모르는 키는 `extra`에 들어 그대로 다시 쓰인다. 마지막 줄의 수는 그 앞의 줄 수이고, 없거나 다르면 잘린 파일이다.

- [x] **Step 1: 문서의 줄.** PRD의 META-03, 저장 구성의 표, `rf-meta` 줄, "설정 저장" 줄, SQLite의 라이선스 줄을 이 계획의 결정대로 고친다. 계획의 표에 M3-05, M3-06, M3-07의 줄을 더한다.
- [x] **Step 2: 시험.** `a_file_reads_back_as_it_was_written`(글자가 아닌 이름, 폴더, 증거, 라벨 이름), `what_a_later_version_added_stays`(모르는 키와 모르는 줄이 다시 쓰인다), `a_newer_format_is_never_written_over`, `a_broken_line_loses_that_line_alone`, `a_file_without_its_end_is_told_of`, `two_spellings_are_one_tag`(대소문자, 풀어진 자모), `a_name_is_tidied`(`#`, 빈칸, 제어 문자, 51자), `the_label_of_all_goes_when_all_have_it`, `beyond_the_most_nothing_is_added`, `a_clone_shares_the_folders`(바꾸지 않은 폴더의 `Arc`가 같다).
- [x] **Step 3: 구현.** 저장은 마지막 변경에서 1초 뒤, 계속 바뀌어도 5초 안에 `save_made_in_background`로 한다. 끝날 때 `save_within`. 저장하지 못하면 한 번 알린다(모음과 같다). 그날의 첫 저장이 옛 파일을 `labels.old.jsonl`로 복사한다. 망가졌거나 잘린 파일은 `set_aside`로 사본을 남긴다. 한 줄도 읽지 못하면 `labels.old.jsonl`을 읽는다.
- [x] **Step 4: 시작.** 파일은 창이 뜬 뒤 일꾼이 읽는다. 오기 전의 변경과 작업의 보고는 줄을 섰다가 온 뒤에 차례로 든다. 시험 `a_change_before_the_file_is_read_is_kept`. `removal::backups`가 `-labels`를 붙인 사본을 더한다. 시험 `a_backup_takes_the_labels`. 앱 실행 파일 크레이트의 정리 시험은 `labels.jsonl`과 `labels.old.jsonl`도 지워졌는지 본다.
- [x] **Step 5: 잰다.** 10만 개(폴더 1만 개, 그리고 폴더 10만 개)로 읽기, 쓰기, 복제. 복제가 8 ms를 넘으면 `folders`를 조각 256개로 나눈다.

## Task 2: 디스크와 다시 만나기 (rf-platform, rf-ui::loader)

**Files:**
- Create: `crates/rf-ui/src/stickers/{disks,meet}.rs`
- Modify: `crates/rf-platform/src/{mount,medium}.rs`, `crates/rf-ui/src/{loader.rs,loader/collected.rs,stickers.rs,controller/stickers.rs}`

**Interfaces:**
```rust
// rf_platform
impl Mount {
    /// Whether a file keeps the number it is known by from one mounting of the volume to the next: not
    /// on FAT, exFAT, a server or the file system of a program, nor on a volume that does not last.
    /// Another file may get the number once the first is gone. Another question than `numbers_last`.
    pub fn keeps_ids(&self) -> bool;
}
/// Whether `path` is on a disk of this machine: no server, no file system of a program. Asks the system.
pub fn is_local(path: &Path) -> bool;

// stickers/disks.rs
pub struct DiskSeen { pub id: Option<String>, pub root: VPath, pub keeps_ids: bool,
                      /// Roots this disk was known by that are not of it any more.
                      pub left: Vec<VPath> }
impl Stickers {
    pub fn disk_seen(&mut self, seen: &DiskSeen) -> bool;
    /// It was ejected, or does not answer: what is on it does not show until it is seen again.
    pub fn disk_gone(&mut self, root: &VPath);
    pub(crate) fn meet_them(&mut self, met: Vec<Met>) -> Vec<VPath>;     // what changed
}

// stickers/meet.rs (a worker calls it)
pub(crate) enum Met {
    Moved { from: VPath, to: VPath, proof: Proof },
    /// The place has another file by now, as after a save: the sticker stays, the proof is new.
    Renewed { path: VPath, proof: Proof },
    /// The same item, spelled otherwise by the disk.
    Respelled { from: VPath, to: VPath },
}
/// `ask` opens an item for its number; `gone` tells whether nothing is at a place.
pub(crate) fn meet(stickers: &Stickers, disk: &DiskSeen, folder: &VPath, entries: &[Entry],
                   ask: &dyn Fn(&VPath) -> Option<FileId>, gone: &dyn Fn(&VPath) -> bool) -> Vec<Met>;

// loader.rs
pub struct Snapshot(pub Arc<Stickers>);      // equal when the serials are
LoadRequest { …, pub stickers: Snapshot }
LoadEvent::Disk { generation: u64, seen: DiskSeen }
LoadEvent::Met { generation: u64, met: Vec<Met> }
impl Loader {
    /// The disk and the proof of what was just given a sticker.
    pub(crate) fn prove(&self, paths: Vec<VPath>, done: …);
    /// Steps 3 and 4 below for a list that is there already: the file of the stickers was read after it.
    pub(crate) fn meet_again(&self, generation: u64, folder: VPath, rows: Vec<Row>, stickers: Snapshot, sink: …);
}
```

- [x] **Step 1: 시험(순수한 것).** `another_stick_on_the_same_letter_shows_nothing_of_the_first`, `a_stick_under_another_letter_has_its_labels`, `two_roots_of_one_disk_stay_two`(macOS의 `/Users`와 `/Applications`는 같은 디스크의 다른 뿌리다: 옛 뿌리가 아직 그 디스크면 옮기지 않는다), `a_file_renamed_outside_is_met_by_its_number`, `a_file_moved_to_another_folder_of_the_disk_is_met`, `the_place_comes_before_the_number`(바꿔치기로 저장한 문서가 라벨을 지키고 증거가 새로워진다), `a_number_used_again_meets_nothing`(ext4는 지운 파일의 번호를 곧 다시 쓴다. 만든 시각이 다르거나 어느 쪽이든 모르면 만나지 않는다), `a_disk_without_lasting_numbers_goes_by_the_path`, `an_item_still_there_is_not_taken_from_its_place`(하드 링크, 복사).
- [x] **Step 2: `rf-platform`.** `keeps_ids`는 파일 시스템의 이름으로 가른다. Windows는 NTFS와 ReFS, macOS는 APFS와 HFS+, Linux는 지금의 `numbers_last`가 참이고 네트워크가 아니며 `lasts`인 것이다. 모르는 것은 거짓이다. 네트워크 드라이브는 파일 시스템이 NTFS라고 말해도 거짓이다(드라이브의 종류로 먼저 가른다). 시험 `the_file_systems_that_keep_their_numbers`, `a_server_that_says_ntfs_goes_by_the_path`.
- [x] **Step 3: 목록의 일꾼.** 순서는 이렇다. (1) 저장소가 비었으면 아무것도 하지 않는다. (2) `Listed`를 먼저 보낸다. (3) 이 폴더나 그 아래에 스티커가 있거나, 만든 시각이 같은 행이 있을 때만 `Mount::of`를 묻고 `Disk`를 보낸다. 여러 폴더의 목록(평면 보기, 찾기, 모음)은 스티커가 있는 뿌리마다 한 번 묻는다. `Mount`의 뿌리는 확장 길이 꼴(`\\?\`)을 벗겨 `VPath`로 든다. (4) 잃은 스티커와 만든 시각이 같은 행과, 스티커가 있는데 만든 시각이 달라진 행(바꿔치기로 저장한 문서)만 `file_identity`로 연다. 한 목록에 1,000개까지다. 만든 시각의 색인은 저장소의 `serial`마다 일꾼이 한 번 만든다. 시험 `a_folder_without_stickers_asks_the_disk_nothing`(물은 횟수 0).
  확인된 디스크(`here`)의 스티커만 보이고, 따라가고, 거르기에 든다. 앱을 켠 뒤 처음 연 폴더에서는 `Listed` 바로 다음에 라벨이 온다. 저장소의 파일이 목록보다 늦게 오면 이미 나온 목록에 `meet_again`을 부른다. 시험 `labels_read_after_the_first_list_show_in_it`. 한 번 확인된 디스크는 꺼내거나 같은 뿌리에서 다른 디스크를 볼 때까지 그대로다.
- [x] **Step 4: 붙인 직후.** 스티커는 곧바로 메모리에 들고 보인다. 아는 디스크의 뿌리 아래가 아니면 ID 없는 디스크 줄에 있다가, `prove`의 답이 제 디스크로 옮긴다. 온라인에만 있는 파일은 내려받지 않는 길로만 연다. 답하지 않는 디스크는 `Asking`의 수만큼만 기다린다.

## Task 3: 작업을 따라가기와 되돌리기 (rf-ui::state)

**Files:**
- Create: `crates/rf-ui/src/stickers/{follow,past}.rs`, `crates/rf-ui/src/state/stickers.rs`, `crates/rf-ui/src/state/tests/stickers.rs`
- Modify: `crates/rf-ui/src/{collections.rs,collections/past.rs}`, `crates/rf-ui/src/state/{mod,jobs,follow,collections}.rs`

**Interfaces:**
```rust
// stickers/follow.rs
pub(crate) struct Followed { pub changed: Vec<VPath>, pub to_prove: Vec<VPath> }
impl Stickers {
    /// Only the stickers at and below what the job has touched are looked at.
    pub(crate) fn follow(&mut self, report: &JobReport) -> Followed;
}
// stickers/past.rs
pub(crate) struct Step { pub stamp: u64, pub order: HistoryOrder, pub what: Said,
                         items: Vec<(VPath, Sticker, Sticker)> }        // before, after
impl Stickers {
    pub(crate) fn step_to_undo(&self, order: HistoryOrder) -> Option<&Step>;
    pub(crate) fn step_to_redo(&self, order: HistoryOrder) -> Option<&Step>;
    /// Places that wear something else by now than the step left stay as they are.
    pub(crate) fn turn(&mut self, again: bool) -> Turned;
    pub(crate) fn forget_undone(&mut self);
}
```

- [x] **Step 1: 시험(따라가기).** `a_renamed_folder_takes_all_its_labels`, `a_move_to_another_disk_takes_them_and_asks_for_new_proof`, `two_names_exchanged_exchange_their_labels`, `a_copy_starts_without`, `the_one_that_arrives_wins_and_one_without_leaves_the_place`, `a_merged_folder_keeps_both`, `the_trash_hides_them_and_a_restore_brings_them_back`(폴더와 그 아래도), `a_new_file_at_the_old_place_has_none`, `a_restore_under_another_name_finds_them`, `deleted_for_good_is_gone`, `an_emptied_trash_forgets_them`, `an_undone_move_brings_them_back`, `a_job_that_stopped_half_way_moves_those_that_moved`, `a_job_on_another_stick_moves_no_label_of_the_first`, `what_went_into_an_archive_comes_back_with_the_undo`.
- [x] **Step 2: 구현.** 장부는 `Moved`가 읽는 것과 같은 곳에서 읽는다(`Renamed`, `RenamedMany`, `Moved`와 그 `removed_dirs`·`copied_dirs`, `moved_before`). `Moved::items`에 저장소 전체를 주지 않는다. 보고의 경로로 저장소를 찾아 그 아래의 것만 준다. 아직 확인되지 않은 디스크의 뿌리를 건드린 보고(이어 하기, 켜자마자 한 되돌리기)는 일꾼이 디스크를 먼저 묻고 나서 따라간다. 보고가 2,000개를 넘으면 일꾼이 `Snapshot`으로 짝을 만들고, 그사이 사용자가 바꾼 자리는 사용자의 것이 남는다. 압축 파일 안으로 옮긴 것도 휴지통의 것처럼 숨겨 두었다가, 되돌려 옛 자리로 오면 돌아온다. 숨겨 둔 것은 90일이 지났거나 2만 개를 넘으면 오래된 것부터 지운다.
- [x] **Step 3: 시험(되돌리기).** `labels_collections_and_jobs_are_undone_in_their_order`, `a_new_step_clears_what_both_could_redo`, `an_undo_leaves_what_was_changed_since`, `a_step_follows_a_rename`, `one_step_for_many_items`.
- [x] **Step 4: 구현.** 모음의 `Step`과 스티커의 `Step`이 앱 전체의 번호 하나(`next_generation`)를 `stamp`로 받는다. `AppState::undo`와 `redo`는 둘 가운데 `stamp`가 큰 것을 작업과 견준다. 어느 쪽이든 새 걸음은 두 곳의 "다시 실행"을 지운다. 30걸음, 그리고 모든 걸음의 항목을 합쳐 10만 개까지다. 메뉴의 되돌리기 이름은 "라벨 되돌리기", "태그 되돌리기"다.

## Task 4: 목록이 스티커를 안다 (rf-vfs, rf-ui::pane)

**Files:**
- Create: `crates/rf-ui/src/pane/worn.rs`, `crates/rf-ui/src/pane/sums.rs`(빈 꼴만: `Sums::of`는 언제나 `None`이다)
- Modify: `crates/rf-vfs/src/{sort,lib}.rs`, `crates/rf-vfs/tests/sort_filter.rs`, `crates/rf-ui/src/{pane,loader,ui_bridge,words,settings}.rs`, `crates/rf-ui/src/pane/{deep,told}.rs`, `crates/rf-ui/src/state/{view,mod,pane_menus,view_menu,compare}.rs`, `crates/rf-ui/ui/{file-list,file-head,pane,tr}.slint`

**Interfaces:**
```rust
// rf_vfs::sort: in the place of `FactsOf`
/// What an order may look at that an entry does not hold. Nothing is known by default.
pub trait Beside {
    fn facts(&self, _: &Entry) -> Option<Arc<Facts>> { None }
    fn folder_size(&self, _: &Entry) -> Option<u64> { None }
    fn label(&self, _: &Entry) -> Option<u8> { None }
    fn tags(&self, _: &Entry) -> Option<Arc<str>> { None }
}
pub enum SortKey { …, Label, Tags }          // `needs_facts` is false for both, and for Size
pub fn sort_entries_with<T: Borrow<Entry>>(entries: &mut Vec<T>, spec: &SortSpec, beside: &dyn Beside);

// pane/worn.rs
/// What the rows of a list wear, by the names of the rows: the folder's own table, or one made for a list
/// of many folders.
#[derive(Clone, Default)]
pub struct Worn { … }                        // equal when list and serial are
impl Worn { pub fn of(&self, entry: &Entry) -> Option<&Sticker>; pub fn is_empty(&self) -> bool; }

// pane.rs: goes with the rows wherever `Known` alone did (LoadRequest, SortRequest, merge_changes)
#[derive(Clone, Default)]
pub struct Aside { pub known: Known, pub worn: Worn, pub sums: Sums }      // `Sums` is filled in Task 9
impl Beside for Aside { … }

#[derive(Clone, Default, PartialEq, Eq)]
pub struct WornFilter { pub any: bool, pub labels: Vec<Label>, pub tags: Vec<Tag> }   // one of them is enough
impl Tab {
    pub fn wear(&mut self, worn: Worn) -> bool;
    pub fn worn_filter(&self) -> &WornFilter;
    pub fn set_worn_filter(&mut self, filter: WornFilter);
    pub fn worn_here(&self) -> Vec<(Wears, usize)>;       // what this list has, for the menu
}
// state/view.rs
pub enum Column { …, Label = 17, Tags = 18 }              // COUNT 19, hidden at first
```

- [x] **Step 1: 시험.** `labels_sort_by_their_order_and_none_is_last_both_ways`, `tags_sort_as_names_do`, `an_unknown_folder_size_is_last_among_folders`, `the_filter_shows_one_of_the_chosen_and_the_text_too`, `the_filter_goes_with_the_folder_as_the_text_does`, `a_label_given_under_the_filter_brings_the_row`, `a_row_labelled_stays_where_it_is`, `a_list_of_many_folders_wears_what_each_place_wears`(평면 보기, 모음), `a_settings_file_with_the_new_columns_reads_in_the_old_way`(모르는 열은 그대로 다시 쓰인다).
- [x] **Step 2: 구현.** 한 폴더의 목록은 `Arc<Folder>`를 그대로 든다. 여러 폴더의 목록은 저장소에서 그 아래의 것만 꺼내 만든다. 2,000개를 넘으면 정렬과 같이 일꾼이 만든다. 보이는 행이 달라지면 `Tab::look`이 새로워진다. 행의 스티커만 달라지면 `tell_near`로 화면의 행만 다시 그린다.
- [x] **Step 3: 열과 필터의 화면.** 새 열의 목록(`OPTIONAL`, `offered_columns`, `sort_columns`, 열머리의 자리, `ui_smoke`의 표)을 모두 고친다. 필터 상자의 메뉴, 칩(× 단추, 화면 읽기의 말 "라벨 중요로 거르는 중"), 상태 표시줄, Esc.
- [x] **Step 4: 잰다.** 10만 행의 목록을 `docs/perf`의 옛 값(목록 229 ms, 정렬 627 ms)과 견준다. 스티커가 없을 때 5%보다 느려지면 고친다.

## Task 5: 붙이고 떼기와 그 모습 (rf-ui)

**Files:**
- Create: `crates/rf-ui/src/words/stickers.rs`, `crates/rf-ui/ui/sticker-dialogs.slint`, `crates/rf-ui/i18n/{ko,en}/stickers.ftl`
- Modify: `crates/rf-ui/src/{keys,theme,ui_bridge,controller,i18n}.rs`, `crates/rf-ui/src/controller/{stickers,menus}.rs`, `crates/rf-ui/src/state/{stickers,menu,list_menus,mod}.rs`, `crates/rf-ui/ui/{app,file-list,file-grid,list-parts,menu,theme,shortcuts,icons,tr}.slint`, `crates/rf-ui/tests/ui_smoke.rs`

**Interfaces:**
```rust
// keys.rs
Command::GiveLabel(Label), Command::TakeLabelOff, Command::EditTags       // `acts_on_rows` is true
// state/stickers.rs
pub enum StickerAsk { Label(Option<Label>), Tag(Tag), EditTags, NameLabels }   // of a menu's id: "label:red", "label-off", "tag:여행", "tags", "label-names"
pub struct TagForm { pub items: usize, pub chips: Vec<(Tag, Spread)>, pub text: String, pub offers: Vec<Tag>, pub at: Option<usize> }
pub enum Spread { All, Some, Taken }        // Taken: to be taken off
impl AppState {
    pub fn sticker_ask(&mut self, side: usize, ask: StickerAsk) -> Vec<Effect>;
    pub fn tags_edited(&mut self, text: &str);
    pub fn tag_key(&mut self, key: TagKey) -> Vec<Effect>;     // Add, Back, Up, Down, Toggle(usize)
    pub fn tags_confirmed(&mut self) -> Vec<Effect>;
}
// state/menu.rs
pub struct MenuItem { …, /// A square of a label's color before the title.
                      pub swatch: Option<Label> }
// theme.rs
/// How much of a label's color lies behind a name: as much as leaves each name readable (4.5:1) with
/// each of the seven, over all that a row can lie on. 0 in high contrast.
pub fn stain_strength(tokens: &Tokens) -> f32;
```
`FileRow`에 `label: int`(0은 없음), `label-name: string`, `tag-names: string`, `tagged: bool`을 더한다. `row.tags`와 `row.dots`(Finder)는 그대로다. `Theme.stain: float`은 Rust가 넣는다(`wash`는 빛의 테마가 이미 다른 뜻으로 쓴다).

- [x] **Step 1: 시험(키와 상태).** `the_digits_give_the_labels`(세 OS), `other_keys_do_nothing`에서 Ctrl+1을 빼고 Ctrl+9를 넣는다, `a_label_all_have_comes_off`, `a_label_some_have_goes_to_all`, `nothing_is_labelled_in_an_archive_the_trash_or_on_a_drive`(까닭을 말한다), `tags_some_have_stay_unless_touched`, `the_offers_are_the_used_ones_first`, `enter_on_an_empty_field_confirms`, `a_comma_makes_two_tags`, `one_undo_for_the_dialog`.
- [x] **Step 2: 시험(화면).** `names_are_readable_on_every_stain`(번들 테마 11개와 라벨 7색: 빛의 테마는 `text_on_the_glass_is_readable_over_any_light`의 바탕 위에서, 4.5:1 이상이고 높은 대비 말고는 0.12 이상), `a_selected_row_has_the_square_and_no_stain`, `high_contrast_writes_the_number`, `a_narrow_name_keeps_the_square_and_drops_the_rest`, `a_label_is_read_aloud`, `the_item_menu_fits_the_smallest_window`(900×560, 줄이 가장 많을 때), `the_tag_dialog_takes_hangul`(조합 중의 Enter).
- [x] **Step 3: 구현.** 띠는 이름 글자의 폭에 맞춘 사각형이고 `name-text`의 뒤에 있다. 행의 높이와 이름의 자리는 1px도 바뀌지 않는다. 네모는 `RowMarks`의 맨 앞이다. 큰 아이콘 보기에서는 이름 뒤에 같은 띠와 네모가 온다. 그라데이션은 빛의 테마에서만 쓰고, 그리기가 소프트웨어일 때는 한 색이다. 메뉴가 넘치면 `모음에 담기 ▸`를 같은 하위 메뉴로 옮긴다. 1만 개를 넘게 고르면 1만 개씩 나누어 붙이고, 되돌리기는 하나다. 시험 `very_many_are_labelled_in_parts_and_undone_at_once`.
- [x] **Step 4: 창 둘.** 태그 달기, 라벨 이름 바꾸기(일곱 칸, 앞에 색 네모, 빈 칸에는 색의 이름이 흐리게). Tab과 화면 읽기의 이름, Esc, 언어를 바꾸면 말도 바뀐다. 이름은 30자까지다. 새 `stickers.ftl`은 `i18n`의 영역 목록에 든다(Task 10의 `usage.ftl`도).

## Task 6: 라벨 보기와 태그 보기, 사이드바 (rf-core, rf-ui)

**Files:**
- Create: `crates/rf-ui/src/gathered.rs`
- Modify: `crates/rf-core/src/vpath/{mod,scheme}.rs`, `crates/rf-ui/src/{collections,places,format,loader,pick,ui_bridge}.rs`, `crates/rf-ui/src/loader/collected.rs`, `crates/rf-ui/src/pane/deep.rs`, `crates/rf-ui/src/state/{address,clipboard,collections,drag,favorites,mod,outside,pack,shell,view,stickers,list_menus,sidebar,sidebar_menus}.rs`, `crates/rf-ui/src/tree.rs`, `crates/rf-ui/ui/sidebar.slint`, `crates/rf-ui/src/settings.rs`

**Interfaces:**
```rust
// rf_core
Scheme::Sticker                  // authority "label:red" or "tag:여행", no path; no parent, no file name
// gathered.rs
/// A list that is no folder: its rows are items of many places, named by their whole paths.
pub enum Gathered { Collection(String), Wears(Wears) }
pub fn gathered_at(path: &VPath) -> Option<Gathered>;
pub fn is_gathered(path: &VPath) -> bool;
/// What `LoadRequest.kept` holds from now on: the worker makes the items of a label itself.
pub enum Source { Items(Arc<Items>), Wearing(Snapshot, Wears) }
// stickers.rs: each is one step to undo
impl Stickers {
    /// With a name another tag has, the two are one from then on.
    pub fn rename_tag(&mut self, from: &Tag, to: Tag) -> Changed;
    pub fn take_off_everywhere(&mut self, what: &Wears) -> Changed;
}
// places.rs
PlaceKind::Label(Label), PlaceKind::Tag
// settings.rs
pub labels_folded: bool          // false when absent, not written while it is
```

- [x] **Step 1: 목록부터 쓴다.** `Scheme`을 다 적은 `match`(rf-core, rf-vfs, rf-jobs)와, `collection_at`과 `is_collection()`을 묻는 약 50곳을 모두 적고, 저마다 "모음만"인지 "모인 목록이면 다"인지 정한다. 적은 표를 리뷰에 낸다. 처음 답은 이렇다. 행의 이름, 경로 열, 숨은 항목, 새 폴더 금지, 속성, 끌어 나가기, 미리 보기는 다. 담기, 빼기, 없는 항목 모두 빼기, 이름 바꾸기, 저장은 저마다. 붙여넣기와 끌어 놓기는 모음에서는 담기, 라벨 보기에서는 그 라벨을 붙이기다.
- [x] **Step 2: 시험.** `a_label_lists_its_items_wherever_they_are`, `delete_takes_the_label_off_and_leaves_the_file`, `trash_originals_asks_and_trashes`, `a_drop_on_a_label_gives_it_and_moves_nothing`, `a_paste_into_a_label_gives_it`, `nothing_is_made_in_such_a_list`, `an_item_that_is_gone_says_so`, `an_item_renamed_outside_is_found_from_the_list_of_its_label`, `an_item_of_an_absent_stick_is_not_looked_for_on_another`, `a_label_given_elsewhere_shows_at_once`(두 창), `a_tag_renamed_to_another_is_one_tag`, `a_tag_renamed_takes_its_open_list_along`, `a_tag_taken_off_everywhere_comes_back_with_one_undo`, `no_labels_no_section`, `the_sidebar_shows_fifteen_tags_at_most`, `a_session_opens_the_list_again`, `an_address_of_a_label_reads_back`.
- [x] **Step 3: 구현.** `collection_at`은 모음만 아는 함수로 남고, 나머지는 `gathered`를 묻는다. `send_collected`를 그대로 쓴다. 디스크마다 먼저 그 디스크인지 묻고, 꽂혀 있지 않거나 다른 디스크면 경로를 보지 않고 "연결되지 않음"으로 보인다(`Missing::Offline`). 같은 글자에 꽂힌 다른 USB의 파일을 열거나 지우지 않게 한다. `Missing::Gone`인 항목이 있으면 그것이 있던 폴더를 한 번 읽어 `meet`한다(폴더마다 한 번, 모두 200폴더까지). 보기는 폴더별 보기처럼 기억된다. 보이는 목록의 스티커가 바뀌면 빠진 행은 곧 나가고, 새 행은 일꾼이 본 뒤 들어온다.
- [x] **Step 4: 사이드바.** 모음 다음, 드라이브 앞에 온다. 키보드, F2, Delete(모두에서 떼기, 묻는다), 메뉴 키는 모음의 줄과 같다. 머리를 누르면 접히고 `labels_folded`에 남는다.

## Task 7: 라벨과 태그로 찾기 (rf-search, rf-ui)

**Files:**
- Modify: `crates/rf-search/src/{query,walk,lib}.rs`, `crates/rf-search/tests/walk.rs`, `crates/rf-ui/src/{search,words}.rs`, `crates/rf-ui/src/state/{search,deep,stickers}.rs`, `crates/rf-ui/ui/search-dialog.slint`, `crates/rf-ui/i18n/{ko,en}/search.ftl`

**Interfaces:**
```rust
// rf_search
/// Places that are known without a look at a disk. A search for them walks no folder.
pub trait Places: Send + Sync + fmt::Debug {
    fn has(&self, path: &VPath) -> bool;
    /// Those below `root`, by their way from it.
    fn below(&self, root: &VPath) -> Vec<OsString>;
}
#[derive(Clone, Debug)]
pub struct KnownPlaces(pub Arc<dyn Places>); // equal when it is the same `Arc`
pub struct Query { …, pub places: Option<KnownPlaces> }
// rf_ui::search
pub struct SearchForm { …, pub label: SearchLabel, pub tags: String }
pub enum SearchLabel { #[default] Any, Some, Is(Label) }
```

- [x] **Step 1: 시험.** `known_places_are_looked_at_and_no_folder_is_walked`(목록을 읽은 횟수), `the_other_conditions_hold_too`(크기, 날짜, 종류, 내용), `the_depth_and_the_excluded_folders_hold`, `a_hidden_folder_on_the_way_hides_it`, `all_the_tags_are_needed`, `a_label_taken_off_leaves_the_results`, `a_renamed_result_stays`, `clearing_the_form_clears_them`.
- [x] **Step 2: 구현.** `walk`은 `places`가 있으면 `below`의 이름을 `look_again`과 같은 검사로 본다. 앱의 `Places`는 저장소의 지금 것을 읽는다(`Mutex<Arc<Stickers>>`). 스티커가 바뀌면 그 항목만 `recheck`에 넣는다. 태그 칸은 쉼표 뒤의 낱말을 완성한다.
- [x] **Step 3: 화면.** 찾기 창에 한 줄. 라벨은 색 네모와 이름의 고르기 메뉴다. 가장 작은 창에서 창이 넘치지 않는다(`ui_smoke`).

## Task 8: 폴더를 세는 일 (rf-ui::counting)

**Files:**
- Create: `crates/rf-ui/src/counting.rs`, `crates/rf-ui/src/counting/{desk,tests}.rs`, `crates/rf-platform/src/asks.rs`
- Modify: `crates/rf-platform/src/lib.rs`, `crates/rf-ui/src/{properties,preview,lib}.rs`, `crates/rf-ui/src/controller/{properties,previewer,eject}.rs`

**Interfaces:**
```rust
// counting.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sum { pub bytes: u64, pub files: u64, pub folders: u64, pub unreadable: u64,
                 /// Nothing was left out: all was read, and no limit stopped it.
                 pub whole: bool }
pub struct How<'a> {
    pub until: Option<Instant>,
    /// Folders that are online only are entered too, as the properties do. The column and the usage do not.
    pub online: bool,
    pub look: &'a dyn Fn(&VPath) -> Look,
}
/// What to do with a folder that is met on the way. One that is left out leaves the sum unfinished.
pub enum Look { Enter, Known(Sum), LeaveOut }
pub enum Step<'a> {
    /// An item of `folder` that is no folder: the usage takes its kind from it.
    File { folder: &'a VPath, entry: &'a Entry },
    /// All below `folder` is counted. The folder that was asked for comes last.
    Done { folder: &'a VPath, sum: Sum },
}
/// Counts what is in `folder`, and tells `each` step.
/// Stays on the volume and follows no link. `None` when canceled. `properties::measure` goes on with the
/// same `Walk`.
pub fn count(vfs: &Vfs, folder: &VPath, how: &How<'_>, cancel: &CancelToken,
             each: &mut dyn FnMut(Step<'_>)) -> Option<Sum>;
// rf_platform
/// Whether the system would ask the user before this app reads `folder` (macOS, without Full Disk
/// Access). It reads nothing that makes the system ask. `false` on the other systems.
pub fn asks_before_reading(folder: &Path) -> bool;

// counting/desk.rs: one for the app, shared by the windows
pub enum Why { Shown, Asked }                // Shown: local disks alone (or as set), with the limits
pub enum Counted { Began(VPath), Done(VPath, Sum), NotCounted(VPath), Ended }
pub struct Turn(…);                          // dropped: stopped
impl Desk {
    pub fn known(&self, folder: &VPath) -> Option<(Sum, bool)>;      // whether it is stale
    pub fn ask(&self, folders: Vec<VPath>, why: Why, tell: impl Fn(Counted) + Send + Sync + 'static) -> Turn;
    pub fn first(&self, turn: &Turn, folders: &[VPath]);             // those on screen now
    /// These and all above them are stale.
    pub fn touched(&self, folders: &[VPath]);
    pub fn rest(&self, on: bool);                                    // while jobs run; `Asked` goes on
    pub fn leave(&self, root: &VPath) -> bool;                       // before an eject: true once nothing reads there
    /// While it is held, nothing is counted by itself on the disk of `root`: the usage counts there.
    pub fn hold(&self, root: &VPath) -> Held;
}
```

- [x] **Step 1: 시험.** `properties_count_as_before`(지금의 시험이 그대로 통과한다), `every_folder_below_has_its_sum`, `a_link_is_not_followed_and_another_volume_not_entered`, `an_online_folder_is_not_entered_and_the_sum_says_so`, `an_unreadable_folder_leaves_it_unfinished`, `the_limit_stops_it_and_what_was_counted_stays`, `a_known_folder_below_is_not_read_again`(낡지 않은 것), `one_walk_for_each_disk_and_two_in_all`, `a_job_makes_it_rest`, `what_a_job_touched_is_stale_up_to_the_top`, `the_oldest_go_first_beyond_the_most`, `a_dropped_turn_reads_nothing_more`, `a_disk_that_does_not_answer_holds_one_thread`, `an_eject_waits_for_no_count`, `a_folder_the_system_asks_about_is_left_out_unless_it_was_opened`(까닭이 있는 `+`), `a_folder_that_always_changes_is_counted_once_a_minute`.
- [x] **Step 2: 구현.** `Walk`를 옮긴다. 하드 링크는 지금처럼 이름마다 센다(속성 창과 같은 수가 나와야 한다). 끝난 순서로 캐시에 드니 위의 폴더가 오래 남는다. 전체 디스크 접근이 있는지는 그것이 없으면 묻지 않고 거절되는 곳(`~/.Trash`)을 읽어 안다. 캐시의 잠금은 한 번에 1,000개까지만 넣고 푼다. `is_local`은 일꾼이 뿌리마다 한 번 묻는다. 시간의 한도와 0.3초는 `desk.rs`의 상수다. 답하지 않는 디스크에는 스레드를 더 만들지 않는다.
- [x] **Step 3: 잰다.** 파일 10만 개는 지금 0.16초(캐시가 따뜻할 때)다. 폴더마다의 합을 더해도 10% 안이어야 한다. 100만 개로 시간과 메모리를 적는다.

## Task 9: 크기 열과 막대 (rf-ui)

**Files:**
- Create: `crates/rf-ui/src/controller/sums.rs`
- Modify: `crates/rf-ui/src/pane/sums.rs`, `crates/rf-ui/src/{pane,ui_bridge,settings,words,format}.rs`, `crates/rf-ui/src/controller.rs`, `crates/rf-ui/src/controller/{persist,beside,menus,light}.rs`, `crates/rf-ui/src/state/{jobs,view_menu,pane_menus,mod}.rs`, `crates/rf-ui/ui/{file-list,file-grid,pane,tr}.slint`, `crates/rf-ui/i18n/{ko,en}/{ui,status}.ftl`, `docs/ux/{keyboard,themes}.md`

**Interfaces:**
```rust
// pane/sums.rs
pub enum Cell { Counting(Option<Sum>), Counted { sum: Sum, stale: bool } }
#[derive(Clone, Default)]
pub struct Sums { … }            // by the rows' names, shared; `ended` once the list's turn is over
impl Sums { pub fn of(&self, entry: &Entry) -> Option<Cell>; pub fn progress(&self) -> Option<(usize, usize)>; }
impl Tab {
    /// The folders to count now, those of the rows `first..=last` before the others.
    pub fn to_count(&self, first: usize, last: usize, desk: &Desk) -> Vec<VPath>;
    pub fn counted(&mut self, generation: u64, told: Vec<Counted>) -> bool;
}
// settings.rs
#[serde(default)] pub struct SizeSettings { pub auto: AutoSizes, pub bars: Option<bool> }   // [sizes]; None: as the theme has it
pub enum AutoSizes { #[default] Local, Everywhere, Off }          // "local", "everywhere", "off"
```
`FileRow`에 `size-stale: bool`과 `part: float`(0은 막대 없음)을 더한다.

- [x] **Step 1: 시험.** `the_folders_on_screen_are_counted_first`, `a_server_is_counted_only_when_asked`, `nothing_is_counted_while_power_is_saved`, `the_cell_says_what_is_known`(빈칸, `…`, 값, `+`, 흐린 옛 값), `the_order_by_size_changes_once`, `a_change_elsewhere_makes_the_folder_stale`(감시와 작업), `leaving_the_folder_stops_the_count`, `stopped_by_hand_it_does_not_start_again_here`, `the_bars_come_once_all_is_counted`, `a_theme_with_trails_has_no_bars_and_its_folders_have_trails`, `bars_switched_on_put_the_trails_out`, `a_file_without_the_table_counts_local_disks`.
- [x] **Step 2: 구현.** `controller/told.rs`와 같은 꼴이다. 답은 200 ms마다 거두고, 화면의 행만 다시 그린다. 자세히 보기에서 크기 열이 보이거나 크기로 정렬할 때만 센다. 가장 큰 값(`largest`)은 파일과 다 센 폴더에서 고르고, 이 목록을 다 셌거나 멈췄을 때 한 번 바꾼다. 막대는 그 값에 대한 비율이고, 꼬리는 지금처럼 세제곱근이다. 평면 보기, 휴지통, 압축 파일 안, 내 PC에서는 세지 않는다. 모음과 라벨 보기에서는 센다.
- [x] **Step 3: 메뉴와 말.** `폴더 크기 ▸`는 크기 열머리의 메뉴와 보기 ▸ 열에만 있다. 상태 표시줄의 `멈추기`는 키로도 닿는다(메뉴의 `계산 멈추기`). `keyboard.md`의 "폴더의 크기는 세지 않는다"를 고치고, `themes.md`의 빛의 표에 라벨의 띠, 막대, 폴더의 꼬리를 더한다.
- [x] **Step 4: 잰다.** 폴더 1만 개인 목록에서 한 번 거둘 때 UI 스레드의 시간, 세는 동안 10만 행의 스크롤.

## Task 10: 디스크 사용량의 나무와 네모 (rf-ui::usage)

**Files:**
- Create: `crates/rf-ui/src/usage.rs`, `crates/rf-ui/src/usage/{tree,tiles,tests}.rs`, `crates/rf-ui/src/state/usage.rs`, `crates/rf-ui/src/words/usage.rs`, `crates/rf-ui/i18n/{ko,en}/usage.ftl`
- Modify: `crates/rf-ui/src/{lib,words,i18n}.rs`, `crates/rf-ui/src/light/hue.rs`

**Interfaces:**
```rust
// usage/tree.rs
/// The folders of a count, compact: at most `MOST_FOLDERS` (500_000). Below that a folder has the sum of
/// all it holds, and is counted anew when it is entered.
pub struct Tree { … }
pub struct Node { pub sum: Sum, pub hue: Hue, pub closed: bool }     // hue: the kind with the most bytes
pub enum Growing { Found { files: u64, bytes: u64 }, Top(OsString, Node), Whole(Tree) }
pub fn grow(vfs: &Vfs, root: &VPath, cancel: &CancelToken, tell: &dyn Fn(Growing)) -> Option<()>;
// usage/tiles.rs (pure)
pub const MOST_TILES: usize = 60;
pub struct Tile { pub item: Option<usize>, pub x: f32, pub y: f32, pub width: f32, pub height: f32 }   // None: the rest
/// Squarified: the largest first, their areas as their sizes, no gap and no overlap.
pub fn tiles(sizes: &[u64], width: f32, height: f32) -> Vec<Tile>;
// usage.rs
pub struct Row { pub name: OsString, pub dir: bool, pub sum: Sum, pub hue: Hue, pub share: f32 }
pub struct Usage { … }           // root, where it is, rows (largest first), cursor, stage, notes
pub enum Do { Enter(usize), Up, To(usize), Move(i32), ShowInPane, CountAgain, Stop }
impl Usage { pub fn act(&mut self, what: Do) -> Vec<Effect>; pub fn touched(&mut self, folders: &[VPath]); pub fn note(&self) -> Note; }
```

- [x] **Step 1: 시험.** `the_tiles_fill_the_box_and_never_overlap`(난수 200판, 0바이트, 하나뿐, 아주 큰 하나), `the_areas_are_as_the_sizes`(2% 안), `small_ones_go_into_the_rest`, `the_same_sizes_give_the_same_picture`, `a_folder_has_the_color_of_what_fills_it`, `entering_and_leaving_comes_back_to_the_same_row`, `a_folder_beyond_the_most_is_counted_when_entered`, `the_files_of_a_folder_are_listed_when_it_is_entered`, `a_drive_says_how_much_was_found`, `what_was_left_out_is_said`, `a_job_below_says_that_it_changed`.
- [x] **Step 2: 구현.** 나무는 `counting::count`의 `Step`으로 자란다. 종류마다의 바이트는 `File`에서 더하고, `Done`에서 가장 많은 하나만 남긴다. 세는 동안 `Desk::hold`로 그 디스크의 저절로 세기를 쉬게 한다. 폴더 하나에 이름, 부모의 번호, 합, 가장 많은 종류만 든다. 들어간 폴더의 파일은 일꾼이 그 폴더를 한 번 읽어 잇는다. 끝난 합은 위의 네 단계만 `Desk`에도 넣어 크기 열이 쓴다. 다 넣으면 캐시의 다른 것이 밀려난다. 100만 개를 셀 때 폴더의 항목 고르기와 줄 세우기는 일꾼이 한다.

## Task 11: 디스크 사용량 창 (rf-ui)

**Files:**
- Create: `crates/rf-ui/src/controller/usage.rs`, `crates/rf-ui/src/controller/usage/tests.rs`, `crates/rf-ui/ui/usage-window.slint`
- Modify: `crates/rf-ui/src/{ui_bridge,controller,settings,keys}.rs`, `crates/rf-ui/src/controller/{persist,beside,eject,menus}.rs`, `crates/rf-ui/src/state/{list_menus,sidebar_menus,view_menu}.rs`, `crates/rf-ui/ui/{app,theme,tr,icons}.slint`, `crates/rf-ui/tests/ui_smoke.rs`

- [x] **Step 1: 시험.** `a_drive_opens_it_from_its_menu`, `the_folder_opens_it_from_the_empty_part`, `a_click_on_a_folder_enters_and_on_a_file_chooses`, `the_keys_go_through_the_list`(↑↓, Enter, Backspace와 Alt+↑, F5 다시 계산, Esc 닫기), `show_in_pane_selects_it_there`, `an_eject_closes_it`, `it_closes_with_the_main_window`, `its_place_is_kept`(`usage_window`), `it_speaks_the_new_language_at_once`, `the_tiles_are_readable`(4.5:1, 테마 11개), `the_smallest_window_fits`(760×520), `every_tile_has_a_name_for_the_screen_reader`(목록이 읽히고 네모는 겹쳐 읽히지 않는다).
- [x] **Step 2: 구현.** 왼쪽이 네모, 오른쪽이 목록(500줄까지, 그 뒤는 "그 밖 N개")이다. 네모와 목록은 고른 것이 같다. 네모는 진짜 요소이고 그림 파일이 아니다. 색은 `Theme.kinds: [color]`에서 온다. 빛의 테마에서는 빛의 색, 다른 테마에서는 `tag-*`의 일곱과 `muted`다. 바탕은 라벨의 띠와 같은 진하기(`Theme.stain`)이고 테두리 1px, 고른 것은 2px 강조색이다. 높은 대비에서는 바탕 없이 테두리와 글만 있다. 56×34px보다 작으면 이름을 쓰지 않고, 마우스를 올리면 말한다. 세는 동안 0.5초마다 다시 놓고, 드라이브면 사용 중인 크기에 대한 진행 막대가 있다. 움직임을 줄이기로 했으면 들어가고 나오는 움직임이 없다.
- [x] **Step 3: 닿는 곳.** 창 하나를 더할 때 고치는 자리(창의 자리를 남기는 네 목록, `beside`, 언어, 꺼내기, 본 창과 함께 닫기, 아이콘 시험)를 중복 찾기 창에서 그대로 따라간다. 이미 열려 있을 때 다른 드라이브로 부르면 그 드라이브를 센다.

## Task 12: 마무리

- [x] **Step 1: 잰다.** 아래의 표를 채워 `docs/perf`에 새 문서로 쓴다.
- [x] **Step 2: 부숴 본다.** `labels.jsonl`을 아무 데서나 자르고, 줄을 섞고, 바이트를 바꾸고, 0바이트로 만든다. 패닉이 없고, 읽은 것이 남고, 사본이 있어야 한다. 쓰는 중에 앱을 죽인다. 세는 중에 폴더를 지우고, 디스크를 뽑는다.
- [x] **Step 3: 리뷰 둘.** A는 저장소와 따라가기와 세기(Task 1~3, 7, 8), B는 화면(Task 4~6, 9~11). 위의 Review Focus를 준다.
- [x] **Step 4: 문서.** `docs/PRD.md`의 상태, `docs/ux/{keyboard,themes}.md`, 두 언어의 README, 릴리스 노트.

## 무엇을 재나

| 무엇 | 크기 | 목표 |
|---|---|---|
| 앱의 시작 | 라벨 10만 개 | 라벨이 없을 때와 같다(파일은 창이 뜬 뒤 읽는다) |
| 저장소 읽기, 쓰기(일꾼) | 10만 개 | 저마다 200 ms |
| 저장소가 쓰는 메모리 | 10만 개 | 60 MB |
| 폴더 열기 | 10만 행, 라벨 없음 | 지금의 229 ms에서 5% 안 |
| 폴더 열기 | 10만 행, 모두 라벨 | 라벨이 보일 때까지 100 ms 더 |
| 라벨 필터 | 10만 행 | UI 스레드 16 ms |
| 라벨로 정렬(일꾼) | 10만 행 | 지금의 이름 정렬 627 ms 안 |
| 라벨 붙이기 | 1만 행 / 10만 행 | 16 ms / 한 번에 16 ms씩, 모두 0.3초 |
| 라벨과 상관없는 이름 바꾸기 | 라벨 10만 개 | 1 ms 더 |
| 파일 10만 개의 이동 뒤 따라가기 | 라벨 10만 개 | UI 스레드 16 ms, 일꾼 200 ms |
| 스크롤 | 10만 행, 모두 라벨, 폴더를 세는 중 | 60 fps |
| 폴더 세기 | 파일 10만 개 | 지금의 0.16초에서 10% 안 |
| 디스크 사용량 | 파일 100만 개, 폴더 20만 개 | 시간을 적는다. 앱의 메모리 250 MB 안 |
| 네모 다시 놓기 | 항목 10만 개인 폴더 | 16 ms(큰 것 고르기는 일꾼) |
| 파일 작업의 속도 | 복사 10 GB, 자동 계산 켬/끔 | 차이 3% 안 |
| 설치 파일 | | 40 MB 안, 늘어난 크기를 적는다 |

## 하지 않는 것

- META-04, META-05, META-09. Finder 태그는 지금처럼 읽어 보이기만 한다. 태그 보기와 찾기에도 넣지 않는다.
- 라벨로 묶어 보기(NAV-09, P1), 스마트 폴더. 라벨 7색 밖의 색.
- 다른 디스크로 앱 밖에서 옮긴 파일, 앱 밖에서 복사한 파일의 라벨. 파일 ID로 온 디스크를 뒤지기. ID로 경로를 묻는 OS의 길은 권한이 필요하거나 파일 시스템마다 달라 이번에 쓰지 않는다.
- 파일 자체에 라벨을 써 넣기(xattr, 대체 스트림). 다른 컴퓨터로 라벨이 따라가지 않는다.
- 압축 파일 안, 휴지통, 드라이브, 원격(REM)의 라벨.
- 폴더 크기를 파일로 남기기, 디스크 전체의 색인(IDX). 디스크에서 차지하는 크기(클러스터, 압축)로 세기.
- 디스크 사용량에서 바로 지우기, 여러 단계를 겹친 그림, 그림으로 저장하기.
- 새 테마 키. 라벨의 색을 사용자가 바꾸기.

## 사람이 손으로 볼 것

**Windows 11**
- Ctrl+1~8과 한글 입력기. 프랑스어 자판처럼 숫자에 Shift가 필요한 자판에서는 메뉴로 되는지.
- 탐색기에서 이름을 바꾸거나 옮긴 뒤 앱에서 그 폴더를 열면 라벨이 있는지. 한글과 워드에서 저장한 뒤에도 있는지.
- 탐색기의 휴지통에서 복원한 파일의 라벨.
- USB 둘을 같은 글자에 번갈아 꽂기, 글자를 바꾸기, exFAT USB.
- OneDrive의 "온라인에만" 파일이 라벨을 붙이거나 폴더를 셀 때 내려받아지지 않는지.
- 백신이 켜진 채 `C:\`를 셀 때 걸린 시간과, 그동안 다른 일이 느려지는지.
- 내레이터가 라벨, 태그, "1.2 GB 이상", 디스크 사용량의 목록을 읽는지. 그래픽 드라이버가 없는 가상 컴퓨터에서 띠의 모습.

**macOS 15**
- ⌃1~⌃8이 Mission Control의 "데스크탑으로 전환"과 겹칠 때(시스템 설정에서 켠 사람): 메뉴로 되는지, 도움말이 그렇게 말하는지.
- `/Users`와 `/Applications` 사이로 옮긴 파일의 라벨. Finder에서 옮기고 이름을 바꾼 파일.
- Finder 태그의 동그라미와 라벨의 네모가 한 행에 함께 있을 때 헷갈리지 않는지.
- iCloud Drive의 내려받지 않은 폴더. 전체 디스크 접근을 주지 않은 채 홈 폴더를 열었을 때, 폴더를 저절로 세느라 권한을 묻는 창이 뜨지 않는지.
- VoiceOver, 레티나와 보통 화면에서 띠와 막대.

**둘 다**
- 여덟 빛의 테마에서 띠가 예쁜지, 어두운 테마에서 노랑과 회색이 구분되는지.
- 컴퓨터에 익숙하지 않은 사람에게 "이 파일에 중요 표시를 하고, 중요한 것만 모아 보세요", "무엇이 디스크를 채웠는지 찾아보세요"를 시켜 본다. 도움 없이 되어야 한다.

## 진행 기록

- Task 1: 저장소와 `labels.jsonl`. 계획과 다른 것. 폴더를 처음부터 조각 256개로 나눴다(통째로 베끼면 5.8 ms로 한도 8 ms에 가까웠다). 바꿀 라벨은 `Option<Option<_>>` 대신 `LabelChange`다. 파일을 글이 아니라 바이트로 읽어, 글자가 아닌 것이 든 줄 하나 때문에 나머지를 잃지 않는다. `labels.jsonl`이 없고 `labels.old.jsonl`만 있으면 그것을 쓰고 알린다. 마지막 리뷰에서 줄에 번호가 더 들었다. 디스크의 줄에는 `no`, 폴더와 휴지통의 줄에는 `on`이고, 바로 위 디스크의 번호와 다른 줄은 잃은 것으로 센다(다른 디스크의 것으로 읽는 것보다 낫다). 위 Task 1의 예시 줄에는 이 둘이 없다.
- Task 2: 디스크마다 묻는 줄을 따로 두었다(`Asking`). 꽉 찬 드라이브에 물을 것을 버리지 않으려는 것이다. 공유 폴더와 `subst`는 드라이브 문자가 아니라 공유와 폴더로 알아본다. ID가 없는 디스크의 라벨은 그 자리에 보인다. 디스크를 보거나 꺼낸 것만으로는 파일을 쓰지 않는다. `rf-jobs`의 `away.rs`도 고쳤다(작업의 기록과 지금의 디스크를 뿌리와 ID로만 견준다). 리뷰가 찾은 느린 곳 둘(만든 시각이 모두 같은 3,000개에 16초, 글자가 바뀐 USB에 UI 스레드 100 ms)은 8 ms와 0.5 ms가 되었다(최적화하지 않은 빌드의 값).
- Task 3: 일꾼이 옮길 짝이 아니라 바뀐 저장소의 사본을 통째로 만들고, 그사이에 바뀐 것이 없으면 바꿔 끼운다(세 번 헛되면 창이 직접 한다). 2,000개가 아니라 1,000개부터 일꾼에게 간다. 라벨의 되돌리기는 파일 작업과 한 줄에 선다. 끊겼다가 이어 한 작업은 앞의 실행이 한 일도 알린다(`JobReport::done_before`).
- Task 4: 라벨이 아주 많은 목록은 일꾼이 표를 만든다(`Effect::Dress`). 라벨을 손으로 붙인 행은 제자리에 있고, 작업이 데려온 행만 제자리를 찾아간다. 칩은 툴바 안에서 옆으로 스크롤된다. Esc는 글자와 칩을 함께 지운다.
- Task 5: 어두운 빛의 테마에서는 띠와 빛 사이에 `panel`이 40% 더 깔린다(`stain_veil`). 그것이 없으면 4.5:1과 보이는 색을 함께 지킬 수 없었다. 2,000개가 넘으면 창이 나눠 하지 않고 일꾼이 한 번에 하고, 되돌리기도 한 번이다. "모음에 담기"는 하위 메뉴로 옮기지 않았다(가장 작은 창에 메뉴가 그대로 들어간다). 큰 아이콘 보기에서는 네모가 이름 뒤가 아니라 모서리의 표시들과 함께 있다. 키를 누르고 있어도 한 번만 붙인다. 작업이 도는 동안 붙인 라벨을 그 작업의 결과와 합치려고 `given.rs`가 생겼다.
- Task 6: 앱은 드라이브를 지켜보지 않으므로, 라벨의 목록에서 열거나 원본을 버리기 전에 그 디스크인지 먼저 묻는다(`Effect::AskOriginals`). 창이 앞으로 오면 목록을 다시 만든다. 사이드바 메뉴의 "이름 바꾸기"에는 말줄임표가 없다(모음의 메뉴와 같다). 원본을 휴지통으로 보낼 때는 앱의 다른 곳처럼, 휴지통이 없는 곳에서만 묻는다.
- Task 7: 찾기는 시작할 때의 저장소를 읽고, 폴더마다 어느 디스크인지 한 번 묻는다. 찾은 목록은 뒤에 바뀐 라벨을 따라간다. 너무 많이 바뀌면(1,000곳, 1만 개) 다시 찾는다.
- Task 8: 링크를 한 걸음씩 따라간다(`counting/place.rs`). autofs, fuse, `/proc` 따위는 로컬이 아니다. 꺼내기는 세던 것을 1초까지만 기다린다. macOS의 CloudStorage 안은 폴더마다 따로 묻는다.
- Task 9: `폴더 크기 ▸`는 크기 열만이 아니라 모든 열머리의 메뉴에 있다. 저절로 세는 진행은 0.6초쯤 지난 뒤에 보인다(깜박이지 않게). 앱이 스스로 목록을 다시 읽을 때는 바뀐 폴더만 다시 센다. 마지막 리뷰에서, 센 크기를 디스크의 ID와 함께 기억하게 고쳤다: 같은 드라이브 문자에 온 다른 USB에 앞의 크기를 보이지 않는다. 크기를 아는 폴더가 있는 목록을 읽을 때 일꾼이 디스크를 한 번 더 묻는다.
- Task 10: 나무는 500줄과 나머지의 크기를 함께 준다. 이미 센 폴더를 들어갈 때 새 폴더가 보이면 바뀌었다고 표시한다. 세는 동안 `Desk`에는 위의 네 단계와 폴더 1만 개까지만 넣는다.
- Task 11: 네모의 진하기는 라벨의 `stain`이 아니라 `Theme.kind-strength`다(네모는 빛이 아니라 `panel` 위에 있다). 목록의 막대는 강조색이고 종류의 색은 이름 앞의 작은 네모가 말한다. 세고 있는 폴더도 그림에 들어간다. 답하지 않는 드라이브가 다음 일을 막지 않도록 일꾼이 여덟까지다. 링크로 들어간 폴더도 두 이름으로 알아, 그 디스크를 꺼내면 창이 닫힌다. 실제 앱(Linux)에서 마우스와 키로 드라이브 전체(파일 90만 개)까지 세어 보았다.
- Task 12: 계획의 표를 채웠다([docs/perf](../../perf/labels-and-sizes.md)). 거기서 나온 느린 곳 셋과, 리뷰 둘이 찾은 것을 고쳤다. `state/tests/measure.rs`와 `stickers/tests/`가 생겼다. 영어 README는 이 저장소에 없어 README 하나와 계획의 목록을 고쳤다.
- 측정에서 목표를 지킨 것: 폴더 열기(라벨이 없을 때 전과 같고, 10만 행에 모두 라벨이 있어도 일꾼 37 ms 더), 라벨로 정렬 255 ms, 1만 행에 붙이기, 폴더 세기(전과 1% 안), 디스크 사용량(파일 100만 개에 3.4초, 앱 전체 119 MB), 네모 놓기.
- **목표를 지키지 못한 것.** 고치려면 저장소나 선택의 모양을 바꿔야 해서 남겼다. 모두 라벨이 10만 개쯤이거나 행을 10만 개 골랐을 때의 일이고, 그때 창이 0.1초 안팎 늦거나 라벨이 몇 초 뒤에 따라온다.
  - 아주 많은 행을 고른 채 라벨로 거르기: 1,000개 17 ms, 10만 개 41 ms(목표 16 ms).
  - 10만 행에 한꺼번에 붙이기: 창이 두 번 100 ms쯤 잡힌다(목표 한 번에 16 ms).
  - 파일 10만 개를 옮긴 뒤 따라가기: 일꾼 0.9~3.0초(목표 200 ms), 확인한 것을 받는 가장 긴 한 번 33~89 ms(목표 16 ms).
  - 폴더 5만 개를 다시 세라고 표시하거나 다시 읽은 뒤 맞추기: 18~30 ms.
  - 폴더마다 하나씩일 때 저장소 읽기 320 ms, 쓰기 245~282 ms, 메모리 73~81 MB(목표 200 ms, 60 MB).
  - 스크롤 60 fps는 재지 못했다(그래픽 카드가 있는 화면이 없다).
- 리뷰는 Task마다 하나, 끝에 둘(저장소·따라가기·세기 / 화면)이었다. 마지막 둘에서 고친 것 가운데 사용자가 겪을 것은 이렇다. 파일이 망가졌을 때 다른 디스크의 라벨로 읽히던 것. USB가 바뀌어도 앞 USB에서 센 크기가 보이던 것. 글자가 바뀐 USB의 라벨을 되돌리면 옛 자리에 하던 것. 꺼내지 못한 디스크에서 세던 폴더가 빈칸으로 남던 것. 태그 달기 창이 떠 있는 동안 옮겨진 파일에 태그가 붙지 않던 것.
- 받아들인 것.
  - 오래가는 ID가 없는 디스크(UUID가 없는 Linux 디스크 따위)와, ID까지 같은 복제한 디스크 둘은 가를 수 없다.
  - USB가 다른 드라이브 문자로 돌아오면, 그 USB의 라벨이 있는 폴더를 한 번 열 때까지 라벨의 목록에서 "연결 안 됨"이다. 하위 파일 모아 보기와 모음에서도 그 뒤에야 라벨이 보인다. USB를 뽑아 둔 동안 되돌린 것도 그때 보인다(코드를 읽은 것이고 해 보지는 않았다).
  - 바꿔 꽂은 뒤 새로 고치지 않은 목록에서 열기와 버리기는 디스크를 먼저 묻지만, 미리 보기, 복사, 이동, 이름 바꾸기는 지금 그 자리에 있는 파일에 한다.
  - 태그의 이름을 바꾸거나 모두에서 떼도 휴지통과 뽑아 둔 USB의 항목에는 닿지 않는다. 드라이브 둘이 글자를 맞바꾸면 한쪽의 되돌리기가 거절될 수 있다.
  - 떠 있는 디스크 사용량 창은 그 디스크가 바뀌어 꽂혀도 "바뀌었습니다"라고 하지 않는다.
  - 꺼내기 없이 뽑혔다가 돌아온 드라이브에서 세던 폴더는 새로 고칠 때까지 빈칸일 수 있다.
- **아직 보지 못한 것.** Windows와 macOS에서는 CI와 clippy뿐이고 사람이 켜 보지 않았다. 위의 "사람이 손으로 볼 것"이 모두 남아 있다. 그 가운데 먼저 볼 것은 셋이다. 진짜 USB 둘을 바꿔 꽂기. macOS에서 시동 디스크 전체를 셀 때 `/Users`가 빠지지 않는지(`/`와 `/Users`가 같은 볼륨 ID를 주는지 여기서는 알 수 없다). ⌃1이 Mission Control과 겹치는지.
