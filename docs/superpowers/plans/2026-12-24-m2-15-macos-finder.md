# M2-15: macOS에서 Finder 대신 쓰기 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** macOS에서 다른 앱의 "Finder에서 보기", Dock에 놓은 폴더, `open -a`, `raccoonfinder://` 주소, 서비스 메뉴가 이 앱에서 열리고(MACX-01, 02), 로그인할 때 시작해 메뉴 막대에서 기다릴 수 있고(MACX-06), 권한 때문에 못 연 폴더에서 바로 시스템 설정으로 갈 수 있게 한다(MACX-05). Finder는 그대로 둔다(MACX-03).

**Architecture:**
- **밖에서 온 요청은 이미 있는 길로 간다.** macOS는 요청을 명령줄이 아니라 Apple 이벤트로 보낸다. rf-platform의 새 모듈이 그 이벤트를 받아 `Asked` 값으로 바꾸고, rf-ui가 `rf_ipc::OpenRequest`로 만들어 `Controller::open_request`에 넘긴다. 어디에 여는지(새 탭, 새 창, 지금 탭)와 없는 곳의 알림은 Windows와 같은 코드다.
- **시스템의 변경은 원장으로만 한다.** `NSFileViewer`는 있는 백엔드(`Change::macos_file_viewer`)로, 로그인할 때 시작은 원장의 예약된 자리(`Target::Service`, `ServiceKind::LaunchAgent`)로 한다. 켜고 끄고 되돌리는 틀은 `registration.rs`를 같이 쓴다.
- **macOS에서만 확인되는 것은 진짜 번들로 CI에서 확인한다.** demo.yml이 만든 `.app`을 `open`으로 열고, 앱을 끝낸 뒤 설정 파일에 남은 탭으로 무엇이 열렸는지 본다.

**Tech Stack:** `objc2-foundation`(NSAppleEventManager, NSAppleEventDescriptor), `objc2-app-kit`, `objc2-core-services`(타입만), 새 크레이트 `objc2-service-management` 0.3.2(SMAppService, macOS 13부터).

**Spec:** docs/PRD.md MACX-01, 02, 03, 05, 06과 R5. MACX-04의 나머지(되돌려 놓기, Finder 태그, 외장 디스크 꺼내기)와 INST-05는 M2-16에서 한다.

## 이 계획의 결정 (사용자가 맡긴 것)

- **기본 파일 뷰어는 처음에 꺼져 있다.** 켜는 곳은 보기 ▸ 설정의 "다른 앱의 'Finder에서 보기'를 여기서 열기"다. Windows의 탐색기 대체와 같은 자리에 macOS에서만 보인다.
- **폴더의 기본 앱(`public.folder`의 LaunchServices 처리기)은 바꾸지 않는다.** PRD가 요구하는 것은 `NSFileViewer`까지다. Info.plist는 폴더를 "열 수 있는 앱"(`LSHandlerRank` `Alternate`)으로만 알린다: "다음으로 열기"와 Dock에 놓기에 필요하고, 기본 앱을 뺏지 않는다.
- **Finder로 여는 앱의 명령은 언제나 Finder를 연다.** 켠 뒤에도 "Finder로 열기"가 이 앱으로 돌아오지 않는다(지금도 `open -a Finder <폴더>`다).
- **로그인할 때 시작은 번들 안의 LaunchAgent다**(`Contents/Library/LaunchAgents`, `SMAppService.agent`). `SMAppService.mainApp`은 인자를 줄 수 없고, 로그인이 시작한 것인지 앱이 알 확실한 방법이 문서에 없다. LaunchAgent는 `--resident`를 주므로 Windows와 같은 길로 창 없이 시작한다. 번들 밖에는 파일을 만들지 않는다.
- **창이 하나도 없이 메뉴 막대에서 기다리는 동안에는 Dock에 아이콘이 없다**(`NSApplicationActivationPolicy::Accessory`). 창이 나오면 돌아온다.
- **전체 디스크 접근은 물어보지 않고, 막혔을 때만 안내한다.** 폴더를 읽지 못한 까닭이 macOS의 개인 정보 보호(`EPERM`)면 그 화면에 "시스템 설정 열기" 단추가 나온다. 보통 권한(`EACCES`)이면 나오지 않는다: 설정을 열어도 달라지지 않는다.
- **주소(`raccoonfinder://`)로는 여는 것만 된다.** `open?path=`와 `select=`만 알고, 모르는 것은 버린다. 웹 페이지가 부를 수 있는 길이므로 파일을 실행하거나 바꾸는 말은 없고, 네트워크 경로(`//`로 시작)와 상대 경로는 받지 않는다.
- 릴리스는 넣지 않는다.

## Global Constraints

- M2-10~M2-14의 Global Constraints가 모두 그대로 든다. 특히: UI 스레드는 디스크와 원장을 보지 않는다. 문구는 Fluent 파일에만, 단축키는 `keys.rs`에만 있다. 새 설정 키는 없으면 처음 값이다. `unsafe`는 rf-platform과 rf-ledger의 OS 모듈에만 있다.
- 최소 macOS는 13.0(`LSMinimumSystemVersion`)이다.
- 시험은 개발자의 Mac을 바꾸지 않는다: 전역 `NSFileViewer`, 로그인 항목, LaunchServices 등록을 건드리는 시험은 `GITHUB_ACTIONS`가 있을 때만 돈다.
- 번들 ID, 주소의 스킴, 서비스와 LaunchAgent의 이름은 `rf_core::identity`에서만 온다. Info.plist와 LaunchAgent의 plist가 같은 값인지 시험이 본다.
- 포터블(번들 밖에서 도는 앱)에서는 시스템을 바꾸는 항목이 꺼져 있고 까닭을 보인다.

## Review Focus

1. 앱이 꺼져 있을 때 폴더를 Dock에 놓기: 이벤트는 창이 생기기 전에 온다. 폴더가 열리고, 빈 창이 하나 더 생기지 않는다(Task 1).
2. 켠 뒤 "Finder로 열기": 자기 자신을 다시 부르며 돌지 않는다(Task 2).
3. 여러 파일을 한꺼번에 보이라는 요청, 다른 폴더에 흩어진 파일들, 한글 이름(풀어진 자모), 이미 지워진 파일(Task 1).
4. 앱을 다른 폴더로 옮기거나 휴지통에 버린 뒤: `NSFileViewer`가 없는 앱을 가리키면 "Finder에서 보기"가 아무 일도 하지 않는다. 앱이 시작할 때 다시 맞추고, 완전 삭제가 되돌린다(Task 2, 3).
5. 사용자가 시스템 설정에서 로그인 항목을 끈 경우: 앱이 말없이 다시 켜지 않는다(Task 3).

---

## Task 1: 밖에서 온 요청 (MACX-02)

**Files:**
- Create: `crates/rf-platform/src/asked/mod.rs`(값과 주소 읽기, 모든 OS에서 시험), `crates/rf-platform/src/asked/macos.rs`
- Modify: `crates/rf-platform/{Cargo.toml,src/lib.rs}`, `crates/rf-ui/src/lib.rs`(`run`), `crates/rf-ui/src/controller/requests.rs`, `installer/macos/Info.plist`, `.github/workflows/demo.yml`, `crates/rf-core/src/identity.rs`
- Create: `installer/macos/{ko,en}.lproj/ServicesMenu.strings`
- Test: `asked/mod.rs`의 단위 시험, `controller/requests.rs`, `apps/raccoon-finder/src/install_scripts.rs`(plist)

**Interfaces:**
- Produces: `rf_platform::asked::{Asked, listen, parse_url}`.
  - `enum Asked { Open(Vec<PathBuf>), Reveal(Vec<PathBuf>), Show }` — `Open`은 `odoc`과 서비스, `Reveal`은 `misc/mvis`, `Show`는 `rapp`(Dock 아이콘 누르기)다.
  - `fn parse_url(url: &str) -> Option<Asked>` — `raccoonfinder://open?path=<퍼센트 인코딩>[&select=…]`.
  - `fn listen(on_asked: impl Fn(Asked) + 'static) -> io::Result<Listening>` — UI 스레드에서, 이벤트 루프 앞에 부른다. macOS 밖에서는 아무것도 부르지 않는다.
- Consumes: `rf_ipc::{OpenRequest, OpenTarget, Source}`, `Controller::{open_request, show_asked}`.

- [x] **Step 1: 주소와 값의 시험.** `parse_url`: `raccoonfinder://open?path=/Users/me/%EC%82%AC%EC%A7%84` → `Open(["/Users/me/사진"])`. 거절(`None`): 다른 스킴, `open` 아닌 말, 상대 경로, `//server/share`, NUL, 퍼센트가 깨진 것, UTF-8이 아닌 것, `path`가 둘. `select=`는 `Reveal`이다.
- [x] **Step 2: `requests_of(Asked) -> Vec<Request>`의 시험(rf-ui).** `Reveal([a/1, a/2, b/3])` → 폴더마다 하나(`a`에 둘 고름, `b`에 하나 고름), 순서는 처음 나온 순서. `Open([폴더, 파일])` → 각각 하나. 스무 곳이 넘으면 처음 스물만 열고 알린다.
- [x] **Step 3: `macos.rs`.** `NSApplicationWillFinishLaunchingNotification`을 듣고 그때 `NSAppleEventManager`에 처리기를 건다: `aevt/odoc`, `aevt/rapp`, `misc/mvis`, `GURL/GURL`. winit의 대리자는 이 메서드들을 갖지 않으므로 겹치지 않는다. 직접 객체의 목록을 파일 URL로 바꾼다(`typeFileURL`로 강제 변환). 처리기 안에서는 일을 하지 않고 이벤트 루프로 보낸다.
- [x] **Step 4: 서비스.** Info.plist `NSServices`: `NSMessage` `openInApp`, `NSSendFileTypes` `public.item`, 메뉴 이름은 `ServicesMenu.strings`(ko "Raccoon Finder에서 열기", en "Open in Raccoon Finder"). 제공자 객체는 Step 3의 것이 겸한다.
- [x] **Step 5: Info.plist.** `CFBundleDocumentTypes`(`public.folder`, `Viewer`, `Alternate`), `CFBundleURLTypes`(`raccoonfinder`), `CFBundleLocalizations`. plist와 `identity.rs`가 같은지 보는 시험.
- [x] **Step 6: 시작할 때 온 요청.** 창의 폴더가 정해지기 전의 요청은 `Early::Asked`로 기다린다(있는 코드). Dock에 놓아 시작한 앱은 지난번 탭과 함께 그 폴더를 새 탭으로 연다.
- [x] **Step 7: CI의 번들 시험**(demo.yml, macOS). `open -a <번들> <폴더>`, `open 'raccoonfinder://open?path=…'`, 도는 동안 한 번 더, 그다음 `--quit`. `settings.toml`의 탭에 세 폴더가 있는지 본다.
- [x] **Step 8:** 커밋 `feat: folders other apps hand over on macOS`.

## Task 2: 기본 파일 뷰어 (MACX-01, 03)

**Files:**
- Create: `crates/rf-ui/src/viewer.rs`(원장의 묶음 `file-viewer`), `crates/rf-ui/src/controller/viewer.rs`
- Modify: `rf-platform/src/desktop/mod.rs`(`FILE_VIEWER: bool`), `settings.rs`(`file_viewer: bool`), `state/view_menu.rs`, `words.rs`, `i18n/{ko,en}/{ui,notices}.ftl`, `removal.rs`, `docs/ux/keyboard.md`
- Test: 각 모듈, `crates/rf-ledger/tests/macos_prefs.rs`

**Interfaces:**
- Produces: `rf_ui::viewer::{GROUP, OFFERED, Offer, detect, settle}` — `resident.rs`와 같은 꼴. `settle(paths, backend, want: bool, by: By) -> Settled<RegistrationError>`, `By::{User, Start}`.
- Consumes: `registration::{make, put_back, settle}`, `Change::macos_file_viewer()`.

- [x] **Step 1: 시험.** 켜면 `NSFileViewer`가 번들 ID이고, 끄면 전에 있던 다른 앱의 값이 돌아온다. 번들 밖의 앱은 `Offer::NotInstalled`이고 아무것도 바꾸지 않는다. 시작할 때 설정은 켜져 있는데 값이 다른 앱의 것이면 그대로 두고, 체크는 말없이 꺼진다(다른 앱이 가져간 것이다).
- [x] **Step 2:** 메뉴의 항목, 켤 때의 알림("이미 켜져 있는 앱은 다시 시작한 뒤부터"), 끌 때의 알림.
- [x] **Step 3: "Finder로 열기"가 Finder로 가는지**의 시험(`finder_launch`가 `-a Finder`를 주는지, CI에서는 켠 채로 `open -a Finder <폴더>` 뒤에 앱의 탭이 늘지 않는지).
- [x] **Step 4: CI.** 켠 채로 `NSWorkspace.activateFileViewerSelectingURLs`를 부르는 작은 프로그램(시험)이 보낸 요청이 앱에 닿는지. 닿는 이벤트의 종류를 적는다.
- [x] **Step 5:** `docs/ux/keyboard.md`에 호환성 표(앱, 방식, 결과, 확인한 날). 확인하지 않은 앱은 "확인하지 않음"이라고 적는다. 커밋 `feat: other apps' Reveal in Finder opens here`.

## Task 3: 메뉴 막대에서 기다리기 (MACX-06)

**Files:**
- Create: `crates/rf-ledger/src/backend/agent.rs`
- Modify: `rf-ledger/src/{backend/macos.rs,change.rs}`, `rf-ui/src/resident.rs`, `rf-platform/src/desktop/mod.rs`(`RESIDENT`, `show_in_dock(bool)`), `controller/tray.rs`, `demo.yml`, 문구
- Test: 각 모듈, CI의 번들 시험

**Interfaces:**
- Produces: `rf_ledger::backend::agent::LaunchAgents`: `Change::service(ServiceKind::LaunchAgent, "<번들 ID>.resident", Value::Program)`을 `~/Library/LaunchAgents`의 파일로 쓴다(처음 계획은 `SMAppService`였다. 바꾼 까닭은 진행 기록). `rf_platform::desktop::show_in_dock(bool)`.
- Consumes: `resident::{settle, Offer}`, `take_or_ask`의 `--resident` 길.

- [x] **Step 1: 시험.** 켜면 파일 하나가 생기고(경로의 `&`를 XML로 옮김, 권한 644), 되돌리면 그 파일과 앱이 만든 빈 폴더가 없어진다. 앱의 이름이 아닌 것은 쓰지도 지우지도 않는다. 앞 버전이 남긴 파일은 덮어쓴다.
- [x] **Step 2:** `resident::change`가 macOS에서는 LaunchAgent다. 번들 밖, 디스크 이미지, `AppTranslocation`에서는 `Offer::Blocked`: 등록하면 없어질 곳을 가리킨다(`registration::stays`, 기본 파일 뷰어와 같은 판단).
- [x] **Step 3:** ~~승인이 필요하면 알리기~~: 파일로 쓰면 앱이 승인 여부를 알 수 없다. 시스템이 스스로 알린다. 문서의 "알려진 한계"에 적는다.
- [x] **Step 4:** 창이 하나도 없으면 Dock에서 빠지고, 창이 나오면 먼저 돌아온다. Dock과 Finder에서 앱을 다시 열면(`Show`) 창이 나온다.
- [x] **Step 5: CI.** 번들에서 `--resident-setting on` → 파일이 `plutil -lint`를 통과하고, `launchctl bootstrap`으로 시작한 앱에 창과 Dock 아이콘이 없으며, `open -a`로 창이 나오고, `off`면 파일이 없다.
- [x] **Step 6:** 커밋 `feat: the app waits in the menu bar on macOS`.

## Task 4: 전체 디스크 접근 안내 (MACX-05)

**Files:**
- Modify: `rf-core/src/error.rs`(`ErrorKind::PrivacyDenied`), `rf-platform/src/shell/{mod,macos}.rs`(`open_privacy_settings`), `pane.slint`의 오류 화면, `words.rs`, 문구, `docs/ux/keyboard.md`

**Interfaces:**
- Produces: `ErrorKind::PrivacyDenied`(macOS에서 `EPERM`인 읽기), `rf_platform::shell::open_privacy_settings() -> io::Result<()>`(`x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles`).

- [x] **Step 1: 시험.** macOS의 오류 1(`EPERM`)은 `PrivacyDenied`, 13(`EACCES`)은 `PermissionDenied`, 다른 OS에서는 둘 다 `PermissionDenied`. `match`가 모든 자리에서 새 종류를 `PermissionDenied`처럼 다룬다(작업의 다시 시도, 이름 바꾸기).
- [x] **Step 2:** 폴더의 오류 화면에 까닭 한 문장과 "시스템 설정 열기" 단추. 키보드로 닿고, 화면 읽기 이름이 있다. 돌아와서 "다시 시도"를 누르면 읽는다(권한은 앱을 다시 켜야 들 수 있다고 적는다).
- [x] **Step 3:** 찾기와 모아 보기의 "읽지 못한 폴더 N개"는 그대로다. 커밋 `feat: the way to full disk access where macOS refuses a folder`.

## Task 5: 측정, 리뷰, 문서

- [x] **Step 1: 잰다.** 메뉴 막대에서 기다리는 동안의 메모리. ~~Dock에 놓은 폴더가 도는 앱에서 열리기까지~~: 재지 않았다(진행 기록).
- [x] **Step 2: 리뷰 둘**(하나는 요청과 등록, 하나는 화면과 상주). 지적을 고친다.
- [x] **Step 3:** 실제 Mac에서 손으로 볼 것의 목록(`docs/ux/keyboard.md`의 세 절), 이 계획의 진행 기록, 계획 목록.

## 진행 기록

- **Task 1, 2.** 코드와 시험은 리눅스에서 통과했고 macOS 린트에 오류가 없다. macOS에서의 동작은 Demo build의 "Try what macOS hands
  the app" 단계가 실제 번들로 본다. 커밋 e5c0fb8의 단계가 macOS 15에서 통과했다: 시작할 때 넘긴 폴더, 주소 둘, 파일 둘, `NSWorkspace`의
  "Finder에서 보기"가 한 창의 탭으로 하나씩 열렸고, 다른 컴퓨터의 경로와 `open -a Finder`는 여기서 열리지 않았다. `open -R`도 이
  값을 따른다.
  - 처음에는 `Offer::NoBundle`로 적었으나, 디스크 이미지와 `AppTranslocation`도 같은 까닭으로 막아야 해서 이름이
    `NotInstalled`다. 관리자만 바꿀 수 있는 폴더의 앱은 켤 수 있다.
  - 시작할 때의 맞추기(`By::Start`)는 값을 만들지 않는다. 다른 앱이 가져간 값은 그대로 두고 체크를 끈다.
  - `Offer::Blocked`(상주)와 `Offer::NotInstalled`(파일 뷰어)는 `registration::stays` 하나로 정한다.
  - 여러 곳을 한 번에 넘기면 설정이 활성 패널이어도 탭으로 연다. 마지막 하나만 남는 것을 막는다.
- **Task 3.** 로그인할 때의 시작을 `SMAppService` 대신 `~/Library/LaunchAgents`의 파일로 한다.
  - `SMAppService`의 등록은 앱의 코드 서명에 묶인다. Apple 개발자 포럼에는 스스로 서명한(ad hoc) 앱의 등록이 거절되는 것과,
    서명이나 실행 파일이 바뀐 업데이트 뒤에는 등록을 풀고 다시 해야 하는 것이 적혀 있다(검색한 요약으로 읽었고 직접 해 보지는
    않았다. [업데이트 뒤의 재등록](https://developer.apple.com/forums/thread/768592)). 이 앱은 스스로 서명하고 스스로 업데이트한다. 개발자 인증서로 서명하게 되면 다시 본다.
  - 파일은 Windows의 `Run` 값과 같은 꼴이라(경로와 인자 하나) 원장, 시작할 때의 맞추기, `--cleanup`이 그대로 쓰인다. 쓰고 지우는
    코드는 리눅스에서도 시험한다.
  - 사용자가 시스템 설정에서 끈 것은 앱이 알 수 없다. 체크는 켜진 채로 보인다(Windows의 "시작 앱"과 같은 한계).
  - 커밋 598a93b의 "Try the wait in the menu bar of macOS" 단계가 macOS 15에서 통과했다. launchd가 파일로 앱을 띄우면 창 없이 메뉴
    막대에만 있고(정책 1, 창 0), `open -a`로 다시 열면 Dock에 창과 함께 나오고(0, 1), 닫기 단추로 창을 닫으면 메뉴 막대로
    돌아가며(1, 0), 같은 프로세스가 이어진다. 기다리는 동안의 메모리는 `footprint` 16 MB(상주 집합 67 MB)다.
- **Task 4.** `EPERM`이라고 다 이 까닭은 아니다. macOS는 잠긴 항목이나 시스템의 항목을 지우고 옮길 때도 같은 번호로 거절한다. 그래서
  읽는 동작(`read_dir`, `list_trash`, `open_read`)이 낸 것만 `PrivacyDenied`로 본다.
  - 설정의 주소는 공개 문서에 없다. macOS 27.3에서 이 주소가 "개인정보 보호 및 보안"까지만 간다는 글이 있다(검색한 요약으로 읽었다.
    [포럼 858112](https://developer.apple.com/forums/thread/858112)). 그래서 화면에 길을 글로도 적는다.
- **Task 5, 측정.** 메뉴 막대에서 기다리는 앱은 `footprint` 16 MB, 상주 집합 67 MB다(CI의 macOS 15). 넘긴 폴더가 열리기까지의 시간은
  재지 않았다: CI의 단계는 몇 초씩 기다린 뒤 결과만 본다. 앱마다의 "Finder에서 보기", Dock에 손으로 놓기, 서비스 메뉴, 막힌 폴더의
  화면은 실제 Mac에서 보아야 한다.
- **Task 5, 리뷰.** 지적은 심각 2, 중요 8, 사소 11이고 자료를 잃는 것은 없었다. 모두 고치거나 문서에 적었다.
  - 심각: 앱의 데이터 폴더를 지우면 원장이 없어져, 켜 두었던 등록(파일 뷰어, 로그인할 때의 시작, Windows의 탐색기 대체)을 앱으로 끌 수
    없었다. 이제 앱의 것으로 알아볼 수 있는 값은 원장이 받아들인 뒤 되돌린다(`Ledger::adopt`, `registration::adopt_all`). 완전 삭제도
    같은 길을 거친다. 받아들인 값의 그전 값은 없는 것으로 본다.
  - 심각: 아주 긴 주소 하나가 화면을 몇 초에서 몇십 초 멈췄다(디버그 빌드에서 16 KB에 2.7초, 64 KB에 36초). 4,096바이트보다 긴 경로는
    버린다.
  - 중요, 창: ⌘H로 가린 뒤 "창 열기"가 아무 일도 하지 않던 것, 숨은 뒤에도 앱이 활성으로 남던 것, 전체 화면에서 닫으면 검은 스페이스가
    남던 것, "윈도우 다시 열기"로 창이 보이던 것, Dock을 누르면 창이 뷰어를 덮던 것. 전체 화면과 다시 열기는 소스와 헤더를 읽고 고쳤고
    전체 화면에서 닫기는 CI에 단계를 더했다. 검은 화면이 남지 않는 것은 실제 Mac에서 보아야 한다.
  - 중요, 나머지: macOS의 Return이 막힌 폴더의 단추를 누르지 않던 것(그 키는 이름 바꾸기다), 한글 이름이 다른 유니코드 꼴로 오면 골라지지
    않던 것, 이미 켜져 있는데 막힌 때의 안내가 없던 것.
  - 사소: 시작할 때 넘긴 곳이 20곳을 넘으면 알림이 사라지던 것, 낮은 패널에서 단추가 잘리던 것, 막힌 폴더 안의 자리를 "없습니다"라 하던
    것, 시작에 실패한 `--resident`의 창이 뒤에 숨던 것, 낡은 문서와 문구.
