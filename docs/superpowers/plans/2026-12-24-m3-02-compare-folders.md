# M3-02: 폴더 비교와 동기화 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 두 폴더를 하위 폴더까지 비교해 다른 것을 보이고, 고른 방식대로 한 번에 같게 만든다. 하기 전에 무엇이 바뀌는지 다 보이고, 한 번에 되돌린다(SYNC-01~04).

**Architecture:**
- **비교는 순수한 크레이트가 한다.** 새 크레이트 `rf-sync`가 두 폴더를 읽어 한 그루의 나무(`Compared`)로 합치고, 방식과 사용자가 고친 것에서 할 일(`Work`)을 셈한다. UI도 작업 엔진도 모른다. PRD 6장의 구조 그대로다.
- **바꾸는 것은 작업 하나다.** `JobSpec::Sync`가 폴더 만들기, 복사, 지우기를 한다. 복사는 지금의 전송 엔진(`run_transfer`)이, 지우기는 지금의 삭제가 쓰는 함수들이 맡는다. `rf-jobs`가 `rf-sync`에 기대고, 그 반대는 아니다.
- **화면은 창 하나다.** 텍스트 뷰어처럼 주 창의 컨트롤러가 하나를 갖는다. 비교는 몇 분이 걸릴 수 있어, 그동안 주 창을 쓸 수 있어야 한다.

**Tech Stack:** 이미 있는 것뿐이다. 새로 내려받는 크레이트는 없다.

**Spec:** docs/PRD.md SYNC-01~04, OPS-12. 원격(REM)과의 비교는 M4, 프로필과 필터(SYNC-05, 06)는 P1이라 넣지 않는다.

## 이 계획의 결정 (사용자가 맡긴 것)

- **여는 길 둘.** 두 패널의 폴더를 비교한다(보기 ▸ 배치 ▸ "두 폴더 비교…", 목록의 빈 곳 메뉴, Ctrl+F9, macOS ⌘F9). 폴더 둘만 골랐으면 항목 메뉴에도 있고, 그 둘을 비교한다. 그래서 창 안에는 경로를 고치는 칸이 없다. 왼쪽과 오른쪽을 바꾸는 단추는 있다.
- **디스크의 폴더만 비교한다**(네트워크 폴더도 된다). 압축 파일 안, 휴지통, 내 PC, 모음, 검색 결과는 까닭을 알리고 열지 않는다. 같은 폴더거나 하나가 다른 하나 안에 있어도 그렇다.
- **이름은 두 디스크가 보는 대로 짝짓는다.** 한쪽이라도 대소문자나 풀어진 자모를 구분하지 않으면 그렇게 짝짓는다. Mac의 풀어진 `한글`과 Windows의 `한글`은 같은 파일이다. 한쪽에 그렇게 같은 이름이 둘 있으면 글자까지 같은 것이 짝이고, 나머지는 까닭을 달아 두고 건드리지 않는다.
- **같음의 기준.** 크기가 같고 시간이 2초 안이면 같다. "내용까지"를 고르면 크기가 같은 파일을 모두 읽어 바이트로 비교하고, 내용이 같으면 시간이 달라도 같다. 온라인에만 있는 파일은 내려받지 않으므로 내용을 읽지 않고, 크기와 시간으로 본다.
- **방식 셋.** 업데이트(새 것과 더 새로운 것만 오른쪽으로), 똑같이(오른쪽을 왼쪽과 같게: 오른쪽에만 있는 것은 지운다), 양쪽(서로 없는 것과 더 새로운 것을 주고받는다. 지우지 않는다). 왼쪽으로 하려면 두 폴더를 바꾼다. 처음은 업데이트다.
- **시간으로 가릴 수 없는 것은 사용자가 고른다**(시간이 같은데 크기나 내용이 다르다). 업데이트와 똑같이에서는 왼쪽 것을 복사하고, 양쪽에서는 고를 때까지 건너뛴다.
- **한쪽은 파일이고 한쪽은 폴더인 것은 건드리지 않는다**(만들면서 바꿨다). 까닭을 달아 보이기만 한다. 자리를 비우려면 폴더를 통째로 지워야 하는데, 이름 하나가 겹쳤다고 할 일이 아니다. 작업의 순서도 그만큼 단순해졌다.
- **읽지 못한 것이 있으면 지우지 않는다.** 왼쪽의 폴더를 읽지 못했으면 그 안은 "없다"가 아니라 "모른다"다. 오른쪽의 그 폴더 안은 어떤 방식에서도 지우지 않고, 창이 그 폴더를 보인다. 다른 디스크가 걸린 폴더와 링크 안으로는 들어가지 않는다.
- **보인 것만 바꾼다.** 비교한 뒤 바뀐 파일은 덮어쓰지도 지우지도 않고 "비교한 뒤 바뀌었습니다"로 남긴다.
- **옛 것은 휴지통에 남는다.** 지우는 것만이 아니라, 새 것이 자리를 차지한 옛 파일도 휴지통으로 간다. 그래서 되돌리기 한 번이 동기화 전체를 되돌린다. 휴지통이 없는 곳(서버, 메모리 카드)이면 창이 그렇다고 말하고, 완전히 지우는 데 동의해야 시작한다.
- **시작하기 전에 묻는 것은 지울 때뿐이다.** 창 아래에 언제나 "오른쪽으로 120개(4.2 GB), 지우기 3개"가 보인다. 지우는 것이 있거나 휴지통이 없으면 한 번 더 묻는다. 오른쪽에 있는 것의 절반이 넘게 지워지면 그 말을 앞에 쓴다(빈 폴더와 비교한 실수).
- **끝나면 다시 비교한다.** 남은 차이가 그대로 보인다.
- **지우기는 맨 뒤다.** 중간에 멈춘 작업은 아직 아무것도 지우지 않았다. 그래서 거의 찬 디스크에서는 지울 만큼의 자리를 먼저 얻지 못하고, 자리가 모자라면 시작하기 전에 그렇다고 알린다.
- 이미 있던 폴더의 날짜와 이름의 대소문자만 다른 것은 맞추지 않는다. 새로 만든 폴더는 원본의 날짜를 받는다.

## Global Constraints

- M3-01의 Global Constraints가 모두 그대로 든다. UI 스레드는 파일을 보지 않고, 나무도 합치지 않는다.
- 어떤 항목도 사용자가 이 창에서 보지 않은 것으로 바뀌거나 지워지지 않는다. 휴지통이 받지 않은 것은 남는다(OPS-03).
- 저널의 옛 기록은 그대로 읽힌다(`pinned` 시험). 이름은 로그에 쓰지 않는다.
- 한쪽에 100만 항목까지 비교하고, 넘으면 그렇다고 말하고 멈춘다. 멈춘 비교로는 동기화하지 않는다.
- 목표: 두 쪽에 10만 개씩인 폴더의 비교(디스크 캐시가 따뜻할 때) 1초, 창에서 한 번 누를 때 UI 스레드 16 ms.

## Review Focus

1. 왼쪽의 폴더 하나가 권한이 없거나 읽는 도중 연결이 끊겼을 때의 "똑같이": 오른쪽의 그 폴더가 지워지지 않는가(Task 1, 2).
2. 비교한 뒤 동기화가 그 파일에 닿기까지 다른 프로그램이 파일을 고치거나, 지우거나, 같은 이름으로 새로 만들 때(Task 3).
3. 옛 파일이 휴지통에 간 뒤 새 파일이 이름을 받기 전에 실패하거나 앱이 죽을 때(Task 3).
4. 이름이 대소문자나 자모로만 다른 두 파일이 한쪽에 함께 있을 때, 한쪽은 파일이고 한쪽은 폴더일 때(Task 1, 2, 3).
5. 되돌리기를 하기 전에 사용자가 동기화된 파일 몇을 고쳤을 때: 고친 것은 남고 나머지는 돌아오는가(Task 3).

---

## Task 1: 비교 (rf-sync)

**Files:**
- Create: `crates/rf-sync/{Cargo.toml,src/{lib,read,tree,content}.rs}`, `crates/rf-sync/tests/{compare,unread}.rs`
- Modify: `Cargo.toml`

**Interfaces** (만든 모양):
- `const TOLERANCE: Duration`(2초), `const MOST: usize = 1_000_000`, `leaves_out(name, on_top) -> bool`.
- `struct Ask { left, right: VPath, folding: NameFolding, content: bool }`(`folding`은 두 디스크 가운데 덜 구분하는 쪽), `enum Stage { Reading { items }, Comparing { files, of, bytes } }`.
- `fn compare(&Ask, &Vfs, &CancelToken, &(dyn Fn(Stage) + Sync)) -> Result<Compared, Refused>`, `enum Refused { SameFolder, OneInTheOther, NotADisk(Side), TooMany, Io(Side, Error), Cancelled }`.
- `struct Compared { left, right: VPath, rows: Vec<Row> }`: 부모가 자식보다 앞에 오는 한 줄 배열. `root(side)`, `path(at, side)`, `children(Option<usize>)`.
- `struct Row { name, depth, parent: Option<usize>, end, left: Option<Found>, right: Option<Found>, state, trouble: Option<Trouble> }`(`end`는 그 아래 마지막 줄의 다음). `side()`, `is_dir()`, `name_on(side)`.
- `enum State { Same, OnlyLeft, OnlyRight, LeftNewer, RightNewer, Differs }`, `enum Trouble { Unread(Side, ErrorKind), Changing, OtherDisk, NameTwice, KindDiffers, Special }`.

- [x] **Step 1: 시험.** 시간이 2초 다른 같은 크기 → `Same`, 3초 → `LeftNewer`; 크기만 다름 → `Differs`; `content`면 시간이 달라도 내용이 같은 것 → `Same`, 크기와 시간이 같아도 내용이 다른 것 → `Differs`; 풀어진 `한글.txt`와 합친 `한글.txt` → 한 줄; 구분하는 쪽에 `a`와 `A`가 함께 → 하나는 짝, 하나는 `NameTwice`; 파일과 폴더 → `KindDiffers`; 같은 곳을 가리키는 링크 둘 → `Same`; 읽지 못한 폴더 → `Unread`이고 다른 쪽의 그 안은 `OnlyRight`가 아니다; 왼쪽 뿌리를 읽지 못함 → `Refused::Io`; 시스템의 것과 쓰는 중인 임시 파일은 줄이 없다.
- [x] **Step 2: 구현.** 두 쪽을 스레드 둘이 저마다 끝까지 읽고, 폴더마다 접은 이름으로 짝지어 자연 정렬 순서로 합친다(폴더 먼저). 재귀를 쓰지 않는다.
- [x] **Step 3: proptest.** 줄마다 두 쪽의 항목이 꼭 한 번씩 나오고, 왼쪽과 오른쪽을 바꾸면 상태도 거울처럼 바뀐다.

## Task 2: 할 일 (rf-sync)

**Files:**
- Create: `crates/rf-sync/src/plan.rs`, `crates/rf-sync/tests/plan.rs`

**Interfaces** (만든 모양):
- `enum Mode { Update, Mirror, Both }`, `enum Act`(그 줄에 할 일), `enum Choice`(사용자가 고르는 것), `struct Offers`(그 줄에 고를 수 있는 것들). 지우기는 한쪽에만 있는 줄에서만 고를 수 있다.
- `struct Plan`: `Plan::of(&Compared, Mode)`, `choose(&Compared, row, Choice)`(폴더면 그 아래 모두), `sums(&Compared) -> Sums`, `work(&Compared) -> Work`.
- `struct Work { folders: Vec<Folder { from, to }>, copies: Vec<Copy { from, to, over: Option<Seen> }>, deletes: Vec<Delete { path, seen: Seen }> }`, `enum Seen { File { size, modified }, Link { modified }, Folder { items, bytes, newest } }`. `Seen::now(provider, path, &entry, &cancel)`이 지금의 모습을 다시 셈한다. 모두 저널에 적을 수 있다(serde).

- [x] **Step 1: 시험.** 방식 셋과 상태의 표. 통째로 가는 폴더는 `copies` 하나, 자식 하나를 뺀 폴더는 `folders` 하나와 자식들. 읽지 못한 폴더나 남길 것이 든 폴더는 통째로 지우지 않는다. 덮어쓰는 `to`는 받는 쪽에 있는 그대로의 이름이다. 지울 것은 바뀌기 전까지만 그대로로 보인다.
- [x] **Step 2: proptest.** 임의의 나무와 임의의 고침: `work`를 두 나무에 그대로 해 보면 고친 대로의 결과가 되고, 남기기로 한 것은 하나도 바뀌지 않는다.

## Task 3: 동기화 작업 (rf-jobs)

**Files:**
- Create: `crates/rf-jobs/src/exec/sync.rs`, `crates/rf-jobs/tests/sync.rs`
- Modify: `crates/rf-jobs/src/{spec,undo,report,journal,claims,engine,lib}.rs`, `exec/{mod,transfer,scan,file,delete,undo,away}.rs`, rf-ui의 `words.rs`, `state/{jobs,undo_list}.rs`, `i18n/{ko,en}/{jobs,history,errors}.ftl`

**Interfaces** (만든 모양):
- `JobSpec::Sync(SyncSpec { left, right, work: rf_sync::Work, trash: bool, errors, verify })`, `JobKind::Sync`(이름 `sync`), 화면의 `JobWork::Sync`.
- `UndoRecord::Synced { items: usize, steps: Vec<UndoRecord> }`: 한 차례대로(자리를 내준 것의 `Trashed`, `Copied`, 지운 것의 `Trashed`) 쌓고 마지막 것부터 되돌린다. 되돌린 기록도 `Synced`다.
- `FailureReason::ChangedSinceCompared`. 다시 시도에 들지 않는다.

- [x] **Step 1: 시험.** 새 파일, 바뀐 파일, 지울 파일과 폴더를 한 작업으로 하고 한 번에 되돌리면 두 폴더가 처음과 같다(내용, 시간). 다시 실행도 된다. 비교한 뒤 바뀐 것과 새로 생긴 것은 덮어써지지도 지워지지도 않는다. 휴지통이 거절하면 옛 파일이 그대로다. 옛 파일이 휴지통에 간 뒤 이름 주기가 실패하면 옛 파일이 돌아온다. `trash: false`면 지우고 덮어쓰며, 되돌리기는 덮어쓴 수를 알린다.
- [x] **Step 2: 순서.** 폴더 → 복사 → 새 폴더의 날짜 → 지우기. 취소하면 남은 단계는 하지 않는다. 진행의 합계는 처음부터 모두 센다. 자리는 받는 디스크마다 한 번 본다.
- [x] **Step 3: 끊김.** 이름을 주는 모든 자리에서 끊어도 이어 하면 두 폴더가 계획대로 되고, 있던 것은 모두 휴지통에 있다. 되돌리기와 다시 실행이 단계 사이에서 끊겨도 이어진다. 저널의 `pinned` 시험을 더했다.

알려 둘 한계: 앱이 죽은 뒤 이어 한 작업의 되돌리기는 이어 한 뒤에 한 것만 되돌린다(앞의 것은 휴지통에 있다). 휴지통이 없는 디스크에서는 되돌리기가 사본을 지우지 않는다(복사의 되돌리기와 같다).

## Task 4: 창의 상태와 컨트롤러 (rf-ui)

**Files:**
- Create: `crates/rf-ui/src/compare.rs`(창의 순수한 상태), `compare/{rows,view}.rs`, `controller/compare.rs`, `state/compare.rs`, `words/compare.rs`, `i18n/{ko,en}/compare.ftl`, `state/tests/compare.rs`
- Modify: `keys.rs`, `state/{view_menu,list_menus,pane_menus,jobs}.rs`, `settings.rs`(마지막에 고른 방식과 기준), `words.rs`, `undo_list.rs`

**Interfaces:**
- Produces: `struct Comparing`(두 폴더, 기준, 방식, `Compared`, `Plan`, 펼친 줄, 보이는 상태들, 커서와 선택), `Comparing::{told, key, press, choose(Act), show(State, bool), sync() -> Vec<CompareEffect>}`, `enum CompareEffect { Compare(Ask), Stop, Submit(SyncSpec), Reveal(VPath), Close }`.

- [ ] **Step 1: 시험.** 두 패널에서 열기와 고른 둘에서 열기, 열 수 없는 곳의 까닭, 방식을 바꾸면 고친 것이 사라진다는 알림, 줄을 접고 펴기, 상태로 거르기(그 상태가 든 폴더는 보인다), 여러 줄을 골라 한 번에 바꾸기, 작업이 끝나면 다시 비교, 비교하는 동안 닫기.
- [ ] **Step 2: 구현.** 비교는 `Newest`의 작업 하나다(새 비교가 앞의 것을 그친다). 보이는 줄의 배열은 펼침과 거르기가 바뀔 때만 다시 만든다. 커밋.

## Task 5: 화면

**Files:**
- Create: `crates/rf-ui/ui/compare-window.slint`
- Modify: `ui/{app,icons,tr}.slint`, `ui_bridge.rs`, `windows.rs`, `tests/ui_smoke.rs`

- [ ] **Step 1: 창.** 위: 두 폴더의 경로와 바꾸기 단추, 기준(이름·크기·시간 | 내용까지), 방식 셋. 가운데: 상태마다의 수가 든 거르기 단추들과 표(이름 | 왼쪽 크기·날짜 | 할 일 | 오른쪽 크기·날짜). 아래: 합계, "옛 파일을 휴지통에 남기기", 다시 비교, 동기화. 상태는 색만이 아니라 아이콘과 낭독기의 말로도 다르다.
- [ ] **Step 2: 키.** ↑↓ Shift+↑↓ Home End PageUp PageDown, ←→ 접고 펴기, Space 건너뛰기와 처음 계획, Ctrl+→·Ctrl+←(macOS ⌘) 그쪽으로 복사, Delete 지우기, Ctrl+A, F5 다시 비교, 메뉴 키로 줄의 메뉴, Esc 닫기. `docs/ux/keyboard.md`에 절을 더한다.
- [ ] **Step 3: ui_smoke와 실제 앱.** 900×560, 130 %, 영어, 고대비. 커밋.

## Task 6: 마무리

- [ ] **측정.** 10만 + 10만의 비교, 창의 한 번 누르기, 10만 개의 작업과 되돌리기. CI의 `disks` 작업에서 ReFS와 서버 폴더의 시험을 함께 돈다.
- [ ] **리뷰 둘**(rf-sync와 작업 / 상태와 화면)과 지적 수정.
- [ ] **문서.** 이 계획의 진행 기록, README의 줄, `docs/ux/keyboard.md`.

## 진행 기록

- Task 1~2: `rf-sync`의 시험 26개. 파일 옆에 폴더가 있을 때 처음에는 "더 새롭다"고 했는데, 시간을 견줄 수 없는 것이라 언제나 "다름"과 까닭으로 바꿨다. 남길 것이 든 폴더를 통째로 지울 것으로 세는 잘못을 proptest가 찾았다.
- Task 3: `tests/sync.rs` 16개. 시험을 쓰다가 셋을 고쳤다. 받는 폴더마다 따로 빈 자리를 봐서, 합쳐서 모자란 것을 놓치고 폴더가 많으면 느렸다(받는 쪽마다 한 번으로). 되돌리기가 끊긴 뒤 이어 하면 이미 돌아온 파일을 "없다"고 알렸다. 그때 다시 실행하면 짝이 되는 사본 없이 원래 파일만 휴지통에 갈 수 있었다(그런 것은 기록에서 뺀다).
