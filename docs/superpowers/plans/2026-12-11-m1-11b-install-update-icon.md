# M1-11 추가분: 아이콘, 설치·제거, 자동 업데이트 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 0.7.0을 내기 전에 세 가지를 더한다. 앱 아이콘, 세 OS의 설치·제거 마무리, 새 버전을 알리고 한 번에 설치하는 자동 업데이트(PRD 4.3, SEC-02, PRIV-02)다.

**Architecture:**
- **아이콘:** 그림은 코드(`scripts/make-icons.py`)로 그리고 결과 파일을 저장소에 둔다. 각 OS의 묶음과 창이 그 파일을 쓴다.
- **설치·제거:**
  - Windows는 지금의 Inno Setup 설치 프로그램에 빠진 것(런처 `rf-open.exe`, 탐색기 대체 선택)을 더한다.
  - Linux는 tar.gz 안에 `install.sh`·`uninstall.sh`를 넣는다.
  - macOS는 DMG와 앱의 "완전 삭제…"가 이미 있으므로 아이콘만 더한다.
- **업데이트:**
  - 새 크레이트 `rf-update`가 버전 비교, GitHub Releases 읽기, 서명된 목록(`update.json`)의 ed25519 검증, 내려받기와 해시 검증을 맡는다.
  - 앱(rf-ui)은 그것을 작업 스레드에서 부르고, 알림·대화상자·설치 단계를 맡는다.
  - 서명은 릴리스 작업(demo.yml)이 저장소 비밀값 `RF_UPDATE_SIGNING_KEY`로 한다.

**Tech Stack:** M1-11과 같다. 더하는 것은 다음과 같다.
- `ed25519-dalek`(검증만)
- 이미 쓰는 `serde_json`·`sha2`
- Windows 실행 파일 리소스용 빌드 크레이트 하나(`embed-resource` 또는 `winresource`)

HTTPS는 OS에 딸린 `curl`을 하위 프로세스로 부른다.
- Windows 10 1803 이상과 Windows 11은 `%SystemRoot%\System32\curl.exe`
- macOS는 `/usr/bin/curl`
- Linux는 `/usr/bin/curl`

Rust TLS 스택을 들이지 않고, 무결성은 서명이 지킨다.

**Spec:** docs/PRD.md
- 4.2 배포 형태, 4.3 서명·공증·업데이트
- INST-01·04·05·06
- SEC-02, PRIV-01·02

## 이 계획의 결정 (사용자가 맡긴 것)

- 업데이트 확인은 기본으로 켜고 끌 수 있다(PRD 4.3).
  - 자동 확인은 하루에 한 번이고, 시작하고 30초 뒤에 작업 스레드에서 한다.
  - 데모의 릴리스는 모두 pre-release이므로 pre-release도 새 버전으로 본다. stable·beta 채널은 1.0에서 나눈다.
- 한 번에 설치하는 것은 서명된 `update.json`이 있고 그 사본이 스스로를 바꿀 수 있을 때뿐이다. 그 밖에는 새 버전을 알리고 내려받기 페이지를 연다.
  - 서명이 없거나 맞지 않을 때, 휴대용 사본일 때, 쓸 수 없는 위치일 때가 그 밖이다.
  - 휴대용 사본이 알림만 받는 것은 PRD 4.3대로다.
- 서명 키:
  - 공개 키는 `installer/update/update-key.pub.pem`에 있고, 앱에 32바이트로 들어간다.
  - 개인 키는 저장소 비밀값에만 둔다.
  - 비밀값이 없으면 릴리스는 서명 없이 나가고 경고를 남긴다. 그 릴리스는 알림만 된다.
- macOS의 한 번 설치는 다음 순서로 한다.
  1. 내려받은 DMG를 읽기 전용으로 붙인다.
  2. 새 앱을 지금 앱 옆에 복사한다.
  3. 앱이 끝난 뒤 작은 셸 도우미가 둘을 바꾸고 새 앱을 연다.
  4. 바꾸기에 실패하면 옛 앱이 그대로 남는다.
- 상주 모드와 "탐색기로 열기"(M1-11 Task 5), 설치 프로그램의 상주 선택(Task 6의 나머지)은 M1-12로 넘긴다. 0.7.0은 Task 1~4와 이 계획을 담는다.

## Global Constraints (이 계획의 추가분)

- M1-11의 Global Constraints를 모두 따른다.
- "racoon"(대소문자 무관)은 rf-core `identity.rs` 밖의 .rs 파일에 쓰지 않는다.
  - 저장소 이름은 `identity::REPOSITORY = "doguri25/Racoon-Finder"`로 거기에 둔다.
  - 묶음 파일 이름은 `DATA_DIR_NAME`에서 만든다.
- 네트워크는 업데이트 확인과 내려받기에만 쓴다(PRIV-02). 그 밖은 다음과 같다.
  - https만 쓴다. `--proto =https --proto-redir =https`이고, 넘어간 주소도 https여야 한다.
  - 보내는 것은 User-Agent `<DATA_DIR_NAME>/<VERSION>`뿐이다.
  - 텔레메트리는 없다.
- 업데이트 서명은 ed25519이고, 서명은 `update.json`의 바이트 그대로에 대한 64바이트 원시 서명이다(`openssl pkeyutl -sign -rawin`). 다음은 언제나 거절한다(SEC-02).
  - 서명이 맞지 않은 목록
  - 목록의 버전이 릴리스 태그와 다를 때
  - 지금보다 높지 않은 버전
  - 크기나 SHA-256이 다른 파일
- 테스트는 다음을 하지 않는다.
  - 네트워크에 나가지 않는다.
  - 진짜 설치 프로그램, `hdiutil`, `curl`을 실행하지 않는다.
  - 임시 폴더 밖에 쓰지 않는다.
  - 진짜 HOME·레지스트리를 건드리지 않는다.
- `curl`은 절대 경로로, 셸 없이, 인자 목록으로 부른다. Windows에서는 `CREATE_NO_WINDOW`로 부른다.
- 내려받은 파일은 OS 임시 폴더 안 `TEMP_PREFIX`로 시작하는 폴더에 둔다(INST-03). 다음 시작이 하루 지난 것을 지운다.
- `rf-open`은 바꾸지 않는다(크기 상한).
- 새 의존성은 `cargo deny check`를 통과해야 한다.
- 설치 프로그램을 다시 실행할 때(업그레이드, 자동 업데이트)는 사용자가 앱에서 끈 탐색기 대체를 다시 켜지 않는다.

## Review Focus

1. 서명이 없거나 틀린 릴리스, 같은 버전·낮은 버전은 절대 설치되지 않는다. 알림은 페이지 열기만이다.
2. 작업이 진행 중일 때 "설치하고 다시 시작"을 누르면, 앱을 끝낼 때처럼 먼저 묻는다. 작업은 조용히 잃지 않는다.
3. 오프라인, 프록시, `curl`이 없을 때는 이렇게 한다.
   - 자동 확인은 아무 말 없이 기록만 남긴다.
   - "지금 확인"은 이유를 한 줄로 알린다.
   - 창은 멈추지 않는다.
4. Windows에서 탐색기 대체를 골라 설치한 뒤 제거하면 HKCU의 등록이 모두 원래대로다. 업그레이드는 그 선택을 다시 켜지 않는다.
5. macOS 바꾸기가 중간에 실패하면 옛 앱이 열리는 상태로 남는다. Linux `install.sh`는 다시 실행해도 같은 결과다(업그레이드).

---

### Task A1: 앱 아이콘

**Files:**
- 이미 있음: `scripts/make-icons.py`, `installer/icons/*`, `crates/rf-ui/ui/app-icon.png`
- 고침:
  - 새 `apps/racoon-finder/build.rs`, `apps/racoon-finder/Cargo.toml`
  - `installer/windows/racoon-finder.iss`, `installer/macos/Info.plist`
  - `.github/workflows/demo.yml`
  - Slint 창들(`crates/rf-ui/ui/*.slint`의 `Window`)
  - `installer/windows/README.md`

- [ ] Windows: `racoon-finder.exe`에 `installer/icons/app.ico`를 리소스로 넣는다.
  - 빌드 스크립트는 대상이 Windows이고 호스트도 Windows일 때만 리소스를 만든다. Linux에서 도는 교차 clippy는 그대로 녹색이어야 한다.
  - 의존성 크레이트는 `cargo deny`를 통과해야 한다.
- [ ] Inno에는 `SetupIconFile`을 둔다. 제거 목록 아이콘은 exe의 아이콘이다.
- [ ] macOS: 묶음에 `Contents/Resources/AppIcon.icns`를 넣고, `Info.plist`에 `CFBundleIconFile` = `AppIcon`을 넣는다. demo.yml이 그 파일이 있는지 확인한다.
- [ ] Linux: tar.gz에 `app-256.png`를 넣는다. 데스크톱 항목은 A2에서 다룬다.
- [ ] 앱의 모든 최상위 창(주 창, 작업 창, 따로 선 대화상자 창)에 `icon: @image-url("app-icon.png")`를 둔다.
- [ ] 테스트: `app-icon.png`가 256×256 PNG로 읽힌다(rf-ui, `image` 크레이트).
- [ ] 커밋: `feat: the app has an icon on every system`

### Task A2: 설치와 제거 마무리

**Files:**
- `installer/windows/racoon-finder.iss`, `installer/windows/README.md`
- 새 `installer/linux/install.sh`, `installer/linux/uninstall.sh`, `installer/linux/app.desktop`
- 새 `apps/racoon-finder/src/install_scripts.rs`(스크립트의 이름·폴더를 확인하는 테스트)
- `installer/demo/{windows,macos,linux}.txt`
- `.github/workflows/demo.yml`
- `crates/rf-ui/src/lib.rs`(창의 app id 한 줄), `apps/racoon-finder/build.rs`·`Cargo.toml`(A1 리뷰의 작은 지적)

- [ ] **Windows 설치 프로그램:**
  - `[Files]`에 `rf-open.exe`를 더한다. 지금은 빠져 있어서, 설치한 사본은 탐색기 대체를 켤 수 없다.
  - `[Tasks]`에 `winx`를 더한다. 이름은 앱의 설정과 같은 "탐색기 대체 (실험적)"이고, `Flags: unchecked`다. 고르면 설치 끝(`ssPostInstall`)에 `{app}\racoon-finder.exe --winx on`을 창 없이 기다려 실행한다. 0이 아니면 기록에 남기고, 조용한 설치가 아니면 종료 코드별 문장으로 알린다. 설치는 계속한다.
  - `UsePreviousTasks=no`를 둔다. Inno는 기본으로 지난 설치가 고른 작업을 마법사와 `/TASKS`보다 먼저 되살리고, `dontinheritcheck`는 하위 작업에만 듣는다. 그래서 그것만으로는 업그레이드나 자동 업데이트가 앱에서 끈 탐색기 대체를 다시 켠다. 탐색기 대체는 이번 실행에서 고르거나 `/TASKS`로 넘길 때만 켠다.
  - 제거는 지금처럼 `--cleanup`이 원장을 되돌린다. 탐색기 대체도 그 안에 있다. `usUninstall`은 파일을 지우기 전이라 exe와 `rf-open.exe`가 아직 있다.
  - 제거는 다음 경우 아무것도 지우지 않고 멈춘다(`usUninstall`에서 `Abort`, 조용한 제거가 아니면 알린다). 3(앱이 아직 실행 중)과 4(백업 실패)는 원장을 되돌리기 전에 끝나므로 탐색기 대체가 그대로 남는다. 또 `--cleanup`이 어떻게 끝났든(실행하지 못했어도) 폴더 열기 명령(`HKCU\Software\Classes\Directory\shell\open\command`)이 아직 이 설치의 `rf-open.exe`를 가리키면 멈춘다. 이때 `rf-open.exe`를 지우면 폴더가 아예 열리지 않는다. 그 밖의 실패(1·5)는 알리고 계속한다.
- [ ] **CI 설치 검사(demo.yml, x64):**
  - 묶음 단계에서 exe의 버전 정보(`FileDescription`이 DISPLAY_NAME, `FileVersion`이 작업 공간 버전)를 확인한다. 아이콘과 같은 리소스라 아이콘이 빠진 exe도 여기서 걸린다.
  - 탐색기 대체가 쓰는 키 여섯(`Directory`·`Drive`의 `open`·`explore`, 내 PC, 휴지통)의 기본값을 첫 설치 전에 읽는다. 키가 없으면 없다고 적어 둔다.
  - `/TASKS="winx"`로 설치한다. 뒤에 `rf-open.exe`가 있고, 여섯 키가 모두 설치 폴더의 `rf-open.exe`를 가리키는지(대소문자 무관) 본다. 설치 기록에 `--winx on done`이 있고 실패 줄이 없어야 한다.
  - 앱처럼 인스턴스 잠금을 잡은 채 제거한다. `--cleanup`이 3으로 끝나고 제거가 멈추며, 파일과 키가 그대로인지 본다.
  - 잠금을 놓고 다시 제거한다. 여섯 키가 첫 설치 전과 같은지 본다. 없었으면 없고, 있었으면 같은 값이다.
  - 다시 `/TASKS="winx"`로 설치하고 `--winx off`로 끈 뒤 `/TASKS` 없이 덮어 설치한다. 기록에 `--winx on`이 없고 키가 첫 설치 전과 같은지 본다. 실패하면 키와 모든 기록을 출력한다.
- [ ] **Linux `install.sh`:**
  - 프로그램 폴더는 데이터 폴더가 아니다. 앱은 데이터를 `$HOME/.local/share/<DATA_DIR_NAME>/`에 두고(`AppPaths::other`, `XDG_DATA_HOME`은 보지 않는다), `--cleanup`은 그 폴더를 통째로 지운다.
  - 그래서 프로그램은 `$HOME/.local/lib/<DATA_DIR_NAME>/`에 둔다. 실행 파일, `uninstall.sh`, 아이콘, 표시 파일 `installed`가 들어간다. `installed`는 업데이트가 "설치한 사본"을 알아보는 표시다.
  - `$HOME/.local/bin/<실행 파일 이름>`에 심볼릭 링크를 둔다. `current_exe()`가 링크를 풀므로 `portable`·`installed` 표시는 진짜 파일 옆에서 찾는다. 링크는 없을 때 만들고, 우리 프로그램을 가리키거나(경로를 어떻게 적었든, `-ef`) 아무 데도 가리키지 않을 때만 바꾼다. 다른 링크나 파일은 두고 알린다.
  - 메뉴 항목과 아이콘은 데스크톱 환경이 읽는 `${XDG_DATA_HOME:-$HOME/.local/share}` 아래에 둔다. `applications/<BUNDLE_ID>.desktop`과 `icons/hicolor/256x256/apps/<BUNDLE_ID>.png`다. 메뉴 항목은 틀 `app.desktop`을 채워 쓴다. `StartupWMClass`는 `BUNDLE_ID`이고, 앱은 같은 값을 창의 app id로 준다(`slint::set_xdg_app_id`, `rf_ui::run`).
  - 첫 설치는 메뉴 항목과 아이콘의 경로를 프로그램 폴더의 `paths`에 적는다. 다시 설치할 때와 `uninstall.sh`는 그 경로를 쓴다(끝이 위와 같을 때만). 그래서 앱이 시작한 업데이트처럼 `XDG_DATA_HOME`이 다른 환경에서도 같은 곳을 찾는다.
  - 파일마다 `.new`로 복사한 뒤 `mv -f`로 바꾼다. 그래서 다시 실행하면 업그레이드다.
  - 실행 중인 앱이 있으면 끝내 달라고 말하고 종료 코드 3으로 멈춘다. 앱의 `state/instance.lock`을 `flock -n`으로 잡아 본다(앱의 잠금도 flock(2)이다). `flock`이 없으면 한 줄로 알리고 계속한다.
- [ ] **Linux `uninstall.sh [--keep-data] [--backup-settings <파일>]`:**
  - 앱의 `--cleanup`으로 데이터와 원장을 정리한다. `--keep-data`면 건너뛴다. 3(실행 중)·4(백업 실패)면 아무것도 지우지 않고 그 코드로 끝나고, 그 밖의 코드면 알리고 계속한다.
  - 그다음 설치한 파일을 지우고, 무엇을 했는지 출력한다. 링크는 우리 실행 파일을 가리키는 심볼릭 링크(프로그램을 지우기 전에 `-ef`로 본다)이거나 아무 데도 가리키지 않는 우리 경로의 링크일 때만, 프로그램 폴더는 `installed`가 있을 때만 지운다. 남긴 것이 있으면 5로 끝난다. 지운 것이 하나도 없으면 "이 사용자에게 설치되어 있지 않습니다"라고 알린다.
  - 두 스크립트는 로캘을 앱처럼 읽는다: `LANGUAGE`(첫 항목), `LC_ALL`, `LC_MESSAGES`, `LANG` 순서다.
- [ ] 두 스크립트는 맨 위에 `DATA_DIR_NAME`·`BUNDLE_ID`·`DISPLAY_NAME`·`EXE_NAME`을 둔다. 앱의 테스트가 `include_str!`로 읽어 `rf_core::identity`와 맞는지 본다. 장소를 정하는 줄은 두 스크립트가 글자까지 같은지도 본다.
- [ ] **CI(Linux 묶음 단계):**
  - tar.gz에 `install.sh`·`uninstall.sh`·`app.desktop`을 더하고, 실행 비트를 지킨다.
  - `shellcheck -s sh`로 두 스크립트를 검사한다. 실행 서버에 없으면 실패한다.
  - 임시 `HOME`·`XDG_DATA_HOME`으로 `install.sh` → 링크로 `--cleanup-plan` → `XDG_DATA_HOME` 없이 `install.sh`(업그레이드) → 앱의 잠금을 `flock`으로 잡은 채 `install.sh`(3으로 끝나고 프로그램을 바꾸지 않는다) → `XDG_DATA_HOME` 없이 `uninstall.sh` → 다시 `uninstall.sh`(설치되어 있지 않다고 알린다)를 돈다. 파일이 생기고 사라지는지 본다. `desktop-file-validate`는 있으면 돌리고, 없으면 그렇다고 한 줄 남긴다.
- [ ] 안내 글(`installer/demo/*.txt`)에 OS별 설치·제거 방법을 적는다. macOS는 DMG로 설치하고, "완전 삭제…"로 지운다.
- [ ] 커밋: 설치 프로그램 하나, Linux 스크립트 하나, 문서 하나.

### Task A3: 업데이트 크레이트 `rf-update`

**Files:** 새 `crates/rf-update/{Cargo.toml, src/lib.rs, src/*.rs, tests/fixtures/*}`, `crates/rf-core/src/identity.rs`(`REPOSITORY`), `deny.toml`(필요할 때만)

**Interfaces (Produces):**
- `Version`(x.y.z): `Version::parse("v0.7.1" | "0.7.1") -> Option<Version>`, `Ord`, `Display`.
- 릴리스 목록:
  - `Release { version: Version, tag: String, page: String, prerelease: bool, assets: Vec<Asset> }`
  - `Asset { name: String, url: String, size: u64 }`
  - `parse_releases(json: &[u8]) -> Result<Vec<Release>, UpdateError>`: GitHub REST `GET /repos/{REPOSITORY}/releases?per_page=20`의 응답을 읽는다. draft와 `vX.Y.Z`가 아닌 태그는 뺀다.
- `newest(releases: &[Release], current: Version) -> Option<&Release>`: `current`보다 높은 것 중 가장 높은 것.
- 서명된 목록:
  - `Manifest { version: Version, files: Vec<Entry> }`
  - `Entry { name: String, sha256: [u8; 32], size: u64 }`
  - `Manifest::verified(json: &[u8], sig: &[u8], key: &[u8; 32]) -> Result<Manifest, UpdateError>`: 서명을 먼저 검증하고 그다음 읽는다.
- `PUBLIC_KEY: [u8; 32]`: `installer/update/update-key.pub.pem`의 키다. 테스트가 PEM과 같은지 본다.
- `Fetch` 트레이트:
  - `fn get(&self, url: &str, max: u64) -> Result<Vec<u8>, UpdateError>`
  - `fn save(&self, url: &str, to: &Path, max: u64) -> Result<(), UpdateError>`
  - 구현체 `Curl`이 있다. 인자를 만드는 순수 함수는 따로 두고 테스트한다.
- `check(fetch: &dyn Fetch, current: Version) -> Result<Option<Found>, UpdateError>`:
  - `Found { release: Release, signed: Signed }`
  - `Signed`는 `Verified(Manifest) | Unsigned | Invalid(UpdateError)` 중 하나다.
  - 목록의 버전이 태그와 다르거나 `current` 이하면 `Invalid`다.
- `fetch_file(fetch: &dyn Fetch, release: &Release, entry: &Entry, dir: &Path) -> Result<PathBuf, UpdateError>`: 크기와 SHA-256을 검증한다. 틀리면 파일을 지운다.
- `package_for(target: Target, version: &Version) -> Option<String>`: 이 사본이 받을 파일 이름이다.
  - Windows x64·arm64 설치형: `<DATA_DIR_NAME>-setup-<v>-windows-<arch>.exe`
  - macOS: `<DATA_DIR_NAME>-demo-<v>-macos-arm64.dmg`
  - Linux x64: `<DATA_DIR_NAME>-demo-linux-x64.tar.gz`
- `UpdateError`는 사람에게 보일 짧은 종류다(네트워크, curl 없음, 응답 형식, 서명, 버전, 크기·해시, 입출력). 문구는 rf-ui가 정한다.

- [ ] 테스트:
  - 버전 순서
  - 실제 GitHub 응답 모양의 고정 JSON으로 릴리스를 읽고 고르기(draft, 이상한 태그, pre-release 포함)
  - 서명 검증:
    - 맞음
    - 바이트 하나 바뀜
    - 다른 키
    - 길이가 틀린 서명
    - **openssl이 만든 서명**(고정 파일로 둔다. 시험용 키는 저장소의 업데이트 키가 아니다)
  - `check`:
    - 서명 없음 → `Unsigned`
    - 낮은 버전의 목록 → `Invalid`
    - 태그와 다른 목록 → `Invalid`
  - `fetch_file`: 크기나 해시가 틀리면 지운다.
  - `curl` 인자: https만 쓰고, 셸 없이 부른다.
- [ ] 커밋: 크레이트 하나와 identity 한 줄.

### Task A4: 앱의 업데이트

**Files:**
- rf-ui:
  - `settings.rs`(`check_updates`)
  - 상태 파일(마지막 확인 시각)
  - 새 `state/update.rs`, `controller/update.rs`
  - `state/view_menu.rs`
  - `words.rs`·i18n ko/en
  - `dialogs.rs`
- `apps/racoon-finder`(필요하면)
- `installer/windows/racoon-finder.iss`(`[Run]`의 다시 시작)
- `.github/workflows/demo.yml`(릴리스 작업의 `update.json`과 서명)
- `docs/ux/keyboard.md`

- [ ] **설정과 메뉴:**
  - 설정 `check_updates: bool`. 기본 true이고, 기본값이면 쓰지 않는다. 설정 버전은 그대로다.
  - 메뉴는 보기 ▸ 설정 ▸ 업데이트 ▸ [✓ 자동으로 확인] · "지금 확인"이다.
  - 자동 확인은 켜져 있고 24시간이 지났을 때 시작 30초 뒤에 한다.
- [ ] **이 사본이 스스로를 바꾸는 길(`UpdateWay`):** 시작 때 한 번 정한다. `removal::Offer`와 같은 방식이다.
  - Windows 설치형(portable 표시 없음): `Installer`
  - macOS에서 쓸 수 있는 폴더 안의 `.app`: `MacBundle`
  - Linux에서 실행 파일 옆에 `installed`가 있으면: `LinuxScript`
  - 그 밖: `PageOnly`
- [ ] **새 버전이 있을 때:** 대화상자 "Racoon Finder <새>이 나왔습니다 (지금 <현재>)"를 띄운다. 단추는 셋이다.
  - "설치하고 다시 시작": 서명이 맞고 길이 `PageOnly`가 아닐 때만 보인다.
  - "내려받기 페이지": `opener`로 `page`를 연다.
  - "나중에"
  - "지금 확인"이 새 버전을 찾지 못하면 "최신 버전입니다 (<현재>)"라고 알린다.
  - 실패하면 이유를 알린다. 자동 확인의 실패는 로그만 남긴다.
- [ ] **설치:**
  - 작업이 진행 중이면 앱을 끝낼 때와 같은 질문을 먼저 한다.
  - 작업 스레드가 `fetch_file`로 받는다. 받는 동안은 알림이나 상태 줄에 보인다.
  - 이어서 길마다 이렇게 한다.
    - `Installer`: `setup.exe /SILENT /SUPPRESSMSGBOXES /NORESTART /RFRESTART=1`을 떼어 실행하고, 앱은 끝난다. `.iss`의 `[Run]`은 `{param:RFRESTART}`가 1일 때 앱을 다시 띄운다.
    - `MacBundle`:
      1. `hdiutil attach -nobrowse -noautoopen -readonly -mountpoint <임시>`로 붙인다.
      2. `ditto`로 새 앱을 `<지금 앱 폴더>/.<이름>.app.new`에 복사한다.
      3. `detach`한다.
      4. 셸 도우미를 띄운다. 도우미의 내용은 코드에 고정하고, 경로는 인자로만 넘긴다. 도우미는 이 pid가 끝나기를 기다리고, 둘을 바꾸고, 옛 것을 지우고, `open`한다. 실패하면 옛 앱을 되돌린다.
      5. 앱은 끝난다.
    - `LinuxScript`:
      1. 임시 폴더에 `tar -xzf`로 푼다.
      2. 도우미를 띄운다. 도우미는 pid를 기다리고, 새 `install.sh`를 실행하고, 다시 띄운다.
      3. 앱은 끝난다.
- [ ] 시작 때 `<임시>/<TEMP_PREFIX>update-*` 중 하루 지난 것을 지운다.
- [ ] **릴리스 작업(demo.yml):**
  1. 파일 7개를 모은 뒤 `update.json`을 만든다. 내용은 버전과, 파일마다 이름·SHA-256(16진수)·크기다.
  2. `RF_UPDATE_SIGNING_KEY`가 있으면 `openssl pkeyutl -sign -rawin`으로 `update.json.sig`를 만든다.
  3. `installer/update/update-key.pub.pem`으로 검증한다. 맞지 않으면 작업이 실패한다. 비밀값이 다른 키일 때다.
  4. 둘을 함께 올린다.
  5. 비밀값이 없으면 `::warning::`를 남기고 둘 다 올리지 않는다.
- [ ] 문서: keyboard.md에 업데이트 절을 둔다. 확인하는 때, 보내는 것(User-Agent뿐), 끄는 법, 길별 설치, 손으로 확인할 것을 적는다.
- [ ] 테스트:
  - 메뉴·대화상자·알림의 상태
  - `UpdateWay`의 결정(임시 배치)
  - 도우미 인자 만들기(순수)
  - 24시간 규칙
  - 작업 중 질문
- [ ] 커밋: 설정·메뉴·확인 하나, 설치 하나, CI 하나, 문서 하나.

### 0.7.0 배포

M1-11의 Task 7을 따른다. 범위는 Task 1~4와 이 계획(A1~A4)이다.
- README, 릴리스 노트, plans/README.md에 상주 모드가 M1-12로 넘어갔다고 적는다.
- `RF_UPDATE_SIGNING_KEY`가 없으면 0.7.0은 서명 없이 나간다. 0.7.0은 업데이트를 받는 첫 버전이므로, 서명은 0.7.1부터 쓰인다. 릴리스 노트에 그렇게 적는다.

## 실행 순서

1. A1(본 작업 트리)과 A3(따로 된 작업 트리)를 함께 한다. A3는 새 크레이트라 겹치지 않는다.
2. 둘 다 리뷰를 받은 뒤 A2를 한다.
3. 그다음 A4를 하고, 마지막에 0.7.0을 낸다.
