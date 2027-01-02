# 구현 계획 목록

기준 문서: [`docs/PRD.md`](../../PRD.md)

## 실행 순서

| 순서 | 계획 | 내용 | 실행 위치 |
|---|---|---|---|
| 1 | [M0 기술 검증](2026-10-22-m0-tech-spike.md) | Slint 게이트 6개, 탐색기 대체·Win+E·`/select`, NSFileViewer, 복사 성능, OpenDAL, 압축 라이브러리, 색인 속도, 변경 원장 VM 검증, 설치 도구. 마지막 과제에서 결정 표를 채우고 PRD를 갱신한다. | 대부분 Windows 11·macOS 15 실기. 과제 1, 13, 17, 18, 21과 과제 19의 1~3단계는 Linux에서 가능 |
| 2 | [M1-01 워크스페이스와 rf-core](2026-10-22-m1-01-workspace-core.md) | Cargo 워크스페이스, CI, cargo-deny, `VPath`·`Entry`·`AppPaths`·오류 타입 | Linux에서 가능(Windows·macOS 테스트는 CI가 실행) |
| 3 | [M1-02 rf-platform과 rf-vfs](2026-10-22-m1-02-vfs-local.md) | OS 기능(자연 정렬, 휴지통, 파일 ID, 감시), `Provider` 트레이트, `LocalProvider`, 정렬·필터, 10만 항목 벤치마크 | 과제 1~14는 Linux, 15~18은 실기 |
| 4 | [M1-03 rf-jobs](2026-10-22-m1-03-jobs-engine.md) | 복사·이동·삭제 작업 엔진, 충돌 처리, `.rfpart` 원자적 쓰기, 저널·복구, 되돌리기 기록, 결함 주입 테스트 | 과제 1~19는 Linux(OS별 테스트는 CI), 20~21은 실기 |
| 5 | [M1-04 rf-ledger](2026-10-22-m1-04-change-ledger.md) | 변경 원장(선기록, 역순 복원), HKCU 레지스트리·macOS 기본값 백엔드, 클린 삭제 코어 | Linux에서 가능(OS 백엔드는 CI가 실행) |
| 6 | [M1-05 데모 UI 셸](2026-10-29-m1-05-demo-ui-shell.md) | `rf-ui`(Slint) 듀얼 패널 데모 앱: 탐색, 탭, 폴더 트리, 새 폴더·이름 바꾸기·휴지통·복사·이동(PICK)·충돌·되돌리기, 설정, OS별 데모 산출물 | Linux에서 가능(Xvfb 스크린샷, Windows·macOS 실행 파일은 CI가 만듦) |
| 7 | [M1-06 데모 2판](2026-10-29-m1-06-demo-2.md) **(완료, 0.2.0)** | OS별 단축키 배정표, 레이아웃 전환·분할선, 탭·주소창 고급, 보기 모드·열·폴더별 보기, 선택 도구, 빠른 보기·미리보기 패널, OS 호환 클립보드·경로 복사, 속성·체크섬, 연결 프로그램·터미널, 완료 보고·OS 알림·트레이, 코어 후속 정리, 0.2.0 | Linux에서 구현(OS 코드는 CI가 검증, 대화형 세션이 필요한 검사는 손으로) |
| 8 | [M1-07 데모 3판](2026-11-02-m1-07-demo-3.md) **(완료, 0.3.0)** | 다른 앱과 주고받는 끌어 놓기(Windows OLE, macOS NSDragging), 놓을 때의 동작(OS별 보조키·설정·묻기), 머무르면 열기·자동 스크롤·이동 되돌리기 알림, Windows 셸 메뉴, macOS 공유, 0.3.0 | Linux에서 구현(OS 코드는 CI가 검증, 실제 끌기와 메뉴는 손으로) |
| 9 | [M1-08 데모 4판](2026-11-05-m1-08-demo-4.md) **(완료, 0.4.0)** | OS 썸네일(VIEW-09), 즐겨찾기 편집·끌어 놓아 추가·최근 폴더, 링크 만들기(바로 가기·별칭·심볼릭 링크·정션), 마우스 4·5번·트랙패드·길게 누르기·체크박스 선택, 되돌리기 기록·상태 표시줄, Windows 설치 프로그램(사용자 단위, AUMID, 클린 삭제), macOS 디스크 이미지와 완전 삭제, 설정 버전, 0.4.0 | Linux에서 구현(OS 코드는 CI가 검증, 썸네일·링크·설치는 손으로) |
| 10 | [M1-09 데모 5판](2026-11-13-m1-09-demo-5.md) **(완료, 0.5.0)** | M1 Alpha의 남은 빈칸: 전송의 남은 선택(다시 시도, 정책 두 가지, 현재 파일·속도 그래프·순서 바꾸기), 새 파일·Tab 이름 바꾸기·방문 기록, 패널별 트리·툴바 숨김·창 위치, 썸네일 보기·타일·열, 휴지통과 내 PC, 테마 토큰·고대비·밀도·글자 크기, 한국어·영어(Fluent), 0.5.0 | Linux에서 구현(OS 코드는 CI가 검증, 휴지통·고대비·언어는 손으로) |
| 11 | [M1-10 데모 6판](2026-11-20-m1-10-demo-6.md) **(완료, 0.6.0)** | M1-09가 넘긴 것: 휴지통 보내기·영구 삭제의 다시 시도, 작업 패널 높이 상한, 재시작 없는 언어 전환, 주 창에 딸린 작업 창, 앱이 그리는 메뉴, 창 여러 개(LAY-07), 창 사이 끌어 놓기(DND-01), 0.6.0 | Linux에서 구현(딸린 창·OS 끌기는 CI와 손으로) |
| 12 | [M1-11 데모 7판](2026-12-10-m1-11-demo-7.md) **(완료, 0.7.0)** | Task 1~4: 탐색기 대체(WINX) 1차. 두 번째 실행이 넘기는 열기 요청(`rf-ipc`, Named Pipe·Unix 소켓)과 열 곳(WINX-05), 경량 런처 `rf-open`(WINX-03), 원장을 거치는 HKCU 등록과 Win+E(WINX-01·06·07, 실험적·기본 꺼짐). [추가분](2026-12-11-m1-11b-install-update-icon.md)(A1~A4): 앱 아이콘, 설치·제거 마무리(설치 프로그램의 런처와 탐색기 대체 선택, 되돌릴 수 없으면 멈추는 제거 프로그램, Linux `install.sh`·`uninstall.sh`), 자동 업데이트(`rf-update`, PRD 4.3), 0.7.0. 상주 모드와 "탐색기로 열기"(Task 5), 설치 프로그램의 상주 선택(Task 6의 나머지)은 M1-12로 넘겼다 | Linux에서 구현(파이프·레지스트리·설치 스크립트는 CI, 진입 경로·Win+E·업데이트는 실제 PC에서 손으로) |
| 13 | [M1-12 상주 모드](2026-12-22-m1-12-resident.md) **(완료, 0.8.0)** | 로그인할 때 창 없이 시작해 트레이에서 기다리는 상주 모드(WINX-04, 기본 꺼짐), 메뉴와 트레이의 "탐색기로 열기"(WINX-08), 설치 프로그램의 상주 선택(INST-01)과 상주하는 앱을 끝내는 `--quit` | Linux에서 구현(레지스트리·설치·창 없는 시작은 CI, 로그인 시작과 트레이 아이콘은 실제 PC에서 손으로) |
| 14 | [M2-01 찾기](2026-12-22-m2-01-search.md) **(완료, 0.9.0)** | M2의 첫 계획. 거르기 칸의 와일드카드·글자 그대로·정규식(FIND-01), 하위 폴더에서 이름·내용·크기·날짜·종류·속성으로 찾기(FIND-02~04, 새 크레이트 `rf-search`), 플랫 뷰(FIND-06) | Linux에서 구현(파일 시스템 테스트는 세 OS의 CI, 드라이브 전체와 온라인 전용 파일은 실제 PC에서 손으로) |
| 15 | [M2-02 압축 파일 열기와 풀기](2026-12-22-m2-02-archives.md) **(완료, 0.10.0)** | 압축 파일을 폴더처럼 열어 보고(ARC-01), 골라 풀고(ARC-05), 한글 이름·암호·분할 압축·위험한 항목을 제대로 다룬다(ARC-02, 06~08, SEC-04). 새 크레이트 `rf-archive`(순수 Rust). 만들기와 안에서 편집하기(ARC-03·04, DND-04)는 M2-03 | Linux에서 구현(테스트는 세 OS의 CI) |
| 16 | [M2-03 압축 파일 만들기와 고치기](2026-12-22-m2-03-make-archives.md) **(완료, 0.10.0)** | 고른 항목을 ZIP·7z·TAR로 묶고(ARC-03: 압축 수준, 암호, 나누기), ZIP·7z 안에 넣고 지우고 이름을 바꾼다(ARC-04). 끌어 놓기의 "압축해서 넣기"(DND-04) | Linux에서 구현(테스트는 세 OS의 CI) |
| 17 | [M2-04 사진 뷰어와 그림 미리 보기](2026-12-22-m2-04-photos.md) **(완료, 0.11.0)** | 사진을 별도 창과 전체 화면에서 넘겨 보고 확대·회전하고 촬영 정보를 본다(VIEW-04). SVG·PSD·HEIC·AVIF·RAW 미리 보기(VIEW-03의 그림 부분). 새 크레이트 `rf-preview` | Linux에서 구현(OS 코덱은 두 OS의 CI, 실제 사진은 실제 PC에서 손으로) |
| 18 | [M2-05 텍스트 뷰어](2026-12-23-m2-05-text.md) **(완료, 0.12.0)** | 1 GB 텍스트도 바로 열리는 뷰어: 줄 번호, 찾기, 줄바꿈, 인코딩 바꾸기, 줄 복사(VIEW-06, I18N-07의 텍스트 부분) | Linux에서 구현(테스트는 세 OS의 CI) |
| 19 | [M2-06 PDF](2026-12-23-m2-06-pdf.md) **(완료, 0.12.0)** | 앱 안에서 PDF를 넘겨 보고 찾고 인쇄한다. 읽기는 한도가 있는 별도 프로세스가 한다(VIEW-05) | Linux에서 구현(테스트는 세 OS의 CI) |
| 20 | [M2-07 미리 보기 형식](2026-12-23-m2-07-formats.md) **(완료, 0.12.0)** | 코드 색, Markdown, 표, 16진수, 압축 파일 목록, 글꼴, 폴더 크기(VIEW-03) | Linux에서 구현(테스트는 세 OS의 CI) |
| 21 | [M2-08 소리와 동영상](2026-12-23-m2-08-media.md) **(완료, 0.12.0)** | 미리 보기와 빠른 보기에서 재생하고 앨범 아트와 태그를 보인다(VIEW-03) | Linux에서 구현(테스트는 세 OS의 CI) |
| 22 | [M2-09 파일 속의 열](2026-12-23-m2-09-columns.md) **(완료, 0.12.0)** | 이미지 크기, 촬영한 날짜, 재생 시간, 가수, 앨범, PDF 쪽수 열과 그 정렬(NAV-07) | Linux에서 구현(테스트는 세 OS의 CI) |
| 23 | [M2-10 믿을 수 있는 전송](2026-12-23-m2-10-sure-transfers.md) **(완료, 0.12.0)** | 복사한 뒤 다시 읽어 확인, 끊긴 작업 이어 하기, 디스크별 일정(XFER-08·10·02) | Linux에서 구현(테스트는 세 OS의 CI) |
| 24 | [M2-11 빠른 복사](2026-12-23-m2-11-fast-copies.md) **(완료, 0.12.0)** | 작은 파일을 여럿이 함께, 큰 파일은 앞서 읽고 캐시를 거치지 않고, 옮길 것이 없는 복사는 옮기지 않기(XFER-03·04·05) | Linux에서 구현(테스트는 세 OS의 CI) |
| 25 | [M2-12 한글 이름과 표기](2026-12-24-m2-12-hangul-names.md) **(완료, 0.12.0)** | 풀어진 한글 이름을 알아보고 합치기, 복사할 때 합치기, 날짜·숫자·크기를 시스템의 표기로(I18N-03·04) | Linux에서 구현(테스트는 세 OS의 CI) |
| 26 | [M2-13 모음](2026-12-24-m2-13-collections.md) **(완료, 0.12.0)** | 여러 곳의 파일을 참조로 모아 두는 가상 폴더(FIND-07) | Linux에서 구현(테스트는 세 OS의 CI) |
| 27 | [M2-14 클라우드 상태와 폴더별로 묶기](2026-12-24-m2-14-cloud-and-groups.md) **(완료, 0.12.0)** | OneDrive·iCloud 파일의 상태 아이콘(NAV-17), 하위 폴더까지 본 목록을 폴더별로 묶기(FIND-06) | Linux에서 구현(테스트는 세 OS의 CI) |
| 28 | [M2-15 macOS에서 Finder 대신 쓰기](2026-12-24-m2-15-macos-finder.md) **(완료, 0.12.0)** | 다른 앱의 "Finder에서 보기"·Dock·`open -a`·URL·서비스 메뉴로 열기(MACX-01, 02), 메뉴 막대 상주(MACX-06), 전체 디스크 접근 안내(MACX-05) | Linux에서 구현(테스트는 세 OS의 CI) |
| 29 | [M2-16 macOS의 남은 일](2026-12-24-m2-16-macos-rest.md) **(완료, 0.12.0)** | 끝내기와 앱 메뉴(INST-05), 휴지통에서 되돌려 놓기, Finder의 태그, 외장 디스크 꺼내기 | Linux에서 구현(테스트는 세 OS의 CI) |
| 30 | [M2-17 문서 미리 보기](2026-12-24-m2-17-documents.md) **(완료, 0.12.0)** | Office·한글 문서를 설치된 프로그램의 미리 보기 처리기로 보이기(VIEW-03, 08), macOS는 첫 쪽 | Linux에서 구현(테스트는 세 OS의 CI) |
| 31 | [M3-01 일괄 이름 바꾸기](2026-12-24-m3-01-rename-many.md) **(완료, 0.12.0)** | 규칙을 쌓아 여러 이름을 한꺼번에 바꾸기: 미리 보기, 메타데이터 변수, 맞바꾸기, 한 번에 되돌리기, 프리셋(REN-01~06). 새 크레이트 `rf-rename` | Linux에서 구현(테스트는 세 OS의 CI) |
| 32 | [M3-02 폴더 비교와 동기화](2026-12-24-m3-02-compare-folders.md) **(완료, 0.12.0)** | 두 폴더를 하위까지 비교하고 업데이트·똑같이·양쪽으로 맞추기, 옛 파일은 휴지통에, 한 번에 되돌리기(SYNC-01~04). 새 크레이트 `rf-sync` | Linux에서 구현(테스트는 세 OS의 CI) |
| 33 | [M3-03 파일의 아이콘](2026-12-30-m3-03-file-icons.md) **(완료, 0.13.0)** | 목록, 아이콘 보기, 미리 보기, 속성에 OS가 보이는 그 파일의 아이콘(THEME-08의 시스템 아이콘). Linux 빌드는 Ubuntu 26.04 | Linux에서 구현(테스트는 세 OS의 CI) |
| 34 | [M3-04 중복 파일 찾기](2026-12-30-m3-04-duplicates.md) **(완료, 0.13.0)** | 여러 폴더에서 내용, 이름과 크기, 이름이 같은 파일을 묶어 보이고, 하나를 남기고 휴지통으로 보내거나 옮기거나 하드 링크로 바꾸기, 한 번에 되돌리기(DUP-01~03) | Linux에서 구현(테스트는 세 OS의 CI) |
| 35 | [M3-05 휴지통 비우기와 빛의 테마](2026-12-31-m3-05-light.md) **(완료, 0.14.0)** | 휴지통을 단추로 비우기(NAV-16), 창 전체가 한 장의 빛인 테마 여덟, 테마 파일 가져오기·내보내기, OS 강조색(THEME-02·05·06) | Linux에서 구현(테스트는 세 OS의 CI) |
| 36 | [M3-06 파일 바꾸기](2026-12-31-m3-06-convert.md) **(완료, 0.14.0)** | 오른쪽 클릭 ▸ 바꾸기로 그림, PDF, 한글·Office 문서, 표, 압축 파일, 소리·동영상을 다른 형식으로(CONV-01·02·04·05). 새 크레이트 `rf-convert` | Linux에서 구현(테스트는 세 OS의 CI) |
| 37 | [M3-07 라벨과 태그, 폴더 크기, 디스크 사용량](2026-12-31-m3-07-labels-and-sizes.md) **(완료, 아직 내지 않음)** | 색 라벨과 태그를 붙이고 거르고 찾고 모아 보기, 옮기면 따라가기, 크기 열의 폴더 크기와 비율 막대, 디스크 사용량 창(META-01·02·03·06·07) | Linux에서 구현(테스트는 세 OS의 CI) |
| 38 | [M3-08 내 키로 쓰는 AI](2027-01-01-m3-08-ai.md) **(진행 중)** | Claude, ChatGPT, Gemini 가운데 하나를 자기 키로: 키 설정, 말로 이름 바꾸기, 말로 찾기, AI에게 묻기(AI-01~09). 새 크레이트 `rf-ai`, 문서의 글 읽기. 조사한 사실은 [`docs/research/ai`](../../research/ai) | Linux에서 구현(테스트는 세 OS의 CI, 나머지는 실제 PC에서 손으로) |
| 39 | [M3-09 교사 도구와 문서 내용 검색](2027-01-01-m3-09-teacher.md) **(진행 중)** | 명렬표, 학생별 폴더, 과제 수합 확인, 개인정보 찾기, 이름을 바꾸어 AI에 보내기, 한글·PDF·Office 속의 글 찾기(EDU-01~06, FIND-02). 새 크레이트 `rf-roster` | Linux에서 구현(테스트는 세 OS의 CI, 나머지는 실제 PC에서 손으로) |
| 40 | [M3-10 설정 백업과 복원](2027-01-01-m3-10-backup.md) **(진행 중)** | 파일 하나로 내보내고 다른 컴퓨터에서 골라 복원, 되돌리기, 설정 초기화(BAK-01·03~05·07). 새 크레이트 `rf-backup` | Linux에서 구현(테스트는 세 OS의 CI, 나머지는 실제 PC에서 손으로) |
| 41 | [M3-11 빠른 파일 검색](2027-01-01-m3-11-index.md) **(진행 중)** | 관리자 권한 없이 모든 드라이브의 이름을 모아 두고 전역 단축키의 작은 창에서 치는 대로 찾기(IDX의 1단계, KEY-05). 새 크레이트 `rf-index` | Linux에서 구현(테스트는 세 OS의 CI, 나머지는 실제 PC에서 손으로) |
| 42 | [M3-12 서버 연결](2027-01-01-m3-12-remote.md) | FTP(S), SFTP, WebDAV의 탐색, 전송, 열어서 고치기(REM-01~04·06~08·10·11). 새 크레이트 `rf-remote` | Linux에서 구현(테스트는 세 OS의 CI, 나머지는 실제 PC에서 손으로) |

- M1-04는 M1-01 뒤라면 언제 실행해도 된다. M1-02와 M1-03은 이 순서대로 실행한다.
- M1-01~04는 UI와 무관한 코어라서 M0와 병행할 수 있다. 다만 최소 Rust 버전은 M0의 결정 D2를 따른다(아래 참고).

## 아직 없는 계획

M0 결정 게이트를 통과한 뒤에 작성한다.

- M1 UI 셸: Slint 듀얼 패널, 트리, 탭, 가상화 목록, PICK 모달, 테마, 작업 완료 OS 알림(XFER-14), 트레이·메뉴 막대 진행 표시(XFER-15). 데모 범위는 M1-05가 먼저 구현했고 M1-06이 넓혔다.
- macOS의 메뉴 막대 상주와 로그인 항목(MACX-06): M2.
- M1 Windows 플랫폼 통합: 탐색기 대체의 나머지(Win+E의 방법 B·C, `/select` 받기, 네트워크 아이콘, 탐색기 오른쪽 클릭의 "Raccoon
  Finder에서 열기" WINX-09, 점프 목록·오버레이 WINX-10), 보조 프로세스 격리(VIEW-08), 권한 상승 보조 프로세스(OPS-16, Windows UAC),
  깨끗한 VM에서의 설치 검증(INST-07), 압축 파일 연결(INST-01의 나머지), 서명·공증, winget·Homebrew(INST-09), 업데이트의 stable·beta
  채널(1.0)
- M1-09·M1-10이 일부러 넘긴 나머지: macOS 메뉴 막대의 앱 메뉴(지금은 Slint가 두는 기본 앱 메뉴뿐이라 ⌘Q는 AppKit의 종료로 묻지 않고
  끝난다), 날짜·숫자 현지화(I18N-03, M2), 테마 가져오기·내보내기와 프리셋 6종(THEME-02·05, M3), 네트워크 위치(NAV-16의 일부),
  즐겨찾기 그룹(NAV-05의 일부), EXIF·ID3 등 추가 열(NAV-07의 나머지), 그룹 헤더(NAV-09, P1), 빠른 필터의 와일드카드·정규식(FIND-01,
  M2), 압축(ARC), 하드 링크·속성 바꾸기(OPS-08·09, P1), Linux의 창 사이 끌기와 Wayland에서 주 창에 딸린 작업 창(아래 사실 8), 화면
  배치에 이름 붙여 저장하기.
- M1-10의 리뷰가 다음 계획에 넘긴 것:
  - **다시 시도와 되돌리기의 볼륨 검사(M1-10 Task 1).** (1) 작업과 다시 시도 사이에 작업이 연 폴더가 링크로 바뀌면 그 아래 항목의
    다시 시도는 볼륨을 검사하지 않는다(`rf_jobs::exec::folder_to_check`는 `stat`이 진짜 폴더를 볼 때만 그 폴더를 기준으로 삼는다.
    `stat_target`으로 볼륨을 따로 받으면 닫힌다. 일부러 바꾸는 경우뿐이다). (2) 다시 시도한 이동의 계획은 실행이 거절할 마운트 지점
    뒤의 볼륨까지 걷고 세어(`scan.rs`의 `Survey::walk`에 볼륨 검사가 없다) 합계와 남은 공간 점검에 넣는다. 옮긴 폴더 아래의 마운트
    지점에서도 전부터 그렇다(삭제의 `count_tree`는 고쳤다). (3) 이동의 되돌리기는 `MovedItem`마다 따로 옮겨 놓고 볼륨·신원을 보지
    않는다(`undo_move`, `MovedItem`에 신원이 없다): 이동이 이름을 바꾼 폴더의 자리에 그 뒤 공유 폴더가 마운트되면 통째로 옮겨 온다.
    M1-10보다 오래된 일이다.
  - **분할선과 작업 패널 상한의 한계(M1-10 Task 2).** 위 패널의 줄 세 개를 지키는 셈은 줄 세 개의 높이 K가 분할선의 최소 크기
    `least`(200 px)보다 크다고 본다. 지금의 모양은 모두 맞지만(가장 작은 촘촘하게가 214 px), M3에서 가져올 테마(THEME-05, 줄이 16 px까지)와
    `least`가 창의 10 %가 되는 아주 높은 창(약 2330 px 넘게)에서는 깨진다. M3에서 themes.md에 적거나 `divider-kept`·`panes-need`를
    `least`로 묶는다(app.slint의 주석은 기본 모양만 말한다).
  - **문구(M1-10 Task 3, 메모만).** 처리하지 못한 항목 창의 `Spoken`은 두 언어를 미리 다 만든다(큰 실패 목록에서 일과 메모리가 두 배,
    `report_lines`는 세 번 돈다). `controller::testkit`(`#[doc(hidden)] pub mod`)은 릴리스 빌드에도 들어간다(해로운 것은 없다. `testkit`
    기능으로 막을 수 있다).
- M1-11의 리뷰가 남긴 작은 항목(0.7.0 때 열려 있던 것): Task 2의 m1·m11~m13과 재리뷰의 n1~n8(대부분 앱이 시작하거나 끝나는 짧은
  틈에 요청이나 답이 사라지는 경우. n5는 제거 프로그램의 종료 요청이 버려져 시간 초과로 끝나는 경우), Task 4의 N3(`SHCNF_FLUSH`를
  그대로 쓴다), N4, M3(Windows 레지스트리 테스트의 뒷정리). N1(설정을 읽지 못하면 등록을 지운다)은 그 뒤에 고쳤다. 자세한 것은
  [M1-11 계획](2026-12-10-m1-11-demo-7.md)의 진행 상황과 각 리뷰 파일에 있다.
- M0 결정 D1이 Qt 6이면 Qt 스파이크 계획을 먼저 쓴다.

## 계획 작성 중 확인된 사실

M0 결정에 영향을 주는 사항이다.

1. **최소 Rust 버전.** 2026-10-22 기준 Slint 1.18.1은 Rust 1.92, OpenDAL 0.59는 1.91을 요구한다. 워크스페이스 `rust-version`을 1.85로 두면 `cargo add`가 오래된 버전을 고른다. 예를 들어 드래그 앤 드롭이 없는 1.17 이전의 Slint가 선택된다. M0 과제 22에서 D2로 확정하고, M1 계획의 버전 관련 기대 출력은 D2 기준으로 읽는다.
2. **Slint의 OS 드래그.** Slint 1.18.1의 winit 백엔드는 OS로 파일을 끌어내는 기능을 구현하지 않았다. M0 게이트 3은 OS 계층(OLE, NSDragging)에서 직접 구현해 검증한다(PRD R1).
3. **OpenDAL SFTP.** OpenDAL의 SFTP는 Unix 전용 크레이트에 의존해서 Windows에서 빌드되지 않는다. FTP 설정에는 능동/수동 모드와 파일명 인코딩 옵션이 없다. 그래서 SFTP·FTP는 직접 구현(russh-sftp 등)할 가능성이 높고, M0 과제 17에서 확인한다(PRD R9).
4. **Slint의 앱 안 드래그(M1-05 Task 9에서 확인).** Slint 1.18.1의 `DragArea`/`DropArea`로 패널·탭·트리 사이 끌어 놓기를 만들 수 있다. `data-transfer`는 `.slint`에서 열어 볼 수 없고 Rust에서 `slint::DataTransfer`로 만들고 읽는다. 앱 안에서만 쓰는 값(`set_user_data`)만 담으면 OS 드래그를 거치지 않는 창 안 드래그가 되고, 커서는 Slint가 동작에 맞게(이동 기본 화살표, 복사 +, 거부 금지 표시) 바꾼다. 다음은 지원하지 않거나 다르게 동작해 데모가 범위를 줄이거나 우회했다. (1) 끌기 시작을 알리는 콜백이 없다(`dragging` 속성과 `drag-finished`뿐). 그래서 행을 누를 때 옮길 항목을 정해 두고 그 id를 페이로드에 담는다. (2) 보조키 규칙은 Slint가 정한다: 없음은 허용한 첫 동작(이동), Ctrl은 복사, Shift는 이동, Ctrl+Shift는 링크(허용하지 않으면 이동). `DropEvent`에 보조키가 없어 앱이 바꿀 수 없다. macOS의 winit 백엔드는 Cmd를 `control`로 바꿔 주므로 Cmd+끌기가 복사이고 Option은 아무 효과가 없다. PRD DND-03의 Finder 규칙(Option=복사, Cmd=이동)과 다르며 Windows의 Alt(바로가기)도 없다. 끄는 도중 보조키를 누르면 `can-drop`이 다시 불린다. (3) 겹친 `DropArea` 중 안쪽이 거부하면 이벤트가 바깥으로 넘어가 바깥이 받는다(i-slint-core의 이벤트 전달 코드). 그래서 목록 전체를 하나의 `DropArea`로 두고 포인터 위치로 행을 계산한다(폴더 행이 거부해도 패널 폴더로 떨어지지 않게). (4) 머무르면 열기(스프링 로드)·가장자리 자동 스크롤(DND-08)은 내장되지 않았다. (5) 끄는 그림(`drag-image`)은 이미지만 받는다. 커서 옆 표시(DND-03)는 각 `DropArea`가 받는 포인터 위치를 창 좌표로 옮겨 창 위 겹침 요소로 그리면 만들 수 있지만, 데모는 단순하게 놓을 목록 아래쪽에 "항목 N개 이동 → 폴더" 문구를 띄우기로 했다(Slint의 한계가 아니라 데모의 선택). 탭과 트리 위에서는 accent 테두리와 커서 모양만 바뀐다. (6) 테스트 백엔드에서 포인터 이벤트로 끌어 놓기를 흉내 낼 수 있다. 입력기 조합(preedit)은 공개 API로 보낼 수 없어 `i-slint-core`의 내부 이벤트로 보낸다.
5. **Slint·winit과 OS 끌어 놓기(M1-07에서 확인).** 4의 (2)를 고치고 다음을 더한다.
   - **놓을 때의 동작은 앱이 정한다.** `drop-check`가 돌려주는 `DragAction`이 놓기의 동작이 되고, 커서 모양도 그 답을 따른다. 앱은 Slint의 보조키 규칙 대신 winit의 `ModifiersChanged`로 OS별 규칙(macOS ⌥ 복사, ⌘ 이동)을 쓴다.
   - **winit은 포커스를 잃으면 보조키를 비운다.** 다른 앱이 끄는 동안 창에는 포커스가 없으므로, 그 끌기에는 OS가 끌기와 함께 알리는 보조키를 쓴다.
   - **macOS의 받는 곳.** winit 0.30은 창 대리자(window delegate)가 창 단위로 끌기를 받고 놓인 파일만 알린다(위치·보조키 없음). 앱은 창 내용 위에 끌기만 받는 투명한 하위 뷰를 얹는다. 이 뷰가 실제 Mac에서 끌기를 받는지는 아직 확인하지 못했다(keyboard.md "끌어 놓기"의 18번).
   - **Windows의 받는 곳.** winit이 등록한 드롭 대상을 `RevokeDragDrop` 뒤 `RegisterDragDrop`으로 앱의 것으로 바꾼다. winit의 `FileDropHandler`는 `QueryInterface`가 `unimplemented!()`라서 감싸 쓸 수 없다.
   - **Windows의 모달 루프.** `SHDoDragDrop`(끌어내기)과 `TrackPopupMenuEx`(셸 메뉴)가 도는 동안 winit은 이벤트를 모아 두기만 해서 창이 다시 그려지지 않는다(winit 0.30 소스로 확인. 실제 PC에서는 keyboard.md "끌어 놓기"의 31번으로 확인).
   - **Slint의 끌기를 놓기 없이 끝내기.** `PointerExited`를 보내면 끌기가 `drag-finished`의 `none`으로 끝나고 놓이지 않는다. 창 밖으로 나간 끌기를 OS의 끌기로 넘길 때 쓴다.
6. **썸네일, 제스처, 설치 도구(M1-08에서 확인).**
   - **macOS QuickLook의 스레드.** `QLThumbnailGenerator`는 주 스레드가 필요 없다. 헤더와 `objc2-quick-look-thumbnailing`의 바인딩 어디에도 `QLThumbnailGenerator`·`QLThumbnailGenerationRequest`·`QLThumbnailRepresentation`에 주 스레드 표시(`MainThreadMarker`)가 없고, 생성기는 완료 핸들러를 자기 큐에서 부른다. 그래서 작업 스레드에서 `generateBestRepresentationForRequest:completionHandler:`를 부르고 채널로 답을 기다리면 된다(30초까지). 실제 Mac에서 번들 밖의 테스트 바이너리로 도는지는 아직 확인하지 못했다(keyboard.md "썸네일 공급자" 2번).
   - **Windows `IShellItemImageFactory`의 "썸네일 없음" 코드.** 셸이 "이 파일은 썸네일을 줄 수 없다"고 답하는 코드는 `E_FAIL`, `0x8004B200`(`WTS_E_FAILEDEXTRACTION`), `WINCODEC_ERR_COMPONENTNOTFOUND`, `WINCODEC_ERR_UNSUPPORTEDPIXELFORMAT`, `WINCODEC_ERR_UNKNOWNIMAGEFORMAT`, `WINCODEC_ERR_BADHEADER`, `WINCODEC_ERR_BADIMAGE`뿐이다. 이것만 `None`(종류별 아이콘으로 남음)이고 나머지는 모두 `Failed`(다시 시도)다. 파일 내용에서 오는 코드는 파일이 바뀔 때까지 같고(캐시 키에 수정 시각과 크기가 있다), 전송·상태에서 오는 코드(`WTS_E_NOSTORAGEPROVIDERTHUMBNAILHANDLER`, `WTS_E_EXTRACTIONTIMEDOUT`, `WINCODEC_ERR_STREAMREAD`, 공유 위반 등)는 다시 시도해야 하기 때문이다. 셸이 돌려주는 비트맵은 미리 곱한 알파이고 요청보다 클 수 있어(`SIIGBF_BIGGERSIZEOK`) 앱이 줄인다. COM은 STA여야 하므로 작업 스레드는 MTA가 아닌 평범한 스레드여야 한다.
   - **Inno Setup의 AUMID.** `[Icons]` 항목의 `AppUserModelID:` 매개변수가 시작 메뉴 바로 가기에 AUMID를 적는다. 앱의 `identity::AUMID`와 같은 값(`io.github.doguri25.RacoonFinder`)을 쓰면 설치형 앱의 알림이 "Racoon Finder"라는 이름과 아이콘으로 뜬다. 압축만 푼 포터블은 바로 가기가 없어 AUMID가 없고, 알림은 "Windows PowerShell"로 뜬다. 시작 메뉴 바로 가기가 없으면 AUMID를 단 알림이 뜨지 않을 수 있다.
   - **winit의 제스처.** winit 0.30.13의 `PanGesture`는 iOS에서만 온다(문서: "Only available on iOS"). 데스크톱에서는 트랙패드 두 손가락 스와이프로 뒤로·앞으로를 할 수 없다. macOS는 두 손가락 가로 스크롤을 `MouseWheel`로 주고 세 손가락 스와이프(`swipeWithEvent:`)는 내놓지 않으며, Windows 정밀 터치패드의 스와이프는 가로 휠로 온다. `PinchGesture`는 macOS에서 온다. 마우스 4·5번 버튼은 `MouseButton::Back`·`Forward`로 온다(Windows XBUTTON1·2, macOS 다른 버튼 3·4, X11 8·9).
   - **Inno Setup 설치와 `ISCC` 찾기.** 스크립트는 Inno Setup 6.3 이상이 필요하다(6.3이 `x64compatible`과 공식 한국어 번역 `Languages\Korean.isl`을 더했다). 러너(windows-latest) 이미지의 chocolatey 기록(6.7.1)에는 컴파일러(`ISCC.exe`)가 디스크에 없었고 6.4.3 패키지도 없다. 그래서 CI는 이미 설치된 6.3 이상 6.x의 `ISCC.exe`를 찾고(`PATH`, 프로그램 폴더, chocolatey 폴더), 없으면 `choco install innosetup --version=6.7.1 --force`로 다시 설치한 뒤 다시 찾는다(7.x는 거절).
7. **문구, 휴지통, 고대비, 창 자리(M1-09에서 확인).**
   - **Fluent와 Slint 전역 `Tr`.** 문구의 원본은 `crates/rf-ui/i18n/{ko,en}/<영역>.ftl`(Project Fluent, `fluent-bundle`)이고 `include_str!`로 빌드에 들어간다. 키는 `영역-뜻`, 수와 이름은 Fluent 인자, 영어의 단·복수는 선택자, OS마다 다른 이름(Recycle Bin/Trash, Exit/Quit)은 모든 메시지에 주는 `$os` 인자로 고른다. 화면(`.slint`)의 문구는 Slint 전역 `Tr`(`ui/tr.slint`)의 값 없는 `in property <string>`이고 속성 하나가 `ui.ftl`의 키 하나다. build.rs가 `tr.slint`를 엄격히 읽어 속성마다 setter 표를 만들므로 채우기에서 빠지는 속성이 없다. **Slint의 전역은 창 인스턴스마다 따로다**(트레이 아이콘의 `SystemTrayIcon`도 자기 전역을 가진다). 그래서 창을 만드는 곳은 `ui_bridge`의 네 maker(`new_main_window`, `new_notice_window`, `new_job_window`, `new_job_tray`)뿐이고, 만들 때 모든 속성을 채우며, 다른 곳에서 창을 만들지 않는다는 것을 테스트가 지킨다. 인자가 있는 화면 문구는 **방법 (a)**로 통일했다: Rust가 완성한 문자열을 모델 필드나 속성으로 준다(`screen.ftl`). Slint 1.18.1에 `string.replace-all`은 있지만 틀 문자열로는 복수형도 한국어 조사도 고를 수 없다. 언어는 시작할 때 창을 띄우기 전에 한 번 정한다(재시작 없이 바꾸기는 P1). 테스트는 늘 한국어로 돌고, 영어는 `Localizer` 인스턴스와 `ui_bridge::speak_in`으로 시험한다.
   - **휴지통 열거의 OS별 한계.** 휴지통은 변경 알림이 없어 감시할 수 없고, Linux·macOS는 비운 이름을 곧바로 다시 쓰므로 자리(이름)가 신원이 아니다. 그래서 목록이 읽은 항목의 **신원 도장**(`TrashStamp`: 볼륨·파일 ID, Unix의 ctime, 크기, 기록 파일의 해시)이 지금도 맞을 때만 복원·영구 삭제하고 아니면 `TrashItemChanged`로 거절한다. ext4는 커널 6.13 이전에 지운 뒤 같은 inode를 다시 주고 ctime이 거칠어 크기를 도장에 넣었다. 휴지통으로 보낸 작업의 되돌리기 기록도 같은 도장을 선택 필드로 가진다(전의 기록은 그대로 읽힌다). 비우기는 모든 OS에서 확인 창이 센 목록을 항목마다 지우는 것이다. 휴지통을 통째로 비우는 길(`SHEmptyRecycleBinW` 같은 OS 호출, 그때 휴지통에 든 것을 모두 지우는 작업)은 질문 뒤에 들어온 항목까지 지우므로 앱에 두지 않았다(0.5.0 전에 지웠다. 어느 판의 작업 기록에도 없다). **Windows:** 고정 드라이브마다 `X:\$Recycle.Bin\<사용자 SID>`의 `$I…`(원래 경로·삭제 시각·크기, v1은 정확히 544바이트, v2는 길이가 맞아야 한다)와 짝 `$R…`을 읽고, 영구 삭제는 항목마다 `$R`과 `$I`를 지운다. 셸에 따로 알리지 않아 탐색기의 휴지통 아이콘이 따라오는지는 손으로 확인한다. **macOS:** `~/.Trash`와 `/Volumes/*/.Trashes/<uid>`를 읽는다. 원래 위치는 Finder가 공개하지 않아 알 수 없고("되돌려 놓기"의 기록은 비공개), 삭제 시각은 항목의 ctime으로 대신하며, `~/.Trash` 목록은 전체 디스크 접근(TCC) 권한이 있어야 읽힌다. 지우기는 `NSFileManager`. APFS는 UTF-8이 아닌 이름을 거절한다(EILSEQ). **Linux:** freedesktop 규격의 홈 휴지통(`$XDG_DATA_HOME/Trash`)만 쓰고 볼륨의 `.Trash-<uid>`는 읽지 않는다. `.trashinfo`의 `Path=`는 퍼센트 인코딩이고 상대 경로는 그 휴지통이 있는 곳에 대해 읽는다. 임시 폴더(`/tmp`, `/var/tmp`, `TMPDIR`) 안의 항목은 휴지통이 없는 곳으로 본다(테스트가 실제 홈 휴지통을 채우지 않게).
   - **OS의 고대비 읽기.** Windows는 `SystemParametersInfoW(SPI_GETHIGHCONTRAST)`의 `HCF_HIGHCONTRASTON`, macOS는 `NSWorkspace.accessibilityDisplayShouldIncreaseContrast`, Linux는 `GTK_THEME`가 고대비 테마를 가리킬 때뿐이다(GNOME의 고대비 스위치는 dconf라 D-Bus나 파일을 읽어야 해서 보지 않는다). Windows·macOS는 고대비만 켜고 끌 때 창에 알리지 않을 때가 있어 창이 앞으로 올 때 다시 읽는다. 시스템 설정 따르기에서는 Slint의 `Palette.color-scheme`을 `unknown`으로 두어야 OS의 밝게·어둡게를 계속 받는데, Windows는 대비 테마에서 밝게라고 알려 Slint의 스크롤바가 밝게 그려질 수 있다. `Palette.color-scheme`은 Slint fluent 스타일의 전역일 뿐 winit·muda에 닿지 않으므로(앱은 winit의 `set_theme`도 부르지 않는다), Windows·macOS의 OS 메뉴는 앱이 고른 테마와 상관없이 OS의 모양(밝게·어둡게, 대비 테마)으로 그려진다. Linux의 Slint 메뉴는 앱의 테마를 따른다.
   - **Slint의 메뉴.** `ContextMenuArea`의 메뉴(이 앱의 보기·선택·오른쪽 클릭 메뉴)는 Windows·macOS에서 winit 백엔드가 muda로 OS 메뉴를 띄우고(i-slint-backend-winit 1.18.1의 `show_native_popup_menu`), Linux에서는 Slint가 fluent 스타일로 창 안에 그린다. 그 강조색(`FluentPalette`)은 컴파일 때 정해져 앱이 바꿀 수 없다.
   - **창 자리 복원의 플랫폼 차이.** winit의 `resumed`에서 화면 목록에 맞춰 순수 함수 `placement`가 자리를 정한다(winit은 화면 전체만 알려 주므로 테두리 16×40과 작업 표시줄 48 논리 픽셀을 어림한다). Slint는 처음 보일 때 창을 선호 크기로 다시 맞추고 winit은 크기를 요청받은 창의 최대화를 풀므로, 크기는 창을 보이기 전에 `set_size`로 주고 그다음 최대화한다. **X11**의 창 관리자는 보이기 전의 최대화를 받지 않아 처음 보인 뒤 한 번 더 최대화하고, 그 사이 오는 "최대화 아님" 알림은 설정을 지우지 않는다. **Windows**는 최소화한 창을 (-32000, -32000)에 두므로 최소화·최대화 동안의 자리는 저장하지 않는다. 위치와 크기는 `Moved`·`Resized` 알림에서 기억해 두고 저장할 때 묻지 않는다(X11의 `outer_position`은 왕복이다). **Wayland**는 앱에 창의 위치를 알려 주지도 정하게 하지도 않고 주 화면도 없어, 크기와 최대화만 쓰고 크기는 winit이 처음 알려 주는 화면에 맞춘다.
   - **스모크 테스트는 글자로 잰 크기를 고정 수와 견주지 않는다.** 러너마다 글꼴이 달라(이 기계의 WenQuanYi와 Ubuntu·macOS 러너의 글꼴은 같은 줄을 830 px과 804 px로 잰다) 고정 수에 맞춘 단언이 CI에서 깨졌다. 테스트는 잰 너비로 규칙을 단언하고, 넘침 같은 경우는 아주 짧거나 긴 내용으로 반드시 일어나게 만든다. 테스트 백엔드의 글자는 실제 글꼴보다 좁으므로 들어가는지는 Xvfb 스크린샷이 본다.
   - **그 밖에.** Slint는 경로(`Path`)의 선 굵기를 viewbox와 상관없이 논리 px로 그려, 큰 아이콘은 선 굵기를 크기에 맞춰 키워야 한다. rustix 1.1.6의 `llistxattr`·`lgetxattr`는 길이 0인 버퍼에 크기를 돌려주지 않으므로 `*_query`를 쓴다. `RUST_BACKTRACE=1`에서 한 프로세스의 첫 백트레이스는 테스트 바이너리의 디버그 정보를 디스크에서 읽어(찬 캐시에서 10초 넘게) 일부러 패닉하고 시간 한도를 기다리는 테스트는 `resume_unwind`로 풀어야 한다.
8. **딸린 창, 앱이 그리는 메뉴, 창 여러 개(M1-10에서 확인).** 7의 "언어는 … 한 번 정한다"와 "Slint의 메뉴"는 M1-10에서 바뀌었다:
   언어는 고르면 모든 창에 바로 반영되고, 메뉴는 앱이 그린다(아래).
   - **딸린 작업 창.** winit 0.30에는 이미 만든 창을 다른 창에 딸리게 하는 호출이 없어 `rf_platform::window::set_owner_then`이 OS마다
     한다. **Windows**는 `SetWindowLongPtrW(GWLP_HWNDPARENT)`로 소유 창을 만든다. 이 호출은 작업 표시줄 단추를 그대로 두는데 winit이
     모든 창에 `WS_EX_APPWINDOW`를 주므로, 별도 창이 뜰 때마다 winit의 `set_skip_taskbar`로 뺀다. **macOS**는 `addChildWindow:ordered:`
     (`NSWindowAbove`)다. AppKit은 `orderOut:`(숨기기)에서 자식 창을 떼므로 보일 때마다 다시 붙인다. **X11**은 첫 map 뒤에
     `WM_TRANSIENT_FOR`를 쓴다(winit이 창을 만들어 보인 다음에야 앱이 받는다. Mutter, KWin, xfwm4, Openbox는 바뀐 힌트를 다시 읽는다).
     연결을 만들 때 X 인증 파일을 읽고 서버의 답이 늦을 수 있어, x11rb(winit이 이미 잠금 파일에 둔 순수 Rust 크레이트) 연결 하나를 가진
     작업 스레드 하나가 쓰고, 끊기면 곧바로 한 번 다시 연결한다. UI 스레드는 답을 기다리지 않는다. **Wayland**는 길이 없어
     `Unsupported`이고 별도 창은 따로 선 창으로 남는다. OS는 새 창에 키보드를 주므로, 답이 오면 앱이 키보드를 주 창에 돌려주고, 1초
     안에 별도 창이 키보드를 받으면 한 번 더 돌려준다(그 이벤트 묶음을 다 처리한 뒤에. 그사이 사용자가 별도 창 안을 눌렀으면 하지
     않는다. 제목 표시줄과 테두리의 누르기는 앱에 오지 않는다). 자리와 크기는 `[job_window]`에 남고, 최소 크기는 520×460이다.
   - **앱이 그리는 메뉴.** Slint 1.18.1의 `ContextMenuArea`는 Windows·macOS에서 muda로 OS 메뉴를 띄워 앱의 테마와 글자 크기를 따르지
     않고(이름의 `&`는 두 번 써야 한다), Linux에서는 fluent 팝업이라 강조색이 컴파일 때 정해지고 스크롤되지 않는다. `MenuItem`에는 글자
     크기도 화면 읽기용 설명도 없고, 팝업은 창의 `default-font-size`를 물려받지 않는다. 그래서 모든 메뉴를 `ui/menu.slint`의 `AppMenu`
     (창 전체를 덮는 `PopupWindow`, `close-policy: no-auto-close`. 모델은 `state::menu`)로 그린다. Slint에 메뉴와 메뉴 항목의 화면 읽기
     역할이 없어 `list`·`list-item`을 쓴다. 다른 창이 앞으로 오면 메뉴는 1 ms 타이머로 다음 차례에 닫는다(`focus-lost` 안에서 닫으면
     포커스를 바꾸는데, 그 포커스 변경이 아직 진행 중이다). 팝업을 닫은 누르기의 떼기는 주 창의 항목에 닿으므로, 열 머리의 클릭
     (정렬)과 탭의 가운데 클릭(닫기)은 그 위에서 내려간 누르기의 떼기일 때만 일한다. 메뉴가 떠 있는 동안에는 winit 훅이 창에서 아무 곳도 찾지 못한다(`drops-blocked`).
   - **창이 나누는 것.** 앱에 하나: 작업 엔진(`Jobs`)과 그 저널, 설정과 그 저장기·저장 원장·저장 타이머(`controller::Shared`), 썸네일
     디스크 캐시, 알림, 트레이, 인스턴스 잠금, 끝낼 때의 작업 스레드, 작업 패널의 별도 창. 창마다 하나: `MainWindow`, `AppState`,
     `Controller`, 메뉴, 폴더 목록과 감시, 정렬·거르기·미리 보기, 썸네일 작업자, 클립보드 작업자, 드롭 대상, 포인터 상태. `windows`
     모듈은 UI 스레드의 창 목록(thread-local)이다: 창의 콜백은 `with(id)`로 제 컨트롤러를 찾고, 밖에서 온 일은 `with_active`나 모든
     창으로 간다. 다른 스레드는 `ui_bridge::post(id)`로 그 창에 보낸다.
   - **설정 버전 3.** 창마다 따로인 부분은 `[[windows]]`에 창 하나에 표 하나씩 남고, 마지막으로 앞에 있던 창은 `active_window`에 남는다.
     버전 2(0.5.0)의 창 키는 목록의 첫 표로 옮긴다. 0.5.0은 버전 3 파일을 거절하지 않고 너그럽게 읽는다: 모르는 `[[windows]]`와
     `active_window`는 `extra`에 들어가 버전 3과 함께 그대로 다시 쓰이고, 그 옆에 0.5.0이 자기 창의 키를 쓴다. 창 하나가 기본값으로
     뜨고 함께 쓰는 설정은 그대로다. 내려가는 길은 따로 두지 않았다.
   - **창 사이 끌기.** 행을 끄는 창은 OS의 끌기를 시작하기 전에 `state::Flight { window, id, request }`(끌기 번호, 누른 항목과 그 폴더)를
     `windows`의 기록에 두고(`take_off`), OS가 끝을 알리면 지운다(`landed`). 기록은 `Rc<Flight>`로 나눠 읽어 지나가는 창이 복사하지
     않는다. 끌기 번호는 프로세스에 하나인 `pane::next_generation()`에서 온다. 받는 창은 기록만 읽고 끌어 온 창을 부르지 않는다
     (Windows에서는 그 창이 `SHDoDragDrop`의 루프 안에 있다). **Linux**: Slint의 `DragArea`는 창 하나 안에서만 끌고, Linux에서는 OS의
     끌기로 이어지지 않는다(`rf_platform::dnd::DRAGS_OUT`가 거짓). X11에서는 끄는 동안 시작한 창이 마우스를 잡고 있고, Wayland는 창의 화면
     위치를 알려 주지 않는다. 그래서 Linux에는 창 사이 끌기를 두지 않았다.
9. **열기 요청, 런처, 탐색기 대체, 업데이트(M1-11에서 확인).**
   - **열기 요청의 전송(`rf-ipc`).** Windows는 사용자 세션마다 하나인 Named Pipe `\\.\pipe\RacoonFinder-open-<세션>`이다. 서버는
     인스턴스 하나만(`FILE_FLAG_FIRST_PIPE_INSTANCE`, 상한 1) `PIPE_REJECT_REMOTE_CLIENTS`와 그 사용자만 허용하는 보호된 DACL
     (`O:<SID>D:P(A;;GA;;;<SID>)`)로 만들고, 그 인스턴스를 `ConnectNamedPipe`·`DisconnectNamedPipe`로 되풀이해 쓴다(클라이언트마다
     만들면 그 틈에 온 클라이언트가 "앱 없음"을 본다). 클라이언트는 쓰기 전에 파이프의 소유자와 서버 프로세스의 사용자가 자기인지
     본다. 그래서 관리자 권한 앱에는 보통 권한의 런처와 두 번째 실행이 닿지 않는다. Unix는 데이터 폴더의 `open.sock`이다: 0700 폴더
     안에서 바인드하고 0600으로 만든 뒤 하드 링크로 제자리에 놓는다(무엇이 있으면 실패하고 바꾸지 않는다). 연결은 논블로킹이고
     읽기·쓰기마다 `poll`로 남은 시간만 기다린다. 소켓에 시간 제한은 두지 않는다: macOS는 상대가 닫은 소켓의 시간 제한을 `EINVAL`로
     거절한다.
   - **런처 `rf-open`.** 런처 전용 프로필(`opt-level = "z"`, LTO, `panic = "abort"`, strip)로 x64 360,448 B, ARM64 349,184 B다. CI는
     1,048,576 B 이상이면 실패한다(WINX-03). 앱이 열지 못하는 길은 모두 탐색기가 한 번 여는 것으로 끝난다: `HKLM\Software\Classes\Folder`
     클래스 키로 `ShellExecuteExW`를 불러 HKCU의 재정의를 건너뛰고, 그래도 셸이 런처로 돌려보내면 환경의 `RF_OPEN_FALLBACK=1`을 보고
     곧바로 `explorer.exe "<경로>"`로 간다.
   - **등록 표.** `HKCU\Software\Classes` 아래 `Directory`·`Drive`의 `shell\open`·`shell\explore`, 내 PC(`CLSID\{20D04FE0-…}`)와
     휴지통(`CLSID\{645FF040-…}`)의 `shell\open`, Win+E도일 때만 `CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow`의
     `command`에 런처 명령을 (기본) 값으로, 같은 키에 `DelegateExecute`를 빈 값으로 쓴다. `Folder` 클래스와 HKLM은 건드리지 않고, 쓴
     뒤 `SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_FLUSH)`로 알린다. 모든 쓰기는 원장 그룹 `winx`를 거쳐 끄기와 `--cleanup`이 켜기 전의
     값으로 되돌린다. 설치 프로그램은 `UsePreviousTasks=no`라서 덮어 설치(와 업데이트)가 탐색기 대체를 다시 켜지 않고, 제거
     프로그램은 이 일곱 키 가운데 하나라도 이 설치의 `rf-open.exe`를 부르면 아무것도 지우지 않고 멈춘다.
   - **업데이트.** `rf-update`가 `api.github.com`의 릴리스 목록을 읽고, 새 버전의 `update.json`과 `update.json.sig`를 받아 ed25519로
     검증한다(서명은 `update.json`의 바이트 그대로에 대한 64바이트 원시 서명, 공개 키는 `installer/update/update-key.pub.pem`, 앱에는
     32바이트로 들어간다). 맞지 않는 서명, 태그와 다른 목록의 버전, 지금보다 높지 않은 버전, 크기나 SHA-256이 다른 파일은 언제나
     거절한다. HTTPS는 OS에 딸린 `curl`을 절대 경로로, 셸 없이 부른다(`-q`, `--proto =https --proto-redir =https`, 넘어가기 5번까지,
     User-Agent `RacoonFinder/<버전>`만, 프록시는 환경 변수만). 바꾸는 길은 셋이다: Windows는 설치 프로그램을
     `/SILENT /SUPPRESSMSGBOXES /NORESTART /RFRESTART=1`로 돌리고, 설치 프로그램은 뮤텍스 `io.github.doguri25.RacoonFinder.running`이
     풀리기를 30초까지 기다린 뒤 바꾸고 앱을 다시 띄운다. macOS는 DMG를 읽기 전용으로 붙여 번들 ID와 버전을 확인하고 `ditto`로
     `.Racoon Finder.app.new`에 복사한 뒤, 앱이 끝나면 `/bin/sh` 도우미가 바꾸고 연다. Linux는 tar.gz를 풀고, 앱이 끝나면 도우미가 새
     `install.sh`를 돌려 앱을 다시 띄운다. 서명 키(`RF_UPDATE_SIGNING_KEY`)가 없는 릴리스 작업은 목록과 서명을 올리지 않으므로 그
     릴리스는 알리기만 된다.

## 실행 방법

각 계획은 Claude Code에서 `superpowers:subagent-driven-development`(과제마다 새 에이전트가 구현하고 리뷰어가 검토) 또는 `superpowers:executing-plans`(한 세션에서 순서대로 구현)로 실행한다. 단계는 체크박스(`- [ ]`)로 진행 상황을 남긴다.
