# M2-13: 모음 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 여러 곳의 파일과 폴더를 참조로 모아 두는 가상 폴더 "모음"을 만든다(FIND-07). 담거나 빼도 원본은 그대로이고, 앱에서 옮기거나 이름을 바꾼 원본은 따라가고, 사라진 원본은 "없음"으로 보인다.

**Architecture:**
- **모음 하나는 이름이 있는 참조의 목록**이고 주소는 `collection://<이름>`이다(`Scheme::Collection`은 `VPath`에 이미 있다). 이름이 곧 주소라서 탭, 방문 기록, 즐겨찾기, 폴더마다의 보기 방식이 따로 배울 것 없이 모음을 기억하고, 모음의 이름을 바꾸면 M2-12의 따라가기(`Moved`)가 그대로 듣는다.
- **보관:** 설정 폴더의 `collections.toml`. 설정 파일은 자주 다시 쓰므로 거기 넣지 않는다. 쓰는 방법(임시 파일, 내리기, 이름 바꾸기)과 못 쓰는 파일을 다루는 방법은 `settings.toml`과 같다.
- **목록:** 줄의 이름(`Entry::name`)은 원본의 온전한 경로이고 보이는 이름(`label`)은 원본의 이름이다. `Tab::path_of`가 그 주소를 돌려주므로 복사, 이동, 이름 바꾸기, 미리 보기는 원본에 그대로 듣는다. 하위 항목 모아 보기가 이미 여러 폴더의 줄을 이렇게 다룬다.

**Tech Stack:** 새 크레이트는 없다.

**Spec:** docs/PRD.md FIND-07, IDX-10의 "컬렉션으로 저장"(목록에서 모두 골라 담는 것으로 한다), 10장의 용어. 라벨·태그의 데이터베이스(META, M3)와 백업(BAK, M3)은 여기서 하지 않는다.

## 이 계획의 결정 (사용자가 맡긴 것)

- **화면의 이름은 "모음"**(영어 Collection)이다. 이름은 대소문자와 유니코드의 형태를 가리지 않고 서로 달라야 한다. 100자까지이고, 앞뒤의 빈칸은 뗀다.
- **담을 수 있는 것은 디스크의 파일, 폴더, 링크**다. 압축 파일 안의 항목, 휴지통의 항목, 드라이브, 다른 모음은 담지 않고 알린다. 모음 하나에 1만 개, 모음은 100개까지다.
- **Delete는 모음에서 뺀다.** 묻지 않고, 알림 "모음에서 뺐습니다. 원본은 그대로입니다 [되돌리기]"가 뜬다. 그 알림이 떠 있는 동안의 Ctrl+Z(⌘Z)는 그것을 되돌린다: 아니면 전에 한 파일 작업이 되돌아가 버린다. Shift+Delete는 아무것도 하지 않고 까닭을 말한다. 원본을 지우려면 메뉴의 "원본을 휴지통으로 보내기"를 고른다(평소의 확인을 거친다).
- **담는 길 셋:** 항목 메뉴의 "모음에 담기 ▸", 사이드바의 모음이나 모음을 보여 주는 패널에 끌어 놓기, 모음에서 붙여넣기. 셋 다 원본을 옮기지 않는다: 잘라낸 것을 붙여도 담기만 하고 잘라내기는 그대로 남는다. 이미 있는 참조는 다시 담지 않는다.
- **따라가기는 앱이 한 일만** 한다(이름 바꾸기, 이동, 합치기, 그 되돌리기와 다시 하기). 다른 앱이 옮기면 "없음"이 되고, 제자리로 돌아오면 다시 나타난다.
- **"없음"은 저절로 빠지지 않는다.** 드라이브를 뽑아도 그렇게 보이기 때문이다. 빈 곳 메뉴의 "없는 항목 모두 빼기"가 한꺼번에 뺀다(알림의 되돌리기가 있다).
- 모음 안의 순서는 다른 목록처럼 열로 정한다. 손으로 정한 순서는 두지 않는다.
- 릴리스는 넣지 않는다.

## Global Constraints

- M2-10~M2-12의 Global Constraints가 모두 그대로 든다. 특히: UI 스레드는 디스크를 보지 않는다. 문구는 Fluent 파일에만 있다. 단축키는 `keys.rs`에만 있다. 새 설정 키는 없으면 처음 값이다.
- 모음에 하는 일(담기, 빼기, 이름 바꾸기, 지우기)은 어떤 경우에도 원본을 바꾸거나 지우지 않는다.
- `collections.toml`을 읽지 못하면 그 파일 위에 쓰지 않는다. 형식이 깨졌으면 `.bak-<날짜>`로 옮기고 알린다.
- 답하지 않는 네트워크 드라이브가 모음 전체를 막지 않는다: 1초 안에 답하지 않은 것은 이름만으로 먼저 보인다.
- 시험은 실제 HOME, 네트워크, 휴지통에 닿지 않는다.

## Review Focus

1. 뺀 직후의 Ctrl+Z: 뺀 것이 돌아오고, 그 전의 파일 작업은 되돌아가지 않는다(Task 3).
2. 폴더를 다른 드라이브로 옮기거나 있던 폴더에 합쳐 옮겼을 때, 그 안의 파일을 담은 참조: 새 자리를 따라간다. 작업이 건너뛴 파일의 참조는 옛 자리에 남는다(Task 1).
3. 끊긴 네트워크 드라이브의 항목이 든 모음: 다른 줄은 바로 보이고, 그 줄은 나중에 채워지거나 "없음"이 된다(Task 2).
4. 창 둘에서 같은 모음에 담고 빼기: 두 창이 같은 것을 보여 주고, 나중에 저장한 쪽이 앞의 것을 지우지 않는다(Task 3).
5. 같은 이름의 파일이 여러 폴더에 있을 때 고르고 복사하기: 고른 바로 그 항목에만 듣고, 대상에서 이름이 겹치면 평소처럼 묻는다(Task 2, 3).

---

### Task 1: 모음과 그 파일

**Files:** Create `crates/rf-ui/src/collections.rs`. Modify `crates/rf-ui/src/{lib,settings}.rs`(쓰기 도우미를 함께 쓴다), `crates/rf-ui/src/state/follow.rs`.

**Interfaces:**
- Produces: `struct Kept { path: VPath, dir: bool }`, `struct Collection { name: String, items: Vec<Kept> }`, `struct Collections`(순서가 있는 목록)와 `get(&self, name: &str) -> Option<&Collection>`, `create(&mut self, name: &str) -> Result<(), BadName>`, `rename(&mut self, from: &str, to: &str) -> Result<(), BadName>`, `remove(&mut self, name: &str) -> Option<Collection>`, `add(&mut self, name: &str, items: Vec<Kept>) -> Added { added, already, over }`, `take_out(&mut self, name: &str, paths: &HashSet<VPath>) -> Vec<(usize, Kept)>`, `put_back(&mut self, name: &str, Vec<(usize, Kept)>)`, `follow(&mut self, &Moved) -> bool`; `BadName::{Empty, TooLong, Taken}`; `collection_path(name: &str) -> VPath`, `collection_at(&VPath) -> Option<&str>`; `load(config_dir) -> Loaded`, `to_text()`.
- `Moved`는 이동도 안다(`Moved::with_moves`): `UndoRecord::Moved`의 `moves`와 `copied_dirs`. 탭은 지금처럼 이름 바꾸기만 따라가고, 모음은 둘 다 따라간다.
- 파일의 모양: `version = 1`, `[[collection]]`마다 `name`과 `items = [{ at = "local:…", dir = true }]`. 모르는 키는 남겨서 되쓴다. 읽을 수 없는 주소의 항목도 남긴다.

- [x] **Step 1: 시험을 먼저 쓴다.** `collections.rs`의 `names_are_told_apart_as_the_disk_would_not`(`사진`의 두 형태, `Work`와 `work`), `an_item_is_kept_once`, `what_was_taken_out_goes_back_to_its_place`, `the_file_is_read_as_it_was_written`, `what_a_newer_version_wrote_stays`, `a_broken_file_is_moved_aside`; `follow.rs`의 `a_kept_file_follows_a_move`, `a_file_in_a_merged_folder_follows`, `what_the_move_left_stays`.
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: collections and the file they are kept in`.

### Task 2: 모음의 목록

**Files:** Modify `crates/rf-core/src/entry.rs`, `crates/rf-ui/src/{loader,pane,format,ui_bridge}.rs`, `crates/rf-ui/src/pane/deep.rs`, `crates/rf-ui/src/state/view.rs`, `crates/rf-ui/ui/list-parts.slint`.

**Interfaces:**
- Consumes: Task 1의 `Collections`, `collection_at`.
- Produces: `Entry::missing: bool`(처음 값 `false`), `LoadRequest::kept: Option<Arc<[Kept]>>`(모음의 목록을 달라는 요청), `Tab::is_collection()`, `Tab::gathers()`(하위 항목 모아 보기, 찾은 목록, 모음: 줄마다 폴더가 다르다), `Paths`의 셋째 꼴(줄의 이름이 주소다), `FileRow.missing`과 꼬리표 "없음".
- 일꾼은 드라이브(공유 폴더)마다 따로 본다. 1초가 되면 그때까지 안 것으로 `Listed`를 보내고, 나머지는 이름만 있는 줄로 넣었다가 `Changes`로 채운다. 떠난 탭의 일꾼은 다음 항목에서 멈춘다.
- 경로 열(`Column::Path`)이 이름 다음에 저절로 보이고, 정렬은 이름(`label`)과 폴더로 된다. `.deep().is_some()`을 묻는 곳 가운데 "줄마다 폴더가 다르다"는 뜻인 곳은 `gathers()`로 바꾼다.

- [x] **Step 1: 시험을 먼저 쓴다.** `loader`의 `a_collection_lists_items_of_many_folders`, `what_is_gone_is_told`, `a_drive_that_does_not_answer_holds_nothing_up`(시험용 공급자가 `stat`을 붙든다), `the_work_stops_for_a_tab_that_left`; `pane`의 `rows_of_one_name_stay_apart`, `a_row_is_at_its_own_address`; `ui_smoke`의 `a_missing_item_is_marked`.
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: a pane can list a collection`.

### Task 3: 모음에서 할 수 있는 일

**Files:** Create `crates/rf-ui/src/state/collections.rs`. Modify `crates/rf-ui/src/{words,dialogs}.rs`, `crates/rf-ui/src/state/{mod,beside,follow,jobs,clipboard,drag,drop_rule,pick,shell,deep,trash,address,favorites}.rs`, `crates/rf-ui/src/controller.rs`, `crates/rf-ui/src/controller/beside.rs`, `crates/rf-ui/i18n/{ko,en}/collections.ftl`(새 영역).

**Interfaces:**
- Consumes: Task 1, 2.
- Produces: `AppState::{collections, add_to_collection(name, items), take_out(side), take_out_missing(side), collection_refusal(side, &Command)}`, `ToastAction::PutBack { name, items }`, `Effect::SaveCollections`, `Effect::KeepInCollection { name, paths }`(끌어 놓은 경로가 폴더인지 일꾼이 본다), `DropSpot::Collection { name }`과 모음을 보여 주는 패널에 놓기.
- 막는 것(알림): 새 폴더, 새 파일, 여기에 풀기, 여기로 이동, Shift+Delete, 하위 항목 모아 보기, 하위 폴더에서 찾기, 터미널에서 열기(빈 곳에서), 모음을 대상으로 한 이동과 압축.
- 다른 패널이 모음일 때 위치 고르기 창은 휴지통일 때처럼 다른 곳에서 시작한다.
- 다시 읽는 때: 앱의 작업이 그 항목에 닿았을 때(닿은 것만 다시 본다), 창이 앞으로 올 때, F5. 감시는 하지 않는다.
- 창이 여럿이면 `take_shared`와 함께 `Collections`도 나눈다. 저장은 앱에 하나인 `Saver`가 차례대로 한다.

- [x] **Step 1: 시험을 먼저 쓴다.** `delete_takes_out_and_leaves_the_original`, `undo_after_taking_out_puts_it_back_and_undoes_no_job`, `undo_goes_back_to_the_jobs_once_the_notice_is_gone`, `what_is_pasted_is_kept_and_the_cut_stays`, `a_drop_keeps_and_moves_nothing`, `what_cannot_be_kept_is_told`, `a_renamed_original_is_followed`, `a_moved_original_is_followed`, `a_deleted_original_shows_as_missing`, `another_window_shows_the_same`, `a_renamed_collection_keeps_its_tabs_and_view`, `the_tabs_of_a_removed_collection_go_back`.
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: keeping items in collections`.

### Task 4: 사이드바와 메뉴

**Files:** Modify `crates/rf-ui/src/{places,tree,ui_bridge,words}.rs`, `crates/rf-ui/src/state/{sidebar,sidebar_menus,list_menus,view_menu,drag}.rs`, `crates/rf-ui/ui/{sidebar,icons,app,tr}.slint`, `crates/rf-ui/i18n/{ko,en}/{collections,ui}.ftl`, `docs/ux/keyboard.md`.

**Interfaces:**
- Consumes: Task 3의 명령.
- Produces: `PlaceKind::Collection`과 머리 "모음"(최근 폴더 다음, 드라이브 앞; 모음이 하나도 없으면 보이지 않는다), 줄의 메뉴(열기, 반대 패널에 열기, 이름 바꾸기, 모음 지우기…), 항목 메뉴의 "모음에 담기 ▸"(모음들, 새 모음…)과 모음 안에서의 "모음에서 빼기", "원본을 휴지통으로 보내기", "파일 위치 열기", 빈 곳 메뉴의 "없는 항목 모두 빼기", 보기 메뉴의 "모음 ▸"(모음들, 새 모음…: 키보드의 길).
- 모음 지우기는 묻는다: "모음 '이름'을 지울까요? 담긴 항목 N개의 원본은 그대로입니다."
- 경로 줄은 "모음 › 이름"이고, 주소창에 `모음\이름`을 적어 갈 수 있다.

- [x] **Step 1: 시험을 먼저 쓴다.** `the_sidebar_shows_the_collections`, `there_is_no_head_without_a_collection`, `a_new_collection_takes_the_chosen_items`, `removing_one_asks_and_leaves_the_originals`, `the_address_of_a_collection_is_read_back`, 두 언어의 메뉴 문구, 끌어서 사이드바의 모음에 놓기(`ui_smoke`).
- [x] **Step 2:** 구현하고 통과시킨다. 앱에서 세 폴더의 파일을 끌어 담고, 옮기고, 지우고, 되돌려 보고 스크린숏으로 확인한다. 커밋 `feat: collections in the sidebar and the menus`.

### Task 5: 측정, 리뷰, 문서

- [x] **Step 1:** 1만 개가 든 모음을 여는 시간, 담고 저장하는 시간, 1만 개를 옮긴 작업이 끝날 때 창이 하는 일의 시간을 잰다.
- [x] **Step 2:** 코드 리뷰를 맡기고, 심각과 중요를 고친다.
- [x] **Step 3:** 이 문서에 수치와 리뷰를 적고, docs/ux/keyboard.md에 손으로 볼 것을 더한다. 커밋 `docs: what M2-13 measured`.

## 만들면서 바뀐 것

- **줄의 이름은 주소(URI)가 아니라 시스템의 온전한 경로다**(`row_name`, `row_path`). 거르기와 정렬이 이름을 볼 때 `%20` 같은 것이 끼어들지 않는다.
- **`Entry::missing`은 `Option<Missing>`이다.** 꼬리표가 둘이다: "없음"(`Gone`)과 "연결 안 됨"(`Offline`: 드라이브나 공유 폴더가 지금 없다). "없는 항목 모두 빼기"는 `Gone`만 뺀다: 뽑아 둔 드라이브의 항목이 한꺼번에 사라지지 않는다.
- `LoadRequest::kept`는 `Option<Arc<Items>>`이고 `Collection::items()`가 그대로 빌려준다. 1만 개를 베끼지 않는다.
- **답하지 않는 드라이브 하나를 기다리는 스레드는 모두 합쳐 4개까지다**(`Asking`). 목록을 몇 번 다시 읽어도 늘지 않는다.
- 경로 줄은 `모음\이름`(Windows 밖에서는 `모음/이름`) 한 조각이다. "모음"만으로는 갈 곳이 없어서 나누지 않았다. 탭의 이름은 모음의 이름이다.
- 끌어 놓기에 `DropSpot::Collection`을 따로 두지 않았다. 사이드바의 모음은 나무의 한 줄이고 그 경로가 모음의 주소다. 배지는 "모음에 담기 → 이름"이다.
- 저장하고 알리는 일은 `Effect::CollectionsChanged(Option<Renamed>)`, 끌어 놓은 것을 일꾼이 보는 일은 `Effect::Collect(Collecting)`이다. 앱이 끝날 때 파일에 마지막 변경이 없으면 한 번 더 쓴다.
- **"모음 ▸"은 보기 ▸ 폴더 트리 ▸ 안에 있다.** 보기 메뉴의 맨 위에는 가장 작은 창에서 한 줄도 더 들어가지 않는다. 사이드바의 빈 곳 메뉴에도 "새 모음…"이 있다: 첫 모음을 만들 때는 사이드바에 모음의 머리가 아직 없다.
- 완전 삭제와 `--cleanup --backup-settings`의 백업은 모음도 설정 옆에 `<이름>-collections.<확장자>`로 남긴다.
- 사이드바의 순서는 만든 순서다.
- 위치 고르기 창의 "열린 탭"과 "반대편 패널"에는 모음이 나오지 않는다. 모음은 복사와 이동의 대상이 아니다.
- **앱에서 써 보고 고친 것 넷:** 다음 실행 때 모음 탭이 홈으로 바뀌던 것(`Loader::look_at`이 모음을 "드라이브 없음"으로 보았다), 좁은 경로 열이 앞부분만 보여 같은 이름의 두 파일을 가를 수 없던 것(이제 끝이 보인다: "…/coltry/업무"), 빈 모음의 안내 글이 좁은 패널에서 양쪽이 잘리던 것, 없는 항목을 빼고도 "원본은 그대로입니다"라고 하던 것.

## 진행 기록

- **커밋.** `f3d7322`(Task 1~3), `01440a3`(Task 4), 그다음 리뷰의 지적을 고친 것과 이 기록.
- **잰 것**(Linux, 최적화한 빌드, 디스크 캐시가 데워진 상태):

  | 일 | 시간 |
  |---|---|
  | 폴더 100개에 흩어진 실제 파일 1만 개의 모음을 여는 시간 | 28~33 ms |
  | 담을 1만 개를 일꾼이 보는 시간 | 14~21 ms |
  | 1만 개를 담는 동안 창이 하는 일 | 12 ms |
  | 1만 개를 적은 파일(598 kB)을 쓰는 시간 / 읽는 시간 | 23~26 ms / 46~55 ms |
  | 1만 개 빼기 / 되돌리기 | 3 ms / 4 ms |
  | 담긴 것 1만 개를 옮긴 작업이 끝날 때 창이 하는 일(모두 5만 개가 담겨 있을 때) | **45 ms** |
  | 담기지 않은 10만 개를 옮긴 작업이 끝날 때(위와 같을 때) | 54 ms |
  | 담긴 것과 상관없는 이름 바꾸기 하나가 끝날 때 | 11 ms |

  굵은 줄은 처음에 **176초**였다. 옮긴 것마다 담긴 것을 모두 견주었기 때문이다. 이제 옮긴 경로로 담긴 것을 바로 찾는다(`Moved::by`).
- **리뷰 둘**(데이터와 화면). 원본을 잃거나 바꾸는 길은 둘 다 찾지 못했다. 중요 9, 사소 13을 찾았고 모두 고쳤다.
  - **되돌리기의 차례.** 두 번 빼고 Ctrl+Z를 두 번 누르면 둘째는 상관없는 파일 작업을 되돌렸고, 담은 뒤의 Ctrl+Z도 그랬다. 이제 담기와 빼기가 파일 작업과 한 줄로 이어진다: 엔진의 기록에 번호가 있고(`HistoryOrder`), 모음의 변경은 그때의 번호를 적어 둔다(`collections/past.rs`). Ctrl+Y도 같다.
  - **따라가기.** 있던 폴더에 합쳐진 이동을 되돌리면 모음은 합쳐진 폴더를 계속 가리켰다. 파일이 없는 폴더를 합치면, 그리고 끊겼다가 이어 한 이동에서 앞선 실행이 옮긴 것은 따라가지 않았다. Windows와 macOS에서도 경로를 글자 그대로 견주었다. 새 모음의 이름을 묻는 동안 옮긴 것도 놓쳤다. 모두 따라간다(`Moved::folders`, `Moved::before`, `path_key.rs`, `JobReport::moved_before`).
  - **휴지통에 놓기.** 모음의 줄을 사이드바의 휴지통에 놓으면 원본이 버려졌다. Delete는 빼기만 하므로 어느 쪽인지 알 수 없다: 받지 않고 두 메뉴를 알린다.
  - **드라이브.** 서버의 한 곳이 답하지 않으면 그 서버의 모든 항목이 "연결 안 됨"이 됐다: 이제 드라이브의 맨 위를 한 번 더 본다. 답하지 않는 항목 하나가 붙여넣기 전체를 붙들었다: 1초 동안 아무 답이 없으면 그대로 담는다.
  - **파일.** 읽을 수 있는 크기(32 MB)보다 큰 모음 파일을 쓸 수 있었다: 한도를 128 MB로 올리고 그보다 큰 것은 쓰지 않는다. 앱 안의 완전 삭제는 백업한 두 파일을 모두 알린다.
  - **말.** 담지 못한 까닭, 압축 파일이 생긴 폴더, 속성과 알림에 나오던 `collection://…`, 목록을 읽는 동안의 "없는 항목 모두 빼기", 모음을 지운 뒤 제자리로 가던 뒤로 가기.
- **하지 않은 것.** 앱이 이동 도중에 죽은 뒤 사용자가 이어 하지 않고 그 작업을 버리면, 이미 옮긴 항목은 따라가지 않고 "없음"으로 남는다: 그 작업의 보고가 없다. 파일이 없는 폴더를 합친 이동을 되돌렸다가 다시 하면 그 폴더도 그렇다. 되돌릴 수 있는 것은 앱이 도는 동안의 서른 번이다.
- **CI에서 배운 것.** `01440a3`의 두 실패는 시험의 잘못이었다: 글꼴 높이의 반올림(33과 17), macOS의 긴 임시 폴더 경로.
