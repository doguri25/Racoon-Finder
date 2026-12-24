# M2-12: 풀어진 한글 이름과 날짜·크기 표기 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Mac에서 온 `ㅎㅏㄴㄱㅡㄹ.txt` 같은 이름을 알아보고, 한 번에 합치고, 복사할 때 저절로 합친다(I18N-04). 날짜·숫자·크기는 사용자의 시스템이 쓰는 대로 보인다(I18N-03).

**Architecture:**
- **이름:** 합치는 규칙은 `rf-vfs`의 `names` 하나다. 목록은 보이는 줄에서만 그 이름이 풀어졌는지 본다. 합치기는 새 작업(`JobSpec::ComposeNames`)이고, 그 되돌리기 기록(`UndoRecord::RenamedMany`)은 일괄 이름 변경(REN-05, M3)도 쓸 모양이다. 복사할 때 합치기는 전송의 옵션 하나이고, 대상의 이름을 만드는 자리에서만 한다.
- **표기:** `rf-platform::region`이 시스템의 날짜·시각 무늬와 숫자 기호를 한 번 읽는다. `rf-ui::format`이 그 무늬로 적는다. 줄마다 시스템에 묻지 않는다.

**Tech Stack:** 새 크레이트는 없다. `rf-platform`에 `windows`의 기능 `Win32_Globalization`(없으면)과 `objc2-foundation`의 `NSDateFormatter`·`NSNumberFormatter`를 더한다.

**Spec:** docs/PRD.md I18N-03·04, ARC-06, REN-02의 한글 NFC, OPS-12. 압축 파일은 이미 된다: 풀 때 합치는 설정은 M2-02가, 만들 때 합쳐 적는 것은 M2-03이 했다. FTP의 이름(I18N-07의 나머지)은 M4다.

## 이 계획의 결정 (사용자가 맡긴 것)

- **합치기는 붙이기만 한다.** NFC 변환은 호환 한자(`樂` U+F914 등)를 다른 글자로 바꾸는데, 그런 글자는 건드리지 않는다. 풀어진 자모와 결합 부호를 앞 글자에 붙이는 것만 한다. 한글은 결과가 NFC와 같다.
- **복사할 때 합치기**(보기 ▸ 설정 ▸ 복사와 이동)는 macOS에서는 켜져 있고 다른 시스템에서는 꺼져 있다. macOS의 디스크는 두 이름을 하나로 치므로 합쳐도 달라지는 것이 없다. Windows에서는 다른 이름이 되므로 말없이 바꾸지 않는다: 표시를 보고 사용자가 합친다. 켜면 대상이 NTFS, ReFS, FAT, exFAT, SMB일 때만 듣는다(I18N-04). 같은 볼륨 안의 이동은 이름을 그대로 둔다.
- **표시**는 이름 뒤의 작은 꼬리표 "자모"다. Windows와 Linux에서는 켜져 있고 macOS에서는 꺼져 있다: 거기서는 거의 모든 한글 이름이 그렇고 문제도 되지 않는다. 보기 ▸ 설정 ▸ 풀어진 한글 이름 표시로 바꾼다.
- **합치는 명령**은 "풀어진 한글 이름 합치기…"다. 고른 것 가운데 그런 이름이나 폴더가 있을 때만 오른쪽 클릭 메뉴에 보인다. 창에서 폴더 안까지 할지 고른다(폴더를 골랐으면 켜져 있다).
- **합친 이름을 다른 항목이 이미 쓰고 있으면** 그 항목은 그대로 두고 실패로 알린다. 번호를 붙이지 않는다: 두 이름이 똑같아 보여서, 어느 것이 무엇인지 사용자가 봐야 한다.
- **날짜와 시각은 시스템의 짧은 표기**로 한다(한국어 Windows는 `2026-12-24 오후 3:05`). 보기 ▸ 설정 ▸ 날짜와 크기에서 지금의 `2026-12-24 15:05`로 바꿀 수 있다. 무늬를 읽을 수 없거나 모르는 글자가 있으면 지금의 표기로 간다. 작업 로그와 파일 이름의 날짜는 언제나 지금의 표기다.
- **크기는 셋 가운데 고른다:** `KB`(1024씩, 지금), `KiB`(1024씩), `KB`(1000씩). Windows와 Linux는 첫째, macOS는 셋째가 처음 값이다: Finder와 같은 수가 보인다.
- **숫자의 자리 기호와 소수점**도 시스템을 따른다.
- 릴리스는 넣지 않는다.

## Global Constraints

- M2-10과 M2-11의 Global Constraints가 모두 그대로 든다. 특히: 저널의 형식은 1 그대로이고, 새 필드는 처음 값일 때 적지 않는다. 새 설정 키는 없으면 처음 값이고, 판 번호를 올리지 않는다.
- 이름을 합치는 일은 어떤 경우에도 있는 항목을 바꾸거나 지우지 않는다(`RenameMode::NoReplace`).
- 유니코드가 아닌 이름은 건드리지 않는다.
- 10만 개 폴더를 여는 시간과 굴리는 시간(PERF-04)이 달라지지 않는다.
- 시험은 이 컴퓨터의 지역 설정에 기대지 않는다: 시험에서는 무늬를 정해 준다.

## Review Focus

1. APFS에서 풀어진 이름을 합칠 때: 두 이름이 같은 파일이라 `이미 있음`이 나오지 않고 이름의 글자가 정말 바뀐다(Task 3).
2. 한 폴더에 `한글.txt`가 두 형태로 다 있을 때(NTFS, ext4): 어느 것도 덮이거나 사라지지 않는다. 합치기와 복사 모두(Task 3, 4).
3. 폴더와 그 안을 함께 합칠 때, 그 폴더를 보고 있는 다른 탭: 새 이름의 폴더를 계속 보여 준다(Task 5).
4. 합치다가 취소하거나 앱이 꺼졌을 때: 이미 합친 것은 되돌릴 수 있고, 다시 하면 나머지만 한다(Task 3).
5. 드문 날짜 무늬(따옴표 안의 글자, 요일, 두 자리 연도, 달 이름): 틀린 날짜를 보이느니 지금의 표기로 간다(Task 1).

---

### Task 1: 날짜와 숫자의 무늬

**Files:** Create `crates/rf-platform/src/region.rs`, `crates/rf-ui/src/format/{pattern,style}.rs`. Modify `crates/rf-platform/{Cargo.toml,src/lib.rs}`, `crates/rf-ui/src/{format,i18n,words,search,settings}.rs`.

**Interfaces:**
- Produces: `rf_platform::Region { date, time, am, pm, days, long_days, group, groups, decimal }`, `rf_platform::region() -> Option<Region>`. 무늬의 글자는 두 시스템 모두 유니코드의 것(`y M d H h m a`, 따옴표)으로 맞춘다: Windows는 `GetLocaleInfoEx(LOCALE_SSHORTDATE, LOCALE_SSHORTTIME, …)`의 `t`·`tt`를 `a`로 바꾼다. macOS는 `NSDateFormatter`의 짧은 무늬다. Linux는 `None`이다.
- Produces: `format::Pattern::new(&Region) -> Option<Pattern>`(모르는 글자, 두 자리가 아닌 분, 빠진 해·달·날이면 `None`), `Pattern::write`, `Pattern::write_time`
- Produces: `format::Style::new(FormatSettings, Option<&Region>)`, `format::use_style(Style) -> bool`: 앱 전체의 표기를 정한다. `format_time`, `format_moment`, `format_size`, `i18n::number`가 따른다. 정하지 않으면 지금의 표기다(시험이 그렇다). 시험에서는 스레드마다 따로다.
- 작업 로그의 시각과 이름, 설정 백업의 이름은 이 표기를 거치지 않는다: 언제나 지금의 표기다.

- [x] **Step 1: 시험을 먼저 쓴다.** 흔한 지역의 짧은 날짜(`yyyy-MM-dd`+`a h:mm` → `2026-12-24 오후 3:05`, `yyyy. M. d.`+`a h:mm`, `M/d/yyyy`+`h:mm a`, `dd.MM.yyyy`+`HH:mm`, `d/M/yy`), 자정과 정오, 따옴표 안의 글자, 모르는 글자의 거절, 단위마다의 크기, 지역의 자리 묶음.
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: dates, numbers and sizes as the system writes them`.

### Task 2: 표기를 고르는 설정

**Files:** Create `crates/rf-ui/src/controller/formats.rs`. Modify `crates/rf-ui/src/{settings,controller,lib}.rs`, `crates/rf-ui/src/state/{view,view_menu}.rs`, `crates/rf-ui/src/controller/menus.rs`, `crates/rf-ui/ui/tr.slint`, `crates/rf-ui/i18n/{ko,en}/{ui,format}.ftl`.

**Interfaces:**
- Consumes: Task 1의 `Style`.
- Produces: 설정 표 `[format]`의 `dates = "system" | "iso"`, `sizes = "kb" | "kib" | "decimal"`; 메뉴 보기 ▸ 설정 ▸ 날짜와 크기, 항목의 ID `dates:NAME`과 `sizes:NAME`
- 고르면 열린 창의 목록, 상태 표시줄, 미리 보기가 바로 바뀐다. 날짜 열의 처음 너비는 그 무늬의 가장 긴 날짜에 맞춘다. 사용자가 바꾼 너비는 그대로 둔다: 처음 너비인 열은 파일에 `0`으로 적고, 앞 버전이 적은 처음 너비(126)도 처음 너비로 읽는다.
- 앱이 떠 있는 동안 시스템의 지역 설정을 바꾸면 다음에 켤 때, 또는 이 메뉴에서 다시 고를 때 따라간다.
- 찾기의 크기 칸(`10MB`)은 고른 단위로 읽는다. `KiB`로 적으면 언제나 1024씩이다.

- [x] **Step 1: 시험을 먼저 쓴다.** 고른 것이 남는지, 앞 버전의 파일이 시스템의 표기로 열리는지, 열린 창이 바로 바뀌는지, 긴 날짜가 열에 들어가는지.
- [x] **Step 2:** 구현하고 통과시킨다. 앱에서 세 가지를 켜 보고 스크린숏으로 확인한다. 커밋은 Task 1과 함께.

### Task 3: 합치는 규칙과 작업

**Files:** Modify `crates/rf-vfs/src/{names,lib}.rs`, `crates/rf-jobs/src/{spec,undo,journal,engine,claims,report,testkit}.rs`, `crates/rf-jobs/src/exec/{away,mod,undo}.rs`. Create `crates/rf-jobs/src/exec/compose.rs`, `crates/rf-jobs/tests/compose.rs`.

**Interfaces:**
- Produces: `rf_vfs::composed(name: &OsStr) -> Option<OsString>`(바뀔 것이 없거나 유니코드가 아니면 `None`; ASCII 이름은 훑기만 한다)
- Produces: `JobSpec::ComposeNames { items: Vec<VPath>, inside: bool }`: 안의 것부터 바깥으로 하나씩 이름을 바꾼다. 링크는 따라가지 않고 그 이름만 바꾼다. 다른 볼륨이 걸린 폴더에는 들어가지 않는다. 결과의 `outputs`는 고른 항목의 새 경로다. 줄은 `LaneId::QUICK`이고, `inside`면 `MAIN`이다.
- Produces: `UndoRecord::RenamedMany { items: Vec<MovedItem> }`: 바꾼 순서대로 적고, 거꾸로 되돌린다. 그 사이에 바뀐 것은 건드리지 않고 알린다.
- 이름이 겹치면 `FailureReason`은 있는 `AlreadyExists`의 것을 쓴다.

- [x] **Step 1: 시험을 먼저 쓴다.** `rf-vfs`의 `jamo_are_joined`(`한글`, 받침 없는 것, 옛한글은 그대로), `what_is_whole_stays`(호환 한자, `가`, `é`, 이모지), `marks_are_joined`(`é`, `が`); `tests/compose.rs`의 `a_tree_is_composed_from_the_inside`, `only_the_items_when_not_inside`, `a_name_that_is_taken_is_left_and_told`, `both_forms_in_one_folder_are_both_kept`, `one_undo_brings_every_name_back`, `a_cancelled_job_can_be_undone`, `a_job_that_was_cut_off_does_the_rest`, `an_item_of_an_archive_is_refused`; macOS의 CI에서 `the_letters_change_on_a_disk_that_takes_both_for_one`.
- [x] **Step 2:** 구현하고 통과시킨다. 저널의 모양은 `what_joins_the_letters_of_names_is_pinned`가 지킨다. 커밋 `feat: a job that joins the letters of split names`.

### Task 4: 복사할 때 합치기

**Files:** Modify `crates/rf-jobs/src/{spec,testkit}.rs`, `crates/rf-jobs/src/exec/{scan,transfer,undo}.rs`, `crates/rf-jobs/src/exec/transfer/{mover,again,put}.rs`. Create `crates/rf-jobs/tests/compose_copy.rs`.

**Interfaces:**
- Consumes: Task 3의 `composed`.
- Produces: `TransferOptions::compose: bool`(처음 값 `false`는 적지 않는다). `exec::scan::name_there(name: &OsStr, joins: bool) -> Cow<OsStr>`가 대상의 이름을 만드는 단 하나의 자리다. 대상 볼륨의 `FsKind`가 NTFS, ReFs, Fat32, ExFat, Smb일 때만 합친다.
- 고른 항목의 대상(`TransferItem::target`)도 작업이 시작할 때 합친다. 미리 살피기(이름의 길이, 겹치는 두 이름)는 합친 이름으로 한다. 이어 하는 작업은 같은 옵션으로 같은 이름을 만든다.
- 옵션이 켜진 복사는 언제나 합친 이름을 쓴다. 예전에 풀어진 이름으로 복사해 둔 것이 대상에 있으면 그것은 그대로 옆에 남고, 꼬리표로 알아볼 수 있다: 이름이 다른 파일이므로 덮어쓸지 묻지도 않는다.
- 원본 옆에 만드는 사본은 풀어진 이름에 번호를 붙인다: 거기서 합치면 번호 없이 똑같아 보이는 두 이름이 된다.

- [x] **Step 1: 시험을 먼저 쓴다.** `a_copy_to_a_windows_disk_joins_names`(가짜 볼륨 이름으로), `a_copy_to_another_disk_keeps_them`, `a_move_within_a_disk_keeps_them`, `two_forms_that_become_one_meet_the_rule`(묻기, 건너뛰기, 번호, 덮어쓰기), `a_job_that_was_cut_off_knows_its_files`, `a_small_file_in_a_group_is_joined_too`.
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: copies can join the letters of split names`.

### Task 5: 화면

**Files:** Create `crates/rf-ui/src/state/{compose,follow}.rs`. Modify `crates/rf-ui/src/{pane,history,words,settings,jobs,dialogs}.rs`, `crates/rf-ui/src/state/{mod,shell,list_menus,jobs,beside,favorites,view_menu}.rs`, `crates/rf-ui/src/state/view/store.rs`, `crates/rf-ui/ui/{list-parts,app,tr}.slint`, `crates/rf-ui/i18n/{ko,en}/{names,jobs,history,ui}.ftl`, `crates/rf-platform/src/{fsops,watch/windows,trash/windows}.rs`.

**Interfaces:**
- Consumes: Task 3의 작업, Task 4의 옵션.
- Produces: `FileRow.split: bool`과 꼬리표, `[view] mark_split_names`, `[transfers] compose_names`, 명령 `compose-names`, 있는 확인 창의 새 물음 `ConfirmPurpose::ComposeNames`(고른 것 가운데 풀어진 이름의 수, "폴더 안의 이름도 합치기", 합치기·취소)
- 끝나면 합친 항목이 새 이름으로 골라져 있고, 알림에 되돌리기가 있다.
- **따라가기**(`state/follow.rs`): 전에는 보고 있는 폴더의 이름을 앱이 바꾸면 그 탭이 위의 폴더로 물러났다. 이제 작업이 끝난 보고(`Renamed`, `RenamedMany`; 되돌리기와 다시 하기도)에서 옛 경로 → 새 경로를 뽑아, 그 안을 보던 탭, 방문 기록, 즐겨찾기, 최근 폴더, 폴더마다의 보기 방식의 경로를 바꾼다. 작업이 끝나기 전에 폴더가 사라진 것을 안 탭은 물러난 자리를 적어 두었다가 되돌아온다. 다른 창의 작업도 같다. 경로를 하나씩 견주지 않고 탭의 경로와 그 위 폴더들만 표에서 찾으므로, 10만 개의 이름을 바꾼 보고에도 멈추지 않는다.
- **Windows의 감시:** Windows는 안에 열린 것이 있는 폴더의 이름을 바꾸지 않는데, 앱의 감시가 그 폴더를 열고 있다. 그래서 `rename_no_replace`가 거절되면 그 아래의 감시만 잠깐 폴더를 놓고 다시 한다. 휴지통으로 보낼 때는 처음부터 놓는다. 그 뒤 감시는 그 자리에 폴더가 있으면 이어지고(놓친 것이 있을 수 있으므로 목록을 다시 읽는다), 없으면 끝난다.

- [x] **Step 1: 시험을 먼저 쓴다.** `a_split_name_is_marked`(켜고 끄기까지), `the_command_shows_only_when_there_is_something_to_join`, `the_window_says_how_many`, `what_is_in_the_folders_is_joined_when_the_user_wants_it`, `the_joined_items_stay_selected`; `tests/follow.rs`의 일곱; `rf-platform`의 `a_folder_above_a_watched_one_can_be_renamed`, `a_watch_goes_on_after_a_rename_that_failed`, `watches_come_and_go_during_renames`, `a_folder_above_a_watched_one_goes_to_the_trash`.
- [x] **Step 2:** 구현하고 통과시킨다. 앱에서 풀어진 이름 1만 개가 든 폴더로 해 보고 스크린숏으로 확인한다. 커밋 `feat: split names are marked and can be joined`.

### Task 6: 측정, 리뷰, 문서

- [x] **Step 1:** 10만 개 폴더(절반이 풀어진 한글 이름)의 줄을 만드는 시간을 꼬리표를 켜고 끄며 잰다. 1만 개를 합치는 시간을 잰다.
- [x] **Step 2:** 코드 리뷰를 맡기고, 심각과 중요를 고친다.
- [x] **Step 3:** 이 문서에 수치와 리뷰를 적고, docs/ux/keyboard.md에 실제 Mac과 Windows에서 손으로 볼 것을 더한다. 커밋 `docs: what M2-12 measured`.

## 진행 기록

### 측정

이 컴퓨터(4코어 가상 머신, ext4, 최적화한 빌드), 세 번씩:

| 무엇 | 시간 |
|---|---|
| 10만 개(절반이 풀어진 이름)를 정렬해 목록에 올리기 | 37 ms |
| 화면 하나(40줄)를 만들기, 꼬리표 끔 | 0.21~0.22 ms |
| 화면 하나(40줄)를 만들기, 꼬리표 켬 | 0.25~0.26 ms |
| 폴더와 그 안의 이름 1만 개 합치기 | 0.11초 |
| 그것을 되돌리기 | 0.13~0.14초 |
| 이름 10만 개를 합친 작업이 끝날 때 창이 하는 일 | 43~47 ms |

이름이 풀어졌는지는 보이는 줄에서만 보므로, 꼬리표가 더하는 것은 항목의 수와 상관없이 화면마다 0.04 ms다. 60 Hz의 한 장면은 16.7 ms다(PERF-04). 여는 길에는 더한 것이 없다.

앱에서 1만 개가 든 폴더로 해 보았다: 꼬리표, 메뉴, 창, 알림, 그 폴더를 보던 다른 패널과 뒤 탭의 따라가기, 되돌리기가 모두 뜻대로다. 하다가 고친 것: 되돌린 뒤 미리 보기의 항목 수가 10,000이 아니라 9,986이었다. 이름을 바꾸는 동안 센 값이 남은 것이다. 이제 작업이 끝나면 미리 보기의 폴더를 다시 센다.

### 리뷰

둘에게 나누어 맡겼다(작업 엔진과 플랫폼 코드, 화면). 고친 것은 이렇다.

작업:

- **두 원본이 한 이름이 될 때의 다시 시도**(심각). `한글.txt`의 두 형태를 덮어쓰기로 복사하다 둘째가 실패하면, 다시 시도가 첫째의 사본을 덮어썼다. 이동이면 첫째가 사라진다. 대소문자만 다른 두 이름도 같았다(합치기와 상관없이 전부터 있던 것). 이제 한 이름이 될 수 있는 원본이 있던 작업은 그것을 기억하고(`JobReport::one_name`), 다시 시도는 덮어쓰지 않고 묻는다.
- **합치다가 끊긴 작업**은 끊기기 전에 합친 이름을 되돌리기에서 빠뜨렸다. 이제 폴더마다 이름을 바꾸기 전에 무엇을 바꿀지 저널에 적고(`Record::Names`), 이어서 한 작업의 되돌리기 하나가 모두 되돌린다. 실패한 이름만의 다시 시도도 같은 이름들을 안다.
- **합친 이름으로 만든 사본**은 되돌리기의 "복사본 삭제"가 원본과 견주지 못해 지우지 않았다. 이제 합친 이름으로도 찾는다. 원본이 둘 가운데 어느 것인지 모를 때만 남긴다.
- 들어가지 않는 파일을 미리 빼 두면 같은 이름이 되는 다른 원본까지 빠졌다. 이제 원본마다 본다.
- 끊긴 이동을 이어서 할 때 이미 옮긴 것이 두 형태 가운데 어느 것인지: 이름만 바꾼 이동이면 원래 이름, 복사한 이동이면 합친 이름을 먼저 본다.
- **Windows의 감시.** 이름을 바꾸는 순간에 막 시작하던 감시는 비켜서지 않아 이름 바꾸기가 실패할 수 있었다. 이제 시작하는 중인 것도 기다렸다 비켜서게 하고, 이름 바꾸기를 0.15초까지 다시 해 본다.
- 이름 100개가 넘는 합치기와 그 되돌리기는 빠른 줄이 아니라 보통 줄에 선다.

화면:

- 폴더의 이름을 바꾸면 **다른 창**에서 그 폴더의 보기 방식이 사라졌다. 어느 창이 먼저 소식을 듣든 이제 남는다.
- **하위 폴더까지 찾은 목록**에서 꼬리표와 명령이 폴더의 이름까지 보았다. 이제 항목의 이름만 본다.
- **크기를 적는 칸**(찾기, 압축 파일 나누기)은 쉼표를 자리 기호로, 점을 소수점으로만 읽었다. 이제 앱이 보여 주는 표기대로 읽는다: 독일어 표기에서 `1,5 GB`는 1.5 GB이고, `1.5 GB`는 틀린 숫자라고 알린다. 안내의 보기(`1.5 GB`)도 그 표기다.
- 다른 앱이 지운 폴더에서 나온 탭이, 나중에 시작한 상관없는 작업 때문에 엉뚱한 곳으로 돌아갈 수 있었다. 이제 나올 때 돌고 있던 작업만 본다.
- 사용자가 날짜 열을 0.11.0의 너비와 똑같게(126) 맞추면 처음 너비로 돌아갔다.
- 미리 보기의 폴더를 다시 세는 일은 앱이 끝나는 동안에는 하지 않고, 창을 숨긴 동안에는 창이 다시 보일 때 한다.

CI에서 나온 것(모두 시험의 문제): macOS의 디스크는 두 형태를 하나로 치고, macOS에서는 합치기가 처음부터 켜져 있다. 두 형태를 한 폴더에 두는 시험은 그런 디스크에서 건너뛰고, 붙여넣기 시험은 그 시스템의 처음 값과 견준다.

고치지 않은 것:

- 합친 이름으로 복사하며 있던 폴더와 합쳐졌고, 그 안에 풀어진 이름의 항목이 있었으면, 되돌리기가 휴지통을 쓸 수 없을 때 묻는 "복사본 삭제"는 그 항목의 원본을 찾지 못한다. 사본이 남고, 남았다고 알린다.
- HFS+ 디스크는 이름을 스스로 풀어서 적는다고 알려져 있다. 거기서는 합쳐도 풀어진 채로 남을 것이다. 확인할 디스크가 없었다.
