# M2-03: 압축 파일 만들기와 안에서 고치기 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 고른 항목을 ZIP·7z·TAR로 압축하고(ARC-03), 있는 ZIP·7z 안에 넣고 그 안의 항목을 지우고 이름을 바꾸고(ARC-04), 끌어 놓을 때 "압축해서 넣기"를 고를 수 있다(DND-04).

**Architecture:**
- 압축 파일을 쓰는 일은 `rf-archive`가, 무엇을 넣을지 걷고 묻고 멈추고 알리는 일은 `rf-jobs`가 한다. 둘은 `rf-vfs`의 `Packing`으로만 만난다: 작업이 항목을 하나씩 건네고, `Packing`이 형식에 맞게 적는다.
- 만들기는 새 작업 `JobSpec::Pack`이다. 대상 옆의 임시 파일(`*.rfpart`)에 쓰고, 끝나야 제 이름을 갖는다(XFER-07).
- 안에서 고치기에는 새 작업이 없다. 대상이나 원본이 압축 파일 안인 전송·삭제·이름 바꾸기·새 폴더 작업이 그 압축 파일을 **새로 한 번 써서** 바꾼다: 그대로인 항목은 풀지 않고 바이트째 옮기고, 끝나면 원래 파일과 원자적으로 바꾼다. 그래서 붙여넣기, 끌어 놓기, F7·F8, Delete, F2가 지금의 길로 온다.

**Tech Stack:** 이미 쓰는 `zip` 9.10의 `ZipWriter`, `sevenz-rust2` 0.29의 `ArchiveWriter`(기능 `compress`), `lzma-rust2`의 `XzWriter`, `flate2`, `ruzstd`의 `FrameCompressor`. TAR의 틀은 직접 쓴다. 새 의존성은 없다.

**Spec:** docs/PRD.md ARC-03, ARC-04, DND-04, XFER-01·06·07·10, PICK-09, OPS-12, KEY-01, I18N-01.

## 이 계획의 결정 (사용자가 맡긴 것)

- **형식:** ZIP(Deflate, 암호는 AES-256), 7z(LZMA2, 암호와 파일 이름 암호화), TAR, TAR.GZ, TAR.XZ, TAR.ZST. ZIP의 옛 암호(ZipCrypto)는 쓰지 않는다. 약하기 때문이다. TAR에는 암호가 없다.
- **압축 수준** 넷: 묶기만 / 빠르게 / 보통(기본) / 최대. ZST는 라이브러리가 한 수준만 주므로 고르지 않는다. 이미 줄어든 파일(`jpg png webp heic mp4 mkv mov mp3 m4a zip 7z rar gz xz zst docx xlsx pptx hwpx apk jar`)은 ZIP에서 묶기만 한다. 다시 줄이느라 시간만 쓰기 때문이다.
- **이름은 NFC로 적는다**(ZIP은 UTF-8 표시와 함께). macOS에서 만든 압축 파일의 한글이 Windows에서 풀어 흩어지지 않게 한다. `.DS_Store`는 넣지 않는다. 그 밖의 숨은 파일은 넣는다.
- **나누기:** 없음(기본) / 10 MB / 25 MB(메일) / 100 MB / 700 MB / 4 GB(FAT32) / 직접(MB). 조각의 이름은 `이름.zip.001`, `.002`…다(7-Zip과 반디집이 읽는다). `.z01`은 만들지 않는다.
- **명령** 둘. "**압축하기…**"(Alt+F5, macOS ⌥F5)는 창을 띄우고, "**‘이름’.zip으로 압축**"은 묻지 않고 그 자리에 만든다. 이름은 항목이 하나면 그 이름(파일이면 확장자를 뗀다), 여럿이면 든 폴더의 이름이다. 이미 있으면 번호를 붙인다. 묻지 않는 쪽의 형식은 마지막으로 창에서 쓴 형식이고, 암호·나누기는 이어 쓰지 않는다.
- **창에서 정하는 것:** 이름, 저장 위치(지금 폴더, PICK으로 바꾼다), 형식, 압축 수준, 암호와 확인, 파일 이름도 암호화(7z만), 나누기. 형식과 압축 수준만 설정에 기억한다.
- **암호는 저널에 적지 않는다.** 암호를 건 작업이 끊기면 복구 창은 그 작업을 다시 돌리지 않고, 임시 파일만 치운다(암호 없는 압축 파일이 생기지 않게).
- **만들기의 되돌리기**는 만든 압축 파일을 휴지통으로 보낸다(복사의 되돌리기와 같다). 원본은 처음부터 건드리지 않는다.
- **안에서 고칠 수 있는 것:** 나누지 않은 ZIP과 7z. 나머지 형식과 나눈 것은 전처럼 읽기만 하고, 까닭을 말한다. 만든 때의 암호를 모르면 먼저 묻는다. 암호가 걸린 압축 파일에 넣는 항목은 같은 암호로 잠근다.
- **안에서 지우기는 묻고 나서 한다.** 휴지통으로 가지 않기 때문이다. 넣기·이름 바꾸기·새 폴더는 되돌릴 수 있고, 지우기와 덮어쓰기는 되돌릴 수 없다고 말한다.
- **안으로 이동**은 넣고, 바뀐 압축 파일이 제자리에 놓인 뒤에 원본을 지운다. **안에서 안으로** 옮기는 것(같은 압축 파일)은 이름 바꾸기다. 압축 파일을 자기 안에 넣는 것은 거절한다.
- **빈 자리:** 고치는 동안 압축 파일만큼의 빈 자리가 더 든다. 모자라면 시작 전에 말한다.
- 안의 파일을 다른 앱으로 고쳐 저장하면 압축 파일에 되넣기, 다른 앱으로 끌어내기, 형식 변환(CONV-05), 무결성 테스트(ARC-09)는 하지 않는다.
- 릴리스는 넣지 않는다. 끝나면 사용자에게 묻는다.

## Global Constraints

- M2-02의 Global Constraints가 모두 그대로 든다(이름의 철자, UI 스레드, `keys.rs`, Fluent, 새 설정 키, 테스트의 격리, 순수 Rust, 암호를 어디에도 적지 않기, 없는 한도).
- 원래 파일은 새 파일이 온전히 써지고 디스크에 내려간 뒤에만 바뀐다. 멈추거나 실패하면 원래 파일의 바이트가 그대로이고 임시 파일이 남지 않는다.
- 쓴 압축 파일은 이 앱의 읽는 길로 읽히고, 7-Zip과 Python `zipfile`·`tarfile`로도 읽힌다(뒤의 둘은 손으로 확인하고 적는다).
- 읽다가 실패한 파일은 압축 파일에 반쪽으로도, 빈 파일로도 들어가지 않는다.

## Review Focus

1. 압축하는 동안 원본이 자라거나 줄거나 지워질 때: 적힌 크기와 든 바이트가 어긋난 항목이 생기지 않고, 그 항목만 실패로 센다(Task 1, 3).
2. 만들 자리가 고른 폴더 안일 때(`사진/`을 `사진/사진.zip`으로): 자기 임시 파일을 넣지 않는다(Task 3).
3. 탐색기나 다른 앱이 만든 ZIP을 고칠 때: CP949 이름, 모르는 확장 필드, 데이터 설명자, 앞에 붙은 실행 파일, 압축 파일 주석이 그대로 남는다(Task 5).
4. 다른 패널·다른 앱이 그 압축 파일을 열고 있거나, 고치는 사이 다른 앱이 바꾸었을 때: 바꾸기 직전에 다시 견주고, 달라졌으면 원래 파일을 두고 실패한다(Task 7).
5. 4 GB가 넘는 파일, 65,535개가 넘는 항목, 이름이 65,535바이트에 가까운 항목: ZIP64로 적히거나 그 항목만 거절된다(Task 1).

---

### Task 1: ZIP 쓰기

**Files:**
- Create: `crates/rf-vfs/src/pack.rs`, `crates/rf-archive/src/write/{mod.rs,zip.rs}`, `crates/rf-archive/tests/write_zip.rs`
- Modify: `crates/rf-vfs/src/{lib.rs,provider.rs,local/mod.rs}`, `crates/rf-archive/src/{lib.rs,provider.rs}`

**Interfaces (Produces):**
- `rf_vfs::MakeStream: Read + Write + Seek + Send + Debug { fn finish(self: Box<Self>) -> Result<()> }`(디스크에 내린다), `MakeStream::cut(&mut self) -> io::Result<()>`(지금 자리에서 끝낸다), `Provider::open_make(&self, path: &VPath, mode: MakeMode) -> Result<Box<dyn MakeStream>>`(`MakeMode::New`는 새 파일만, 아니면 있던 파일을 이어 연다. 기본 `Unsupported`)
- `PackFormat::{Zip, SevenZ, Tar, TarGz, TarXz, TarZst}`, `PackFormat::ending(self) -> &'static str`(`zip`, `7z`, `tar`, `tar.gz`, `tar.xz`, `tar.zst`), `PackFormat::{takes_password, hides_names, has_strength}(self) -> bool`, `Strength::{Store, Fast, Normal, Best}`
- `PackHow { format, strength, lock: Lock }`, `Lock::{None, With { password, names: bool }, Forgotten}`: `Serialize`하지만 암호는 적지 않고 잠갔다는 것만 남긴다. 다시 읽으면 `Forgotten`이고, 그것으로는 압축 파일을 만들지 않는다
- `trait Packing: Send + Debug { fn dir(&mut self, name: &[String], entry: &Entry); fn link(&mut self, name: &[String], entry: &Entry, target: &LinkTarget); fn file(&mut self, name: &[String], entry: &Entry, mode: Option<u32>, from: &mut dyn Read); fn finish(self: Box<Self>) -> io::Result<Box<dyn MakeStream>>; }`. 앞의 셋은 `Result<(), PackError>`를 준다: `PackError::Item`은 그 항목만의 실패, `PackError::Archive`는 압축 파일을 쓸 수 없다는 뜻이다. `file`이 실패하면 그 항목은 압축 파일에 없고, 다음 항목을 이어 넣을 수 있다.
- `Provider::pack(&self, into: Box<dyn MakeStream>, how: &PackHow, cancel: &CancelToken) -> io::Result<Box<dyn Packing>>`(기본 `Unsupported`, `ArchiveProvider`가 준다)

- [x] 실패하는 테스트: `a_zip_holds_what_was_put_in`(폴더, 빈 폴더, 한글 이름, 시각, 실행 비트, 링크), `names_are_written_composed_and_flagged`(NFD `한글` → NFC, 비트 11), `each_strength_reads_back`, `a_packed_picture_is_only_stored`, `a_locked_zip_opens_with_its_password_alone`(AES-256), `a_file_that_fails_midway_is_not_there`(읽다가 오류가 나는 `Read` 뒤에 다른 파일), `a_file_that_grew_is_whole`(적힌 크기보다 길다), `many_items_need_zip64`(70,000개), `a_name_too_long_is_refused_alone`
- [x] 구현한다. 크기를 미리 믿지 않고 4 GB가 넘을 수 있으면 ZIP64 자리를 둔다.
- [x] `7z t`, `unzip -t`, Python `zipfile`로 확인하고 적는다. 커밋: `feat: zips can be written`

### Task 2: 7z, TAR, 나누기

**Files:**
- Create: `crates/rf-archive/src/write/{sevenz.rs,tar.rs,packed.rs}`, `crates/rf-jobs/src/pieces.rs`, `crates/rf-archive/tests/{write_7z.rs,write_tar.rs}`
- Modify: `crates/rf-archive/{Cargo.toml,src/write/mod.rs}`

**Interfaces:**
- Consumes: Task 1의 `Packing`, `MakeStream`
- Produces: `Pieces::new(open: Box<dyn FnMut(usize, MakeMode) -> Result<Box<dyn MakeStream>> + Send>, size: Option<u64>) -> Pieces`(`MakeStream`: 조각들을 한 파일처럼 읽고 쓰고 옮겨 다닌다. 한 번에 여섯까지만 열어 둔다), `Pieces::count(&self) -> PieceCount`(압축 파일에 들어간 뒤에도 물을 수 있다)

- 7z는 작은 파일(4 MiB 이하)을 메모리에 모아 64 MiB씩 한 덩어리로, 큰 파일은 하나씩 한 덩어리로 묶는다. LZMA2는 코어 수만큼의 스레드로 돈다(최대 8, 최대 압축은 메모리 때문에 3). 단계는 7z와 xz가 같다: 빠르게 1(사전 1 MiB, 조각 4 MiB), 보통 3(8, 16), 최대 9(32, 32). 이 압축기는 4단계부터 세 배 느리면서 1%만 더 줄여서 보통을 3으로 했다. 덩어리에 넣기 전에 다 읽으므로 읽다가 실패한 작은 파일은 덩어리를 망치지 않는다.
- TAR는 PAX로 적는다(긴 이름, 8 GB가 넘는 크기, UTF-8). 적힌 크기를 먼저 써야 하므로, 자란 파일은 적힌 만큼만 읽고 줄어든 파일은 그 자리에서 실패로 세고 머리를 되돌려 지운다.

- [x] 실패하는 테스트: `a_7z_holds_what_was_put_in`, `small_files_share_a_block`, `a_7z_with_hidden_names_asks_before_it_lists`, `each_tar_reads_back`(넷), `a_long_name_in_a_tar_reads_back`, `a_file_that_shrank_leaves_no_trace_in_a_tar`, `pieces_are_one_file`(조각의 경계를 지나 쓰고 앞으로 돌아가 고친다), `a_split_archive_reads_back`(ZIP, 7z)
- [x] 구현하고 `7z t`와 Python `tarfile`로 확인한다. 커밋: `feat: 7z, tar and split archives can be written`
- 잰 것(소스 파일 9,837개, 400 MB, 4코어): ZIP 보통 4.8초 65.9 MB, 7z 빠르게 7.1초 47.6 MB, 보통 17.1초 43.3 MB, 최대 157초 35.3 MB, tar.gz 4.9초, tar.xz 18.4초, tar.zst 2.8초 96.8 MB. 7-Zip은 -mx1 4초 51.9 MB, -mx5 42초 35.1 MB.
- 다른 프로그램으로 본 것: `7z t`, `unzip`, `tar`, `zstd -t`가 모두 연다. 푼 것이 원본과 같다.

### Task 3: 압축하는 작업

**Files:**
- Create: `crates/rf-jobs/src/exec/pack.rs`, `crates/rf-archive/tests/pack_job.rs`
- Modify: `crates/rf-jobs/src/{spec.rs,engine.rs,journal.rs,report.rs,undo.rs,lib.rs,exec/{mod.rs,scan.rs}}`, `crates/rf-ui/src/{jobs.rs,words.rs}`, `i18n/{ko,en}/jobs.ftl`

**Interfaces:**
- Consumes: `Provider::{pack, open_make}`, `Pieces`
- Produces: `JobSpec::Pack(PackSpec { sources: Vec<VPath>, target: VPath, how: PackHow, piece: Option<u64>, conflict: ConflictPolicy, errors: ErrorPolicy })`, `JobKind::Pack`(`"pack"`), `JobSpec::can_run_again(&self) -> bool`(일지에서 되찾은 작업이 암호를 건 압축이면 거짓: 암호는 일지에 없다), `UndoRecord::Copied { by: CopiedBy::{Copy, Unpack, Pack} }`(만든 파일들. `by`는 되돌리기의 이름에만 쓴다)

- [x] 실패하는 테스트: `a_job_packs_a_folder`, `the_archive_has_its_name_only_when_it_is_whole`, `an_archive_in_the_packed_folder_is_not_in_itself`, `a_file_that_cannot_be_read_is_told_and_left_out`, `a_stopped_pack_leaves_nothing`, `a_taken_name_asks_or_gets_a_number`(조각이 하나라도 있으면 있는 것이다), `a_link_is_packed_as_a_link`, `mac_folder_settings_stay_out`(`.DS_Store`), `items_of_an_archive_can_be_packed`, `the_journal_holds_no_password`, `a_locked_pack_does_not_run_again_after_a_crash`, `the_undo_sends_the_archive_to_the_trash`
- [x] 구현하고 커밋: `feat: a job packs files into an archive`
- 하나에 다 들어간 나누기는 조각 이름을 쓰지 않는다. 덮어쓰면서 조각이 줄면 남은 옛 조각을 지운다(새 압축 파일의 조각으로 읽히므로). 묶는 폴더 안에 있던 같은 이름의 압축 파일은 덮어쓰기일 때만 빠진다. 고른 것이 모두 실패하면 압축 파일을 만들지 않는다.
- 되찾은 작업이 암호를 건 압축이면 '다시 실행'은 압축하기 창을 연다(Task 4): 암호만 다시 넣으면 된다.

### Task 4: 압축하기 창과 명령

**Files:**
- Create: `crates/rf-ui/src/state/pack.rs`, `crates/rf-ui/src/controller/pack.rs`, `crates/rf-ui/ui/pack-dialog.slint`, `crates/rf-ui/i18n/{ko,en}/pack.ftl`
- Modify: `crates/rf-ui/src/{keys,settings,words,ui_bridge,controller,i18n}.rs`, `state/{mod,list_menus,drag,outside,pick}.rs`, `ui/{app,menus,tr,shortcuts,icons}.slint`, `docs/ux/keyboard.md`

**Interfaces:**
- Consumes: `JobSpec::Pack`
- Produces: `Command::Pack`(Alt+F5, macOS ⌥F5), `AppState::{pack_here, open_pack, pack_confirmed}`, `PackDraft`(창에 적힌 것과 그 잘못: `PackProblem::{NoName, BadName, PasswordsDiffer, BadPiece}`), `ArchiveSettings.{pack_format, pack_strength}`, 놓기 메뉴의 "압축해서 넣기"(`drop-menu-pack`)

- [x] 실패하는 테스트: `one_item_names_the_archive_and_many_take_the_folders_name`, `the_dialog_says_what_is_wrong`, `a_format_without_a_password_hides_the_field`, `the_format_and_the_strength_are_kept_and_the_password_is_not`, `packing_at_once_uses_the_last_format`, `the_drop_menu_packs_into_the_folder`, `a_folder_that_cannot_be_written_to_refuses`, `the_new_archive_is_selected_at_the_end`
- [x] 화면: 창을 밝게·어둡게·좁게·넓은 글꼴·영어로 찍어 본다. 키보드만으로 끝까지 간다.
- [x] 구현하고 커밋: `feat: pack from the menu, the key and a drop`

### Task 5: ZIP 고쳐 쓰기

**Files:**
- Create: `crates/rf-archive/src/write/rezip.rs`, `crates/rf-archive/tests/rezip.rs`
- Modify: `crates/rf-vfs/src/{pack.rs,provider.rs}`, `crates/rf-archive/src/{provider.rs,zip.rs,index.rs}`

**Interfaces (Produces):**
- `Changes { gone: Vec<VPath>, renamed: Vec<(VPath, VPath)>, adds: bool }`: 폴더는 그 아래 모두를 뜻한다. `adds`는 새 항목이 뒤따른다는 뜻이고, 잠긴 압축 파일이면 그때 암호가 있어야 한다
- `Provider::repack(&self, archive: &VPath, into: Box<dyn MakeStream>, changes: &Changes, cancel: &CancelToken, moved: &mut dyn FnMut(u64)) -> Result<Box<dyn Packing>>`: 남는 것을 옮긴 뒤 새 항목을 받는다. `Provider::repacks(&self, archive: &VPath) -> bool`(형식과 나눔으로 답한다). `Provider::repacked(&self, archive: &VPath)`: 새 파일이 제자리에 놓였음을 알린다

- 남는 항목은 로컬 머리부터 데이터 설명자까지 바이트째 옮기고, 중앙 목록의 레코드는 자리(오프셋)만 고친다. 이름을 바꾼 항목은 두 머리의 이름과 비트 11을 새로 적고 유니코드 이름 확장 필드(0x7075)를 뗀다. 새 항목은 `ZipWriter`로 쓰고, 그 중앙 레코드를 남는 것 뒤에 잇는다.

- [x] 실패하는 테스트: `what_stays_is_the_same_bytes`, `a_korean_name_stays_as_it_was_written`(CP949), `an_unknown_extra_field_stays`, `the_comment_and_what_is_in_front_stay`(자동 풀림 exe), `a_renamed_folder_takes_what_is_below_it`, `an_item_that_is_gone_leaves_no_bytes`, `items_added_read_back_beside_the_old_ones`, `a_folder_that_was_never_named_can_be_renamed_and_removed`
- [x] 구현하고 커밋: `feat: zips can be changed`

### Task 6: 7z 고쳐 쓰기

**Files:**
- Create: `crates/rf-archive/src/write/re7z.rs`, `crates/rf-archive/tests/re7z.rs`
- Modify: `crates/rf-archive/src/{provider.rs,sevenz.rs}`

**Interfaces:** Task 5의 `Provider::{repack, repacks}`를 7z에도 준다.

- 지우는 것이 없는 덩어리는 `push_raw_block`으로 옮긴다. 일부만 지우는 솔리드 덩어리는 풀면서 남는 것만 다시 묶는다. 모두 지우는 덩어리는 옮기지 않는다. 이름이 잠긴 압축 파일은 고친 뒤에도 이름이 잠겨 있다.

- [x] 실패하는 테스트: `a_block_with_nothing_gone_is_not_packed_again`(묶인 바이트가 같다), `one_item_goes_out_of_a_solid_block`, `a_rename_changes_the_list_alone`, `a_locked_7z_stays_locked`(이름 잠금까지), `empty_files_and_folders_stay`
- [x] 구현하고 커밋: `feat: 7z archives can be changed`

### Task 7: 압축 파일 안을 고치는 작업

**Files:**
- Create: `crates/rf-jobs/src/exec/repack.rs`, `crates/rf-archive/tests/change_job.rs`
- Modify: `crates/rf-jobs/src/{exec/{mod,transfer,delete,simple,undo,scan}.rs,report.rs,preflight.rs,engine.rs}`, `crates/rf-archive/src/provider.rs`(`capabilities`), `crates/rf-ui/src/words.rs`

**Interfaces:**
- Consumes: `Provider::{repack, repacks}`
- Produces: 대상이 압축 파일 안인 `TransferSpec`·`DeleteSpec(Permanent)`·`Rename`·`Create(Dir)`가 그 압축 파일을 한 번 고쳐 쓴다. `ArchiveProvider::capabilities`는 고칠 수 있는 압축 파일에서 `WRITE`를 준다(`TRASH`는 없다). `FailureReason::{ArchiveInItself, ArchiveReadOnly}`

- [x] 실패하는 테스트: `a_copy_into_an_archive_puts_the_files_there`, `a_taken_name_inside_asks_as_a_folder_does`(건너뛰기, 덮어쓰기, 번호), `a_move_in_deletes_the_sources_after_the_archive_is_in_place`, `a_move_within_an_archive_is_a_rename`, `a_delete_a_rename_and_a_new_folder_inside`, `an_archive_does_not_go_into_itself`, `a_stop_leaves_the_archive_as_it_was`, `an_archive_changed_meanwhile_is_left_alone`, `a_locked_archive_asks_and_locks_what_is_added`, `the_undo_takes_out_what_was_put_in_and_renames_back`, `the_mark_and_the_times_of_the_archive`(만든 시각과 인터넷 표시가 남는다)
- [x] 구현하고 커밋: `feat: jobs change what is in an archive`

계획과 다르게 한 것:

- 압축 파일에 넣는 일은 `exec/transfer/put.rs`, 옮긴 뒤 원래 자리에서 빼는 일은 `exec/transfer/carried.rs`에 있다. `scan.rs`와 `preflight.rs`는 바꿀 것이 없었다.
- **복사해 넣은 것의 되돌리기는 바로 지우지 않는다.** 되돌리기는 영구 삭제를 하지 않는데(OPS-12) 압축 파일 안에는 휴지통이 없다. USB에서와 같이 작업은 `TrashRefused`로 남기고, 창이 물어본 뒤 `DeleteCopies`가 한 번에 빼낸다. 옮기기·이름 바꾸기·새 폴더는 그대로 되돌린다.
- 읽지 못한 파일은 압축 파일 안의 같은 이름 항목을 밀어내지 않는다. 그 파일을 빼고 압축 파일을 처음부터 다시 쓴다.
- 폴더 안의 `.DS_Store`는 넣지 않는다. 폴더를 옮길 때는 폴더와 함께 지운다.
- 압축 파일을 바꾸는 이름 바꾸기와 새 폴더는 오래 걸릴 수 있어 빠른 줄이 아니라 큰 줄(`LaneId::MAIN`)에서 돈다.

### Task 8: 패널에서 압축 파일 안을 고치기

**Files:**
- Modify: `crates/rf-ui/src/state/{archive,trash,drag,outside,clipboard,removal,pick}.rs`, `words.rs`, `i18n/{ko,en}/{archive,questions}.ftl`, `docs/ux/keyboard.md`

**Interfaces:** Consumes: Task 7의 `Capabilities`. Produces: 고칠 수 있는 압축 파일 안에서 붙여넣기·놓기·F7·F8(반대편이 압축 파일일 때)·Delete·F2·새 폴더가 된다. 새 파일(OPS)은 폴더만 만든다.

- [x] 실패하는 테스트: `a_paste_and_a_drop_go_into_a_zip`, `delete_inside_asks_for_good`(확인 창의 글과 버튼), `a_rename_inside_keeps_the_cursor_on_it`, `a_rar_still_says_it_is_read_only`, `the_list_shows_the_change_and_the_other_pane_too`, `a_tab_deep_inside_stays_where_it_was`
- [x] 화면: 확인 창, 충돌 창, 읽기만 되는 압축 파일의 안내를 찍어 본다.
- [x] 구현하고 커밋: `feat: archives can be changed in the panes`

계획과 달라진 것:

- 빈 새 파일과 잘라내기도 된다(작업이 이미 한다). 잘라낸 항목은 다른 창에 붙여넣어도 옮겨진다.
- 고칠 수 있는지는 목록을 읽는 작업자가 알려 준다(`LoadEvent::Archive`): 화면 스레드는 압축 파일을 보지 않는다.
- 압축 파일로 들어가거나 나오는 끌어 놓기는 "이동"이 기본이어도 복사다. 옮기려면 Shift(macOS ⌘).
- `questions.ftl`은 없다: 확인 창의 글은 `trash.ftl`에 있다. `removal.rs`는 고칠 것이 없었다.

### Task 9: 마무리

- [x] 측정: 작은 파일 10,000개와 1 GB 파일 하나를 ZIP·7z로 묶는 시간과 메모리를 7-Zip과 견주어 적는다. ZIP이 7-Zip(스레드 하나)보다 느리면 작은 파일을 여러 스레드로 줄인다(`ZipFileBuilder`, `add_prepared_files`).
- [x] M2-02의 손상 검사가 이 앱이 만든 압축 파일도 씨앗으로 쓴다. 손상된 ZIP·7z를 고쳐도 본다: 거절하거나, 남은 항목이 그대로 읽힌다.
- [x] 새 눈의 리뷰를 받고 고친다. README, keyboard.md, plans/README.
- [x] 커밋: `docs: making archives in the README and the plan`

## Self-Review

- **요구사항:** ARC-03 → Task 1~4. ARC-04 → Task 5~8. DND-04의 "압축해서 넣기" → Task 4. PICK-09(압축 파일 저장 위치) → Task 4. XFER-01·07·10 → Task 3, 7.
- **빈틈:** 앱 안의 오른쪽 버튼 끌기는 아직 없다(DND의 남은 일). "압축해서 넣기"는 놓을 때 묻는 메뉴와 탐색기에서 오는 오른쪽 끌기에 나온다. Windows 탐색기로 압축 파일 안의 항목을 끌어내기는 M2-02가 남긴 대로다.

## 진행 상황

**측정** (Linux, 코어 4개, 최적화 빌드. 7-Zip은 23.01. 초 / 가장 많이 쓴 메모리 / 결과의 크기)

| 무엇을 | 이 앱, 빠르게 | 이 앱, 보통 | 7-Zip |
|---|---|---|---|
| 작은 글 파일 10,000개(96 MB)를 ZIP으로 | 1.4초 / 10 MB / 63.6 MB | 3.0초 / 10 MB / 46.8 MB | 스레드 하나 12.3초 / 16 MB / 45.1 MB, 넷 3.3초 / 35 MB / 45.1 MB |
| 같은 것을 7z로 | 2.8초 / 138 MB / 31.6 MB | 13.5초 / 399 MB / 29.3 MB | `-mx1` 1.9초 / 27 MB / 31.4 MB, `-mx5` 48.7초 / 456 MB / 23.2 MB |
| 1 GB 파일 하나(60%가 글)를 ZIP으로 | | 31.0초 / 7 MB / 681.6 MB | 스레드 하나 123.0초 / 11 MB / 665.5 MB |
| 같은 것을 7z로 | 33.6초 / 107 MB / 620.8 MB | 52.6초 / 412 MB / 484.3 MB | `-mx1` 24.0초 / 27 MB / 651.0 MB |
| 그 680 MB ZIP에 작은 파일 하나 넣기, 지우기 | | 0.7초, 0.8초 / 7 MB | |

ZIP은 스레드 하나로도 7-Zip의 네 배쯤 빨라 작은 파일을 여러 스레드로 줄이지 않는다. 7z의 "보통"은 7-Zip보다 빠른 대신 4분의 1쯤 크다.

**리뷰** (두 사람: 엔진과 화면. 찾은 것은 모두 고치고 테스트를 더했다)

엔진. 앞의 셋은 데이터를 잃을 수 있었다:

- 넣는 항목을 잠그는 암호가 그 압축 파일의 것인지 보지 않았다. 같은 이름의 다른 압축 파일이 그 자리에 오면 예전 암호로 잠갔다. 이제 잠긴 항목 하나를 끝까지 읽어 본 암호로만 잠근다(`ArchiveProvider::proven`). 큰 `ZipCrypto` 항목에서 틀린 암호가 256번에 한 번 통과하던 것도 이것이 막는다.
- 나눈 압축 파일을 덮어쓰다가 뒤쪽 조각의 이름을 바꾸지 못하면 예전 것이 깨졌다. 이제 예전 조각을 `이름.old`로 비켜 두고, 새 조각이 모두 제 이름을 얻은 뒤에 지운다. 실패하면 되돌려 놓는다.
- 목록이 숨기는 macOS 파일(`._이름`, `__MACOSX`)이 밖으로 옮길 때 소리 없이 지워지고, 안으로 옮기면 되돌리기에서 빠졌다. 이제 밖으로 옮길 때는 압축 파일에 남고, 안으로 옮길 때는 원래 자리에 두고 알린다(`FailureReason::UnseenThere`).
- 고쳐 쓰기 전에 압축 파일 크기만큼의 빈 공간을 본다. 새로 쓰는 동안의 임시 파일은 나만 읽을 수 있다. 2038년 뒤의 시각은 1970년 앞의 것으로 적히지 않는다. 7-Zip이 이 앱의 ZIP과 7z를 읽는지 테스트가 본다(7-Zip이 있을 때).

화면:

- 읽는 중인 압축 파일은 "읽기 전용"이 아니라 아직 읽는 중이라고 말한다. 모든 하위 항목 보기에서 압축 파일 안의 항목을 지울 수 있다. 작업이나 다른 창이 압축 파일을 바꾸면 그 안을 보이는 탭이 다시 읽는다.
- 위치 고르기 창: 압축 파일 안의 경로를 적어 넣을 수 있고, 압축 파일이 고칠 수 있는 것으로 밝혀지면 바로 대상이 된다. 넣을 수 없는 곳에서는 새 폴더를 만들지 않는다.
- 압축 파일 사이의 복사는 "압축 푸는 중"이 아니라 복사로 보인다.

남겨 둔 것: 솔리드 7z 덩어리에 깨진 항목이 있으면 그 덩어리의 다른 항목을 빼낼 수 없다. 잠긴 압축 파일에 넣을 때 가장 작은 잠긴 항목을 한 번 끝까지 읽는다. 앱이 조각의 이름을 바꾸는 도중에 꺼지면 예전 조각이 `.old` 이름으로 남는다.
