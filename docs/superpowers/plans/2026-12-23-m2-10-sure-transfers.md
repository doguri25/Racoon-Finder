# M2-10: 믿을 수 있는 전송 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 복사한 것을 다시 읽어 맞는지 확인하고(XFER-08), 끊긴 작업을 하던 곳부터 이어서 하고(XFER-10), 서로 다른 디스크의 작업은 함께, 같은 디스크의 작업은 차례로 한다(XFER-02).

**Architecture:**
- **확인**은 `rf-jobs`의 `copy_file` 한 곳에 든다. 쓰면서 원본의 해시를 만들고, 임시 파일을 디스크에 내린 뒤 캐시를 거치지 않고 다시 읽어 견준 다음에야 이름을 바꾼다. 원본 삭제는 지금처럼 그 뒤다.
- **이어 하기**는 저널의 새 기록 `Partial`이 받친다. 큰 파일은 일정한 양마다 디스크에 내리고 "여기까지 썼다"와 그 부분의 해시를 적는다. 다시 실행한 작업은 임시 파일을 넘겨받아 그 뒤부터 쓴다.
- **디스크별 일정**은 엔진의 큰 작업 레인 하나를 "차지할 디스크"를 보고 고르는 일꾼 여럿으로 바꾼다. 어느 디스크인지는 `rf-platform`이 알고, 묻는 일은 UI 스레드 밖에서 한다.

**Tech Stack:** `xxhash-rust`, `blake3`, `sha2`(모두 `rf-ui`가 이미 쓰는 것과 같은 판).

**Spec:** docs/PRD.md XFER-02·08·10, DND-06, REL-01. 속도(XFER-03·04·05)는 M2-11이다.

## 이 계획의 결정 (사용자가 맡긴 것)

- **확인은 "이동할 때만"이 기본이다.** 이동은 원본이 사라지므로 PRD대로 켠다. 작업 패널의 메뉴 "복사한 뒤 확인"에서 이동할 때만 / 항상 / 하지 않음을 고른다. 같은 볼륨의 이동은 이름만 바뀌므로 확인할 것이 없다.
- **해시는 xxHash3가 기본이다.** BLAKE3와 SHA-256은 같은 메뉴에서 고른다.
- **맞지 않으면 그 파일을 처음부터 두 번 더 복사한다.** 그래도 맞지 않으면 실패로 남기고 원본은 그대로 둔다.
- **이어 하는 것은 64 MB 이상의 파일이다.** 그보다 작은 것은 처음부터 다시 해도 금방이다. 드문 파일(빈 곳이 있는 파일)은 처음부터 다시 한다.
- **다시 실행할 때 이미 끝난 것은 묻지 않고 지나간다.** 대상에 크기와 수정 시각이 원본과 같고 작업을 건 뒤에 생기거나 바뀐 파일이 있으면 끝난 것이다. 그 전부터 있던 파일이면 내용을 견준다(처음에는 크기와 시각만 보았다. 리뷰 뒤에 바꿨다). 이동이 원본을 지우기 직전에 끊겼으면 언제나 두 파일의 내용을 견준 뒤에 지운다.
- **드라이브나 네트워크의 연결이 끊기면 작업이 기다린다.** 실패로 넘기지 않고 "연결을 기다리는 중"을 보이다가, 돌아오면 이어서 한다. 기다리는 동안 취소할 수 있다.
- **어느 디스크인지 모르면 차례로 한다.** 네트워크 위치는 서버와 공유 이름이 디스크 하나다.
- **한 번에 도는 큰 작업은 넷까지다.** "항상 함께"를 골라도 같다.
- 되돌리기는 다시 실행한 작업이 한 일만 되돌린다. 앞서 끝난 것은 그대로 남는다.
- 릴리스는 넣지 않는다.

## Global Constraints

- M2-02의 Global Constraints가 모두 그대로 든다(이름의 철자, UI 스레드가 파일을 만지지 않기, `keys.rs`, Fluent, 새 설정 키, 테스트의 격리).
- 저널의 형식은 1 그대로다. 앞 버전은 모르는 기록을 건너뛰고, 새 버전은 앞 버전의 저널을 읽는다. 기본값인 새 필드는 쓰지 않는다.
- 반쯤 쓴 파일은 결코 마지막 이름을 갖지 않는다. 원본은 대상이 디스크에 있고 (켰으면) 확인된 뒤에만 지운다.
- `JobEngine::submit`은 파일도 디스크도 만지지 않는다.
- `unsafe`는 `rf-platform`에만 있다.

## Review Focus

1. 다시 실행하는 사이에 원본이 바뀐 큰 파일: 앞부분을 이어 쓰지 않고 처음부터 복사한다(Task 2).
2. 정전 뒤 길이만 맞고 내용이 0인 임시 파일: 적힌 해시와 달라서 처음부터 복사한다(Task 2).
3. 대답이 없는 네트워크 드라이브의 작업이 대기열 앞에 있을 때: 다른 디스크의 작업이 오래 막히지 않는다(Task 4).
4. USB를 뽑았다가 다른 드라이브 문자로 꽂았을 때: 작업은 계속 기다리고, 취소하면 임시 파일 말고는 남는 것이 없다(Task 3).
5. 확인하는 중에 멈추거나 취소할 때: 1초 안에 멈추고 대상에 아무것도 남지 않는다(Task 1).

---

### Task 1: 확인 (XFER-08)

**Files:** Create `crates/rf-jobs/src/exec/check.rs`, `crates/rf-platform/src/uncached.rs`. Modify `crates/rf-jobs/src/{spec,report,progress,lib}.rs`, `crates/rf-jobs/src/exec/{mod,file}.rs`, `crates/rf-jobs/Cargo.toml`, `crates/rf-vfs/src/{provider,local}.rs`, `crates/rf-platform/src/lib.rs`.

**Interfaces:**
- Produces: `spec::Verify { No, Xxh3, Blake3, Sha256 }`(기본 `No`), `TransferOptions::verify: Verify`(기본이면 쓰지 않는다); `Stage::Verify`, `FailureReason::{NotTheSame, CopiedAgain}`(뒤의 것은 다시 복사해 맞은 파일의 경고다); `Progress::checking: bool`(지금 다시 읽는 중인가. 확인하는 파일의 바이트는 절반을 쓸 때, 절반을 다시 읽을 때 센다); `Provider::open_read_back(&self, path) -> Result<Box<dyn Read + Send>>`(기본은 `open_read`); `rf_platform::open_uncached(path: &Path) -> io::Result<Uncached>`(`Read`)

- [x] **Step 1: 시험을 먼저 쓴다.** `a_verified_copy_reads_its_file_back`, `a_copy_that_reads_back_wrong_is_made_again`, `three_wrong_copies_fail_and_the_source_of_a_move_stays`, `the_holes_of_a_sparse_file_count_in_its_hash`, `a_cancel_while_checking_leaves_nothing`, `a_spec_without_verify_is_written_as_before`, `an_uncached_reader_gives_every_byte`(크기 0, 1, 4095, 4096, 4097, 3 MB + 1).
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: a copy is read back before it takes its name`.

### Task 2: 이어 하기 (XFER-10)

**Files:** Create `crates/rf-jobs/src/exec/partial.rs`, `crates/rf-jobs/src/exec/transfer/again.rs`, `crates/rf-jobs/tests/resume.rs`. Modify `crates/rf-jobs/src/{journal,engine,control,progress,spec}.rs`, `crates/rf-jobs/src/exec/{mod,check,file,scan,transfer}.rs`, `crates/rf-vfs/src/{provider,local}.rs`.

**Interfaces:**
- Consumes: Task 1의 해시.
- Produces: `spec::Partial { source, size: u64, modified: SystemTime, temp: VPath, end: u64, xxh3: u64 }`, `Record::Partial { job, partial }`(같은 임시 파일은 마지막 것만 남긴다), `Record::Named { job, source, target }`(작업이 고른 번호 붙은 이름); `IncompleteJob::{named, partials, rest() -> JobSpec}`; `TransferSpec::resumes: Option<Box<Resumes>>`(`Resumes { since: SystemTime, named: Vec<TransferItem>, partials: Vec<Partial> }`, 없으면 쓰지 않는다); `Checkpoints { from, bytes: u64, time: Duration }`(기본 64 MB, 64 MB, 5초), `EngineConfig::checkpoints`; `Control::{cut_off(), is_cut_off()}`; `WriteStream::checkpoint(&mut self) -> Result<bool>`(기본 `Ok(false)`); `Provider::open_resumed(&self, path, at: u64) -> Result<Box<dyn WriteStream>>`(기본 `Unsupported`)

- [x] **Step 1: 시험을 먼저 쓴다.** `a_large_copy_cut_off_goes_on_where_it_was`(읽은 바이트를 센다), `a_source_that_changed_is_copied_anew`, `a_partial_file_with_other_bytes_is_copied_anew`, `a_dismissed_job_leaves_no_partial_file`, `what_was_done_is_passed_over_when_a_copy_runs_again`(규칙마다), `a_move_cut_off_before_its_delete_compares_and_deletes`, `a_moved_item_is_no_failure_when_the_move_runs_again`, `a_journal_of_the_last_version_is_read`, `the_users_cancel_keeps_nothing`.
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: a job cut off goes on where it was`.

### Task 3: 끊긴 연결 기다리기

**Files:** Create `crates/rf-platform/src/mount.rs`, `crates/rf-jobs/src/exec/away.rs`, `crates/rf-jobs/tests/away.rs`. Modify `crates/rf-core/src/error.rs`, `crates/rf-vfs/src/{provider,local/mod}.rs`, `crates/rf-jobs/src/{control,engine,testkit}.rs`, `crates/rf-jobs/src/exec/{mod,file,partial}.rs`, `crates/rf-ui/src/{jobs,words}.rs`, `crates/rf-ui/i18n/{ko,en}/{errors,jobs}.ftl`.

**Interfaces:**
- Produces: `ErrorKind::Disconnected`, `Error::may_be_gone()`; `rf_platform::Mount`(`of(&Path)`, `root()`, `is_there()`), `Provider::{mount(&self, path) -> Option<Mount>, is_mounted(&self, &Mount) -> bool}`; `ExecEvent::Away(bool)`, `JobState::Away`, `Patience { look, settle }`; 안에서만 `Ctx::{learn_places, judge, waits_for_place}`

- [x] **Step 1: 시험을 먼저 쓴다.** `the_errors_of_a_lost_drive_are_told_apart`(세 OS의 번호), `a_copy_waits_for_its_drive_and_goes_on`, `a_job_that_waits_can_be_cancelled`, `a_missing_file_is_no_lost_drive`.
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: a job waits for a drive that went away`.

### Task 4: 디스크별 일정 (XFER-02)

**Files:** Create `crates/rf-platform/src/disk.rs`, `crates/rf-jobs/src/claims.rs`, `crates/rf-jobs/tests/schedule.rs`. Modify `crates/rf-platform/src/{lib,mount,win_util}.rs`, `crates/rf-vfs/src/{lib,provider,local/mod}.rs`, `crates/rf-jobs/src/{engine,lib,testkit}.rs`.

**Interfaces:**
- Produces: `rf_platform::DiskId(String)`, `rf_platform::disk_of(path: &Path) -> io::Result<DiskId>`; `Provider::disk(&self, path) -> Option<DiskId>`(기본 `None`); `claims::Scheduling { Auto, Together, InOrder }`, `JobEngine::set_scheduling(&self, Scheduling)`

규칙: 큰 작업은 자기가 만지는 디스크를 모두 차지한다. 앞에 있는 작업과 겹치는 디스크가 없고 도는 작업과도 겹치지 않으면 시작한다. 디스크를 모르는 작업은 모두와 겹친다. 디스크를 아직 알아내지 못한 작업도 모르는 것으로 친다.

- [x] **Step 1: 시험을 먼저 쓴다.** 다른 디스크의 작업이 함께 돌고 같은 디스크의 작업은 순서를 지킨다, 멈추거나 취소하거나 옮긴 작업, 답이 없는 디스크, 모르는 디스크, 넷까지 함께, 하나씩, 복사하는 것을 먼저 지우지 않는다(`tests/schedule.rs`); `the_disk_of_this_machine_is_known`(OS마다).
- [x] **Step 2:** 구현하고 통과시킨다. 커밋 `feat: jobs on different disks run together`.

### Task 5: 화면과 설정

**Files:** Create `crates/rf-ui/src/controller/transfers.rs`. Modify `crates/rf-ui/src/{settings,jobs,lib,controller}.rs`, `crates/rf-ui/src/state/{jobs,view_menu,drag,clipboard,pick,unpack,beside,mod}.rs`, `crates/rf-ui/src/controller/{menus,persist}.rs`, `crates/rf-ui/ui/tr.slint`, `crates/rf-ui/i18n/{ko,en}/ui.ftl`, `docs/ux/keyboard.md`.

설정 파일의 표 `[transfers]`: `verify = "moves" | "always" | "never"`, `verify_with = "xxh3" | "blake3" | "sha256"`, `scheduling = "auto" | "together" | "in-order"`(기본이면 쓰지 않는다). 메뉴: 보기 ▸ 설정 ▸ 복사와 이동 ▸ "복사한 뒤 확인", "작업 순서". 상태: "확인하는 중", "연결을 기다리는 중". 다시 실행을 묻는 창의 설명은 이어서 한다고 바뀐다.

- [x] **Step 1: 시험을 먼저 쓴다.** `moves_are_verified_unless_the_user_says_no`, `the_picker_and_a_drop_check_what_the_settings_say`, `each_choice_of_the_menu_is_kept_and_marked`, `the_bar_counts_the_reading_back`, `a_job_that_waits_for_its_drive_says_so`, `the_new_transfer_settings_round_trip`, `two_running_jobs_show_both`.
- [x] **Step 2:** 구현하고, 앱을 띄워 세 테마와 두 언어로 본다. 커밋 `feat: the job panel shows checking, waiting and order`.

### Task 6: 끊어 보기, 측정, 리뷰, 문서

- [x] 앱을 복사 도중에 1분 동안 거듭 죽이고(`SIGKILL`) 다시 실행해, 끝난 뒤 두 폴더가 같은지 본다.
- [x] 1 GB 파일과 작은 파일 1만 개로 확인을 켰을 때와 껐을 때의 시간을 잰다.
- [x] 전체 시험, 네 대상의 clippy, `cargo deny`. 리뷰 하나.
- [x] 이 계획의 기록.

## 진행 기록

- **Task 1.** 되돌리기가 옮긴 것을 되돌려 놓을 때는 설정과 상관없이 늘 xxHash3로 확인한다. 압축 파일에 넣는 것은 확인하지 않는다: 다시 읽어 견주려면 압축을 풀어야 해서, 따로 할 일이다. Windows는 버퍼를 거치지 않는 읽기(되지 않는 드라이브는 보통 읽기), macOS는 `mmap`과 `msync(MS_INVALIDATE)`와 `F_NOCACHE`, Linux는 `posix_fadvise(DONTNEED)`로 디스크에서 읽는다.
- **Task 2.** 시험은 `tests/resume.rs`에 있다. 앞 버전의 저널은 `format_1_is_pinned`가 지킨다: 앞 버전이 쓴 줄은 한 글자도 바뀌지 않았고 새 줄 둘이 늘었다.
  - **적는 때:** 64 MB를 더 썼고 5초가 지났을 때 디스크에 내리고 적는다. 앱이 끝나며 끊을 때는 그 자리를 바로 적는다. 다시 실행하면 임시 파일을 읽어 적힌 해시와 견준 뒤 그 뒤부터 쓴다.
  - **번호 붙은 이름도 적는다.** 적지 않으면 "둘 다 두기"로 복사하다 끊긴 작업이 같은 파일의 사본을 하나 더 만든다.
  - **폴더:** 끊긴 작업이 만든 폴더는 다시 실행한 작업이 다 채운 뒤에 원본의 시각을 받는다. 만든 시각을 말하지 않는 파일 시스템에서는 그 폴더의 시각이 새것으로 남는다.
  - **이동:** 원본이 없고 대상이 있으면 이미 옮긴 것이다. 원본이 있던 폴더까지 없으면(뽑힌 드라이브) 실패로 알린다.
  - **작업을 버리면** 이어 하려고 남겨 둔 파일을 지운다. 대기열에서 취소해도 같다.
  - 압축 파일에 넣는 작업은 처음부터 다시 한다: 새 압축 파일을 다 만든 뒤에야 바꾸므로 끊긴 작업이 남긴 것이 없다.
- **Task 3.** 복사·이동·삭제·압축 작업은 시작할 때 자기가 만지는 볼륨을 일련번호(Windows)나 UUID(macOS, Linux)로 기억한다. 한 단계가 실패하면 그 볼륨이 모두 있는지 보고, 없으면 돌아올 때까지 1초마다 본 뒤 그 단계를 다시 한다.
  - **오류 번호만 믿지 않는다.** 뽑힌 드라이브의 경로는 흔히 "없는 파일"이라고만 한다. 그래서 볼륨이 있는지를 직접 묻는다. 거꾸로 "입출력 오류"는 상한 자리에서도 나므로, 볼륨이 3초 뒤에도 있으면 그 오류로 실패한다. 그 3초는 작업마다 한 번만 기다린다: 죽어 가는 디스크의 파일 수천 개에서 거듭 기다리지 않는다.
  - **같은 볼륨만 돌아온 것이다.** 같은 드라이브 문자에 다른 USB를 꽂으면 계속 기다린다. 같은 USB를 다른 문자로 꽂아도 기다린다: 작업의 경로는 앞의 문자를 가리킨다.
  - **응답이 없는 서버:** 5초 안에 답이 없으면 없는 것으로 친다. 묻는 일은 다른 스레드가 하므로 취소는 바로 된다.
  - **큰 파일**은 디스크에 내렸다고 적어 둔 자리부터 이어 쓴다. 적은 것이 없으면 처음부터 쓴다.
  - 이름 바꾸기, 만들기처럼 한 번에 끝나는 작업은 기다리지 않고 실패한다.
- **Task 4.** 큰 작업의 줄(`LaneId::MAIN`)에서 넷까지 함께 돈다. 작업을 받을 때 디스크를 묻지 않고, 다른 스레드가 물어 적어 둔다. 그래서 `submit`은 여전히 아무것도 만지지 않는다.
  - **디스크의 이름:** Windows는 물리 디스크 번호, macOS는 `disk3`, Linux는 파티션이 든 장치, 네트워크는 서버 이름이다. 한 서버의 공유 폴더 둘은 디스크 하나로 본다.
  - **답이 없는 디스크:** 시간을 재지 않는다. 모르는 작업은 도는 것이 없을 때만 시작하고, 뒤의 작업도 그 작업을 앞지르지 않는다. 디스크가 답하지 않는 작업이 줄 앞에 있으면 그 작업이 시작해서 연결을 기다린다(Task 3). 연결을 기다리는 작업은 디스크를 쓰지 않는 것으로 치므로, 그동안 뒤의 작업이 먼저 간다.
  - **같은 항목을 만지는 작업은 어느 설정에서도 순서를 지킨다.** 복사를 걸고 곧바로 원본을 지우면 복사가 먼저다. 이름의 대소문자는 가리지 않는다.
  - 줄에서 앞의 64개까지만 살핀다.
- **Task 5.** 메뉴를 작업 패널이 아니라 보기 ▸ 설정 ▸ **복사와 이동**에 두었다. 패널은 작업이 있을 때만 보여서, 처음 복사하기 전에는 고를 수 없다. 설정 메뉴에 있던 "복사·이동 오류는 파일마다 묻기"와 "복사·이동 창을 최근 위치의 첫 폴더로 열기"도 그 아래로 옮겼다.
  - **확인 설정**은 그 뒤에 시작하는 작업부터, **작업 순서**는 이미 대기 중인 작업에도 바로 듣는다.
  - 압축을 푸는 것은 복사로 친다. 압축 파일 안의 파일을 열려고 임시로 푸는 것은 확인하지 않는다.
  - "다시 시도"로 만든 작업은 처음 작업의 확인 설정을 따른다.
- **Task 6.**
  - **끊어 보기:** 복사와 이동을 무작위 시점에 `SIGKILL`로 끊고 다시 실행하기를 되풀이했다. 이름이 겹치는 파일, 빈 폴더, 링크, 큰 파일이 든 폴더로, 확인을 켠 것과 끈 것을 섞었다. 고치기 전 440번, 리뷰의 지적을 고친 뒤 171번을 끊었고, 끝난 작업 112개 모두 두 폴더가 같고 임시 파일이 남지 않았다.
  - **확인에 드는 시간**(4코어 가상 머신, 원본은 메모리에 있음, 세 번씩):

    | 대상 | 1 GB 파일, 확인 끔 → 켬 | 작은 파일 1만 개(160 MB), 확인 끔 → 켬 |
    |---|---|---|
    | 디스크 | 0.9~1.0초 → 1.6~1.7초 | 4.4~8.9초 → 13.6~14.6초 |
    | 메모리 | 0.7~0.9초 → 1.0~1.1초 | 0.4초 → 1.5~1.6초 |

    작은 파일이 느린 것은 M2-11에서 줄인다.
  - **리뷰:** 심각 4, 중요 7, 사소 8. 하나를 빼고 모두 고쳤다. 원본이나 사용자의 파일을 잃을 수 있던 것은 이렇다.
    - 대상 폴더가 원본 폴더 자신을 가리키는 이동을 이어 하면 하나뿐인 파일을 "이미 옮긴 것"으로 보고 지웠다. 이제 두 폴더가 하나인지 먼저 본다.
    - 뽑았다가 다시 꽂은 드라이브는 마지막 몇 파일의 이름을 잃을 수 있는데, 그래도 원본을 지웠다. 이제 지우기 전에 사본이 있는지 보고, 기다린 적이 있으면 내용도 견준다. 이미 센 파일도 드라이브가 돌아오면 2분 전 것까지 살펴 없는 것을 다시 만든다.
    - 기다리는 사이에 바뀐 원본을 이어 써서 앞뒤가 다른 파일이 되었다. 이제 다시 할 때마다 원본을 새로 본다.
    - 앞선 실행이 옮긴 파일을 같은 이름의 다른 항목이 덮어썼다. 앞선 실행이 놓은 것과 사용자가 그 뒤에 고친 사본은 "덮어쓰기"를 골랐어도 묻는다.
  - **그 밖에 고친 것:**
    - 링크나 다른 경로로 같은 폴더를 만지는 두 작업도 순서를 지킨다.
    - 뽑힌 드라이브로 가는 다음 작업은 실패하지 않고 같이 기다린다. 기다리는 작업은 네 자리를 차지하지 않는다.
    - 이어 하는 작업은 전에 쓰던 볼륨이 모두 있을 때까지 기다린다. 그때 못 지운 임시 파일도 그 뒤에 지운다.
    - 되돌리기도 드라이브를 기다린다. 뽑힌 드라이브의 파일을 "이미 없는 것"으로 넘기지 않는다.
    - 서버가 이름을 바꿔 놓고 오류라고 답하면 된 것으로 친다.
    - 응답 없는 드라이브에는 한 번만 묻고 답을 기다린다.
  - **고치지 않은 것:** 이어 하는 작업은, 작업을 건 뒤에 사용자가 대상 자리에 만든 폴더를 자기가 만든 것으로 보고 원본 폴더의 시각과 속성을 줄 수 있다. 가리려면 만든 폴더를 모두 저널에 적어야 하는데, 달라지는 것은 그 폴더의 시각과 속성뿐이다.
