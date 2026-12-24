# M2-14: 클라우드의 파일과 폴더별로 묶기 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 클라우드가 맡는 폴더(OneDrive, iCloud Drive, Dropbox, Google Drive)의 항목이 이 컴퓨터에 있는지를 아이콘으로 보이고(NAV-17), 하위 파일 모아 보기를 폴더별로 묶어 볼 수 있게 한다(FIND-06의 남은 부분).

**Architecture:**
- **클라우드의 상태는 목록을 읽을 때 함께 안다.** `Entry::cloud: Option<Cloud>`이고, 폴더 하나를 읽을 때 그 폴더가 클라우드의 것인지를 한 번 묻고(파일을 열지 않는다), 항목마다의 상태는 목록이 이미 준 속성으로 정한다. 클라우드의 폴더가 아니면 더 드는 일은 폴더마다 한 번뿐이다.
- **폴더별로 묶기는 정렬의 일이다.** `SortSpec::by_folder`가 줄들을 폴더끼리 모으고, 묶음의 머리는 그 폴더 자신의 줄이다. 줄의 종류가 새로 생기지 않으므로 고르기, 열기, 복사, 키보드가 그대로 듣는다.

**Tech Stack:** 새 크레이트는 없다. `windows` 크레이트의 `Win32_Storage_CloudFilters`(시험에서만).

**Spec:** docs/PRD.md NAV-17, FIND-06. WINX-10의 아이콘 오버레이(다른 프로그램이 그리는 표시)와 VIEW-03의 Office 미리 보기는 셸 확장을 부르는 별도 프로세스(VIEW-08)와 함께 다른 계획에서 한다.

## 이 계획의 결정 (사용자가 맡긴 것)

- **상태는 셋**이다: 온라인 전용(`Online`), 이 컴퓨터에 있음(`Local`), 항상 유지(`Kept`). 아이콘은 탐색기와 같은 뜻의 모양이다: 구름, 빈 원 속의 체크, 채운 원 속의 체크. 색이 아니라 모양으로 가른다.
- **이름 바로 뒤에 붙는다.** 열을 새로 두지 않는다: 열을 고르지 않은 사람에게도 보여야 하고, 클라우드가 아닌 폴더에서 빈 열이 남지 않는다. 화면 읽기에는 이름 뒤에 말로 붙는다.
- **"항상 유지"는 Windows에만 있다.** macOS 15에도 같은 기능이 있지만 앱이 그것을 묻는 공개된 방법이 없다. macOS에서는 둘만 보인다.
- **상태를 바꾸는 명령("항상 유지", "공간 확보")은 넣지 않는다.** 요구사항은 보이는 것까지다. 탐색기로 열기와 Finder로 열기가 이미 있다.
- **앱이 상태를 묻느라 파일을 내려받게 하지 않는다.** 폴더를 여는 것 말고는 항목을 열지 않는다.
- **모아 보기의 모습은 셋 가운데 하나다:** 파일만, 폴더도, 폴더별로. 묶음의 머리는 그 폴더에 바로 든 파일이 하나라도 보일 때만 나온다: 빈 폴더와 폴더만 든 폴더는 나오지 않고, 거르기로 파일이 다 가려진 폴더도 나오지 않는다. 고른 정렬은 묶음 안에서 듣고, 폴더의 순서는 늘 경로의 자연 정렬이다.
- 릴리스는 넣지 않는다.

## Global Constraints

- M2-10~M2-13의 Global Constraints가 모두 그대로 든다. 특히: UI 스레드는 디스크를 보지 않는다. 문구는 Fluent 파일에만 있다. 단축키는 `keys.rs`에만 있다. 새 설정 키는 없으면 처음 값이다.
- `unsafe`는 rf-platform에만 있다.
- 클라우드가 맡지 않는 폴더를 읽는 시간은 늘지 않는다: 10만 항목 목록에서 3 % 안쪽(Task 4에서 잰다).
- 시험은 실제 클라우드 계정과 네트워크에 닿지 않는다. Windows의 시험은 임시 폴더를 동기화 폴더로 등록했다가 끝나면 푼다.

## Review Focus

1. 온라인 전용 파일이 든 폴더를 열고, 고르고, 스크롤하기: 아무것도 내려받지 않는다(Task 1, 2).
2. 답하지 않는 클라우드(로그아웃, 앱이 꺼짐)의 폴더: 목록은 평소처럼 나오고, 상태는 아는 만큼만 보인다(Task 1).
3. 폴더별로 묶은 목록에서 모두 고르고 복사하기: 머리와 그 안의 파일을 함께 골라도 파일이 두 번 복사되지 않는다(Task 3).
4. 묶은 목록에서 이름을 바꾸거나 옮기거나 지워 어느 폴더의 마지막 파일이 없어지거나, 없던 폴더에 파일이 생길 때: 머리가 함께 사라지고 생긴다(Task 3).
5. 중복 제거를 쓰는 서버, OneDrive가 아닌 재분석 지점(ProjFS, 앱 실행 별칭)이 있는 폴더: 클라우드 아이콘이 붙지 않는다(Task 1).

---

### Task 1: 클라우드의 상태

**Files:** Create `crates/rf-platform/src/cloud.rs`. Modify `crates/rf-core/src/entry.rs`, `crates/rf-platform/src/{lib,attrs}.rs`, `crates/rf-platform/Cargo.toml`, `crates/rf-vfs/src/local/{list,mod,watch}.rs`.

**Interfaces:**
- Produces: `rf_core::Cloud::{Online, Local, Kept}`; `Entry::cloud: Option<Cloud>`(처음 값 `None`); `rf_platform::CloudFolder::of(dir: &Path) -> Option<CloudFolder>`(폴더가 클라우드의 것일 때만), `CloudFolder::state(&self, meta: &std::fs::Metadata) -> Option<Cloud>`.
- **Windows:** 폴더의 재분석 태그가 `IO_REPARSE_TAG_CLOUD`(0x9000001A, 넷째 자리의 값은 가리지 않는다: `tag & 0xFFFF_0FFF`)이면 클라우드의 폴더다. 항목은 `FILE_ATTRIBUTE_REPARSE_POINT`가 없으면 아직 올라가지 않은 것이라 `None`, `PINNED`(0x80000)이면 `Kept`, `RECALL_ON_DATA_ACCESS`·`RECALL_ON_OPEN`·`OFFLINE` 가운데 하나라도 있으면 `Online`, 아니면 `Local`이다. `PINNED`이면서 아직 다 내려받지 않은 것은 `Online`이다.
- **macOS:** 폴더가 `~/Library/Mobile Documents`나 `~/Library/CloudStorage` 아래이거나, `NSURLIsUbiquitousItemKey`가 참이면 클라우드의 폴더다(iCloud가 맡은 데스크탑과 문서 폴더). `SF_DATALESS`이면 `Online`, 아니면 `Local`이다.
- 그 밖의 시스템에서는 늘 `None`이다.
- `list`는 폴더마다 한 번 `CloudFolder::of`를 부른다. `stat`과 감시가 전하는 변경은 항목의 부모로 묻되, 감시는 폴더의 답을 지니고 있다가 쓴다.

- [ ] **Step 1: 시험을 먼저 쓴다.** `cloud.rs`의 `the_bits_tell_the_state`(표: 위의 규칙마다 한 줄, `PINNED|RECALL_ON_DATA_ACCESS`는 `Online`), `other_reparse_points_are_no_cloud`(중복 제거 0x80000013, ProjFS 0x9000001C, 앱 실행 별칭 0x8000001B); `#[cfg(windows)] a_sync_root_tells_its_files`(임시 폴더를 `CfRegisterSyncRoot`로 등록, `CfCreatePlaceholders`로 온라인 전용 하나, `CfConvertToPlaceholder`로 바꾼 파일 하나, `CfSetPinState`로 유지하는 파일 하나, 보통 파일 하나: `Online`, `Local`, `Kept`, `None`), 목록을 읽은 뒤에도 온라인 전용 파일은 온라인 전용이다; `#[cfg(target_os = "macos")] a_folder_of_a_cloud_is_known_by_its_place`(가짜 홈); rf-vfs의 `a_plain_folder_has_no_cloud`.
- [ ] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: the listing knows what is in the cloud`.

### Task 2: 아이콘

**Files:** Modify `crates/rf-ui/ui/{icons,types,file-list,file-grid,list-parts}.slint`, `crates/rf-ui/src/{ui_bridge,words,properties}.rs`, `crates/rf-ui/i18n/{ko,en}/*.ftl`, `docs/ux/keyboard.md`.

**Interfaces:**
- Consumes: Task 1의 `Entry::cloud`.
- Produces: `FileRow.cloud: int`(0 없음, 1 온라인 전용, 2 이 컴퓨터에 있음, 3 항상 유지), 아이콘 `cloud-online`, `cloud-local`, `cloud-kept`, `words::cloud_state(Cloud) -> &'static str`("온라인 전용", "이 컴퓨터에 있음", "항상 유지").
- 자리: 이름 뒤 6 px, 14 px 크기. 꼬리표("이름이 풀어짐", "없음")가 있으면 그 앞이다. 좁은 열에서는 이름이 먼저 줄고 아이콘은 남는다(꼬리표와 같은 규칙, `TagSizes`). 큰 아이콘 보기에서는 이름 줄의 앞이다.
- 속성 창에 "클라우드" 줄이 생긴다. 클라우드의 것이 아니면 줄이 없다.

- [ ] **Step 1: 시험을 먼저 쓴다.** `ui_smoke`의 `a_file_in_the_cloud_is_marked`(세 상태의 아이콘과 화면 읽기의 이름), `the_mark_stays_beside_a_long_name`; `ui_bridge`의 `a_row_tells_its_cloud_state`; `properties`의 `the_cloud_line_shows_for_a_cloud_s_item`.
- [ ] **Step 2:** 구현하고 통과시킨다. 앱에서 세 상태를 화면으로 본다(시험용 공급자로 만든 목록). 커밋 `feat: icons for what is in the cloud`.

### Task 3: 폴더별로 묶기

**Files:** Modify `crates/rf-vfs/src/sort.rs`, `crates/rf-ui/src/pane.rs`, `crates/rf-ui/src/pane/deep.rs`, `crates/rf-ui/src/loader.rs`, `crates/rf-ui/src/state/{deep,view,view_menu}.rs`, `crates/rf-ui/src/{settings,words,ui_bridge}.rs`, `crates/rf-ui/ui/{pane,file-list,tr}.slint`, `crates/rf-ui/i18n/{ko,en}/{deep,ui}.ftl`, `docs/ux/keyboard.md`.

**Interfaces:**
- Produces: `enum Flat { Files, All, ByFolder }`, `Asked::Flat(Flat)`(지금의 `Flat { folders }` 대신), `SortSpec::by_folder: bool`(처음 값 `false`), `FileRow.head: bool`, 메뉴 `view:deep-by-folder`("폴더별로 묶기")와 모아 보기 줄의 같은 단추.
- 순서: 묶음은 폴더의 경로(폴더의 줄은 자신의 경로, 나머지는 든 폴더의 경로)의 자연 정렬이고, 같으면 경로의 바이트로 가른다. 묶음 안은 머리가 먼저이고 그다음은 고른 정렬이다. 맨 위 폴더에 바로 든 파일은 머리 없이 맨 앞이다.
- 머리의 이름 칸은 맨 위 폴더에서부터의 경로("보고서/3월", Windows에서는 `보고서\3월`)이고 굵게 쓴다. 그 아래 파일은 한 칸 들어간다. 자세히 보기 말고 다른 보기 방식에서는 머리도 보통의 폴더다.
- 머리가 보이는지는 거른 뒤에 정한다: 다음 머리까지 보이는 줄이 없으면 가린다. 작업이 만든 파일의 폴더가 목록에 없으면 다시 볼 때(`Recheck`) 그 폴더의 줄도 함께 온다.
- 고른 모습은 다음 실행에도 남는다(`flat_with_folders`를 읽는 옛 설정은 그대로 뜻이 통한다).

- [ ] **Step 1: 시험을 먼저 쓴다.** `sort.rs`의 `rows_gather_by_folder`(내림차순에서도 폴더의 순서는 그대로), `folders_that_differ_in_case_alone_stay_apart`; `pane`의 `a_head_shows_only_over_its_files`, `a_filter_hides_the_head_of_what_it_hides`; `state/tests/deep.rs`의 `a_file_in_a_new_folder_brings_its_head`, `the_last_file_takes_its_head_along`, `all_chosen_is_copied_once`; `ui_smoke`의 `the_groups_have_heads`.
- [ ] **Step 2:** 구현하고 통과시킨다. 앱에서 한국어와 영어로 화면을 본다. 커밋 `feat: the flat view by folder`.

### Task 4: 측정, 리뷰, 문서

- [ ] **Step 1: 잰다.** 10만 항목 폴더의 목록을 전과 비교, 10만 파일(1천 폴더)을 묶어 놓고 정렬을 바꾸는 시간과 거르는 시간.
- [ ] **Step 2: 리뷰 둘**(하나는 상태와 목록, 하나는 화면과 묶기). 지적을 고친다.
- [ ] **Step 3:** 이 계획의 진행 기록과 계획 목록을 쓴다. 커밋 `docs: what M2-14 measured`.

## 진행 기록
