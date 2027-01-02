# 창의 말 (I18N-01): Slint 전역 `Tr`(ui/tr.slint)의 속성 하나가 이 파일의 키 하나다
# (`Tr.command-new-folder` ↔ `command-new-folder`). 창이 만들어질 때 Rust가 채운다
# (`ui_bridge::speak`). 여기의 말은 `$os` 말고는 인자를 받지 않는다. 이름이나 수가 들어가는
# 말은 Rust가 만들어 창에 준다(screen.ftl).

## 도구 모음

toolbar-back = 뒤로
toolbar-forward = 앞으로
toolbar-up = 위로
# 뒤로·앞으로의 도움말에 그 키와 함께 붙는다.
toolbar-visits = 방문 기록
toolbar-delete = 삭제
# 파일을 다른 형식으로 바꾸는 버튼 (CONV). 파일을 끌어 놓거나, 파일을 선택하고 누른다. ‘이름 바꾸기’와 헷갈리지 않게 ‘파일’을 붙인다.
toolbar-convert = 파일 바꾸기
toolbar-convert-note = 파일을 끌어 놓거나, 선택하고 누르세요
toolbar-select = 선택
toolbar-view = 보기
toolbar-filter = 이 폴더에서 거르기
filter-menu-name = 거르는 방식
filter-wildcards = 와일드카드 (*, ?)
filter-text = 글자 그대로
filter-regex = 정규식
filter-worn = 라벨·태그로 거르기
filter-worn-any = 라벨이나 태그가 있는 것 모두
# 찾기 창을 연다 (FIND-02): 거르기 칸의 메뉴, 폴더의 메뉴.
command-search = 하위 폴더에서 찾기…

## 명령: 도구 모음과 항목·폴더의 메뉴

command-new-folder = 새 폴더
command-copy-to = 복사…
command-move-to = 이동…
command-rename = 이름 바꾸기
# 여러 항목일 때의 말.
command-rename-many = 이름 한꺼번에 바꾸기…
command-compose-names = 풀어진 이름 합치기…
command-compare = 두 폴더 비교…
command-dups = 중복 파일 찾기…
command-usage = 디스크 사용량 보기
command-undo = 되돌리기
# 마지막으로 한 일이 라벨이나 태그를 바꾼 것일 때의 말.
command-undo-label = 라벨 되돌리기
command-undo-tags = 태그 되돌리기
command-redo = 다시 실행
command-cut = 잘라내기
command-copy = 복사
command-paste = 붙여넣기
# macOS의 붙여넣기로 옮기기(⌥⌘V). 다른 시스템에는 없다.
command-paste-move = 여기로 이동
command-copy-path = 경로 복사
command-create-link = 링크 만들기
command-share = 공유…
command-new-file = 새 파일
command-new-text-file = 빈 텍스트 파일
command-open = 열기
command-run-as-admin = 관리자 권한으로 실행
command-open-with = 연결 프로그램으로 열기…
# 압축 파일이기도 한 문서나 앱 파일(docx, jar), 그리고 폴더처럼 열리는 압축 파일.
command-open-as-archive = 압축 파일로 열기
command-open-in-app = 기본 프로그램으로 열기
# 압축 파일의 메뉴 (ARC-05): 맨 위에 하나만 들었으면 그대로, 여럿이면 새 폴더에 푼다.
command-unpack = 알아서 풀기
# 나머지 방법의 하위 메뉴와, 압축 파일 안일 때 툴바의 단추.
command-unpack-ways = 압축 풀기
command-unpack-here = 여기에 풀기
command-unpack-to = 위치를 골라 풀기…
# 압축 파일 안에서 고른 항목을 그 압축 파일이 있는 폴더에.
command-unpack-beside = 압축 파일 옆에 풀기
# 압축 파일을 만드는 창을 연다 (ARC-03). 묻지 않고 만드는 항목은 pack.ftl의 pack-into.
command-pack = 압축하기…
# 파일을 다른 형식으로 바꾼다 (CONV): 하위 메뉴의 제목과 그 항목.
command-convert = 바꾸기
convert-one-pdf = PDF 하나로
convert-pages-jpg = 쪽마다 JPG
convert-pages-png = 쪽마다 PNG
convert-pick = 쪽 뽑기…
convert-merge = PDF 하나로 합치기
convert-lock = 암호 걸기…
convert-unlock = 암호 풀기
convert-text = 글자만 (TXT)
convert-csv = 엑셀용 CSV
convert-sound = 소리만 MP3
convert-gif = GIF (처음 15초)
convert-smaller = 용량 줄이기
convert-smaller-well = 보기 좋게
convert-at-most-1 = 1 MB 이하
convert-at-most-2 = 2 MB 이하
convert-at-most-5 = 5 MB 이하
convert-at-most-10 = 10 MB 이하
# 하위 메뉴: 그림의 긴 변을 몇 픽셀로 줄일지 고른다.
convert-sides = 긴 변 줄이기
convert-no-program = FFmpeg을 설치하면 바꿀 수 있습니다
command-quick-look = 빠른 보기
command-show-photos = 사진 뷰어로 보기
command-show-text = 텍스트 뷰어로 보기
command-show-pdf = PDF 뷰어로 보기
command-open-terminal = 터미널에서 열기
# 여러 폴더의 항목을 모은 목록에서: 항목이 든 폴더를 새 탭에 연다.
command-open-location = 파일 위치 열기
# 시스템의 파일 관리자(WINX-08). 앱이 탐색기를 대신할 때도 그것이 열린다.
command-system-files = { $os ->
        [macos] Finder에서 열기
       *[other] 탐색기로 열기
    }
command-add-favorite = 즐겨찾기에 추가
# 모음(FIND-07): 여러 폴더의 항목을 옮기지 않고 한 목록에 모은 것. 메뉴에서 모음을 고른다.
command-collect = 모음에 담기
command-new-collection = 새 모음…
# 항목에 색 라벨과 태그를 붙이는 하위 메뉴와 그 항목 (META).
command-stickers = 라벨과 태그
command-label-off = 라벨 떼기
command-tags = 태그 달기…
command-label-names = 라벨 이름 바꾸기…
# 모음의 메뉴에서: 목록에서만 뺀다. 원본은 그대로 있다.
command-take-out = 모음에서 빼기
# 태그의 목록에서 Delete. 라벨의 목록에서는 command-label-off.
command-tag-off = 태그 떼기
command-take-out-missing = 없는 항목 모두 빼기
command-trash-originals = 원본을 휴지통으로 보내기
command-trash = 휴지통으로 보내기
command-delete-permanently = 영구 삭제
# 앱의 속성 창.
command-properties = 속성
# 시스템의 속성 창(Windows 속성, macOS Finder의 정보 가져오기).
command-system-properties = OS 속성 창 열기
# Windows의 메뉴(Shift+F10).
command-more-options = 더 많은 옵션 표시
command-restore = 복원
command-restore-to = 위치를 골라 꺼내기…
command-eject = 꺼내기
command-delete-from-trash = 영구 삭제…
command-empty-trash = 휴지통 비우기…
command-restore-all = 모두 복원
command-refresh = 새로 고침
# 도구 모음을 숨겼을 때 폴더의 메뉴에 나온다.
command-show-toolbar = 툴바 보이기
# 화면 낭독기가 듣는 메뉴의 이름: 항목의 메뉴와 목록의 빈 곳(폴더)의 메뉴.
item-menu-name = 항목 메뉴
folder-menu-name = 폴더 메뉴

## 놓을 때 묻는 메뉴

# 화면 낭독기가 듣는 메뉴의 이름.
drop-menu-name = 놓기 메뉴
drop-menu-move = 여기로 이동
drop-menu-copy = 여기로 복사
drop-menu-link = 여기에 링크 만들기
# 놓은 항목으로 여기에 압축 파일을 만든다.
drop-menu-pack = 압축해서 넣기
drop-menu-cancel = 취소

## 경로 복사의 형식

path-form-full = 전체 경로
path-form-name = 이름만
path-form-quoted = 따옴표 포함
path-form-unc = UNC 경로
path-form-slashes = 슬래시 형식
path-form-url = 파일 URL

## 자세히의 열 머리 (보기 메뉴의 열과 정렬, 머리의 메뉴도 같은 이름이다. Rust도 쓴다)

column-name = 이름
column-size = 크기
column-modified = 수정한 날짜
column-created = 만든 날짜
column-kind = 종류
column-extension = 확장자
column-attributes = 속성
column-accessed = 접근한 날짜
column-path = 경로
column-original = 원래 위치
column-deleted = 삭제한 날짜
# 파일을 읽어야 아는 열. 크기는 1920 × 1080, 시간은 3:05처럼 보인다.
column-dimensions = 이미지 크기
column-taken = 촬영한 날짜
column-length = 재생 시간
column-artist = 가수
column-album = 앨범
column-pages = PDF 쪽수
column-label = 라벨
column-tags = 태그

## 보기 메뉴

view-mode = 보기 방식
view-thumbnails = 썸네일
view-extra-large-icons = 특대 아이콘
view-large-icons = 큰 아이콘
view-medium-icons = 보통 아이콘
view-small-icons = 작은 아이콘
view-list = 목록
view-details = 자세히
view-tiles = 타일
view-thumb-size = 썸네일 크기 조절
view-apply-to-subfolders = 하위 폴더에 적용
view-reset-to-default = 기본값으로 되돌리기
view-sort = 정렬
view-ascending = 오름차순
view-descending = 내림차순
view-then-sort = 2차 정렬
view-then-none = 없음
view-folders-first = 폴더 먼저
view-columns = 열
# 보기 ▸ 보기 방식: 폴더 아래의 모든 파일을 한 목록에 (FIND-06).
view-flat = 하위 파일 모아 보기
# 모은 목록에 폴더도 함께.
view-flat-folders = 폴더도 보기
# 모은 파일을 폴더마다 그 폴더의 줄 아래에.
view-flat-by-folder = 폴더별로 묶기
# 하위 메뉴: 파일을 읽어야 아는 열(이미지 크기부터 PDF 쪽수까지).
view-file-facts = 파일 정보
view-column-order = 열 순서
view-column-left = 왼쪽으로
view-column-right = 오른쪽으로
view-fit-columns = 모든 열 너비 맞추기
# 하위 메뉴: 목록의 폴더가 얼마나 큰지 세어 크기 열에 보이기. 앞의 셋은 저절로 세는 곳이다 (META-06).
sizes-menu = 폴더 크기
sizes-local = 자동 계산: 로컬 드라이브만
sizes-everywhere = 자동 계산: 어디서나
sizes-off = 자동 계산: 하지 않음
sizes-chosen = 선택한 폴더 계산
sizes-again = 이 목록 다시 계산
# 상태 줄의 '멈추기' 단추도 화면 낭독기에는 이렇게 읽힌다.
sizes-stop = 계산 멈추기
# 크기 아래의 막대: 목록에서 가장 큰 항목에 견준 크기.
sizes-bars = 크기 막대 보이기
# 화면 낭독기가 듣는 열 머리 메뉴의 이름.
head-menu-name = 열 머리 메뉴
view-theme = 테마
# 하위 메뉴: 폴더의 빛이 비치는 테마와 그 빛의 움직임.
view-theme-glow = 빛의 테마
view-theme-glow-system = 빛 (시스템에 맞춤)
view-theme-aurora = 오로라 (어두움)
view-theme-deep = 심해 (어두움)
view-theme-dusk = 노을 (어두움)
view-theme-firefly = 반딧불 (어두움)
view-theme-hologram = 홀로그램 (밝음)
view-theme-dew = 이슬 (밝음)
view-theme-moon = 달빛 (밝음)
view-theme-dawn = 새벽 (밝음)
view-theme-own = 내 테마
view-theme-own-show = 내 테마 쓰기
view-theme-own-use = 선택한 파일을 내 테마로 쓰기
view-theme-own-save = 지금 테마를 이 폴더에 파일로 저장
view-theme-accent = 시스템 강조색 쓰기 (밝게·어둡게)
view-motion-flowing = 움직임: 흐르게
view-motion-calm = 움직임: 잔잔하게
view-motion-still = 움직임: 멈춤
view-theme-light = 밝게
view-theme-dark = 어둡게
view-theme-high-contrast = 고대비
view-theme-system = 시스템 설정 따르기
view-density-compact = 표시 밀도: 촘촘하게
view-density-normal = 표시 밀도: 보통
view-density-roomy = 표시 밀도: 넉넉하게
view-text-size-90 = 글자 크기: 90%
view-text-size-100 = 글자 크기: 100%
view-text-size-115 = 글자 크기: 115%
view-text-size-130 = 글자 크기: 130%
view-show-hidden = 숨김 파일 보기
view-show-extensions = 파일 확장자 보기
view-toolbar = 툴바
view-tree-shared = 공유 트리
view-tree-per-pane = 패널별 트리
view-tree-hidden = 트리 숨김
view-focus-tree = 폴더 트리로 가기
view-preview = 미리 보기 패널
view-job-panel = 작업 패널
view-jobs-window = 별도 창
view-layout = 배치
view-dual-pane = 듀얼 패널
view-split = 위아래로 나누기
view-even-split = 두 패널을 같은 크기로
view-divider-up = 분할선을 위로
view-divider-left = 분할선을 왼쪽으로
view-divider-down = 분할선을 아래로
view-divider-right = 분할선을 오른쪽으로
view-swap-panes = 패널 바꾸기
view-same-folder = 같은 폴더를 반대편에
view-sync = 탐색 동기화
view-new-window = 새 창
view-close-window = 창 닫기
view-quit = 끝내기
view-tab = 탭
view-tab-duplicate = 탭 복제
view-tab-unpin = 탭 고정 풀기
view-tab-pin = 탭 고정
view-tab-move-other = 탭을 반대 패널로 옮기기
view-tab-move-left = 탭을 왼쪽으로
view-tab-move-right = 탭을 오른쪽으로
# 압축 파일 안의 이름을 읽는 인코딩. 압축 파일이 스스로 밝히지 않을 때 쓴다.
view-encoding = 이름 인코딩
encoding-auto = 자동
encoding-utf-8 = UTF-8
encoding-korean = 한국어 (CP949)
encoding-japanese = 일본어 (Shift_JIS)
encoding-chinese-simplified = 중국어 간체 (GBK)
encoding-chinese-traditional = 중국어 번체 (Big5)
encoding-western = 서유럽 (CP437)
view-settings = 설정
view-drop-menu = 끌어 놓기
view-drop-move = 이동
view-drop-copy = 복사
view-drop-system = OS 방식
view-drop-ask = 매번 묻기
view-show-thumbnails = 썸네일 보이기
view-system-icons = 시스템 아이콘 보이기
view-split-names = 풀어진 한글 이름 표시
view-long-press-menu = 길게 누르기
view-long-press = 길게 눌러 메뉴 열기
view-long-press-300 = 길게 누르기 시간: 300 ms
view-long-press-500 = 길게 누르기 시간: 500 ms
view-long-press-800 = 길게 누르기 시간: 800 ms
view-long-press-1200 = 길게 누르기 시간: 1200 ms
view-move-undo-toast = 끌어서 옮긴 뒤 되돌리기 알림
# 복사와 이동: 앞의 둘, 그리고 복사한 것을 다시 읽어 원본과 견주는 때와 방법(XFER-08), 함께 도는 작업(XFER-02).
view-transfers = 복사와 이동
view-ask-on-error = 복사·이동 오류는 파일마다 묻기
view-pick-from-last = 복사·이동 창을 최근 위치의 첫 폴더로 열기
view-transfers-compose = 복사할 때 풀어진 한글 이름 합치기
view-verify = 복사한 뒤 확인
view-verify-moves = 이동할 때만
view-verify-always = 복사와 이동 모두
view-verify-never = 확인하지 않음
view-verify-xxh3 = xxHash3으로 비교 (가장 빠름)
view-verify-blake3 = BLAKE3으로 비교
view-verify-sha256 = SHA-256으로 비교
view-order = 작업 순서
view-order-auto = 디스크가 다르면 함께
view-order-together = 항상 함께
view-order-in-order = 항상 하나씩
# AI 설정 창을 연다 (AI-01).
view-ai = AI…
# 날짜와 크기를 적는 방식 (I18N-03).
view-format = 날짜와 크기
view-dates-system = 날짜: 시스템 설정대로
view-dates-iso = 날짜: 2026-12-24 15:05
view-sizes-kb = 크기: KB, MB (1KB = 1024바이트)
view-sizes-kib = 크기: KiB, MiB (1KiB = 1024바이트)
view-sizes-decimal = 크기: KB, MB (1KB = 1000바이트)
# 다른 프로그램이 열어 달라고 한 폴더(두 번째 실행, 런처)가 열리는 곳.
view-open-in = 밖에서 연 폴더
view-open-in-tab = 새 탭
view-open-in-window = 새 창
view-open-in-pane = 활성 패널
# 압축 파일이 열리는 방법과 그 안에서 보이는 것.
view-archives = 압축 파일
view-archives-here = 폴더처럼 열기
view-archives-mac-files = macOS 정보 파일 숨기기
view-archives-compose = 풀어진 한글 이름 합치기
# 사진 뷰어 (VIEW-04): 열기가 여는 곳과, 슬라이드쇼에서 사진 한 장이 보이는 시간.
view-photos = 사진
view-photos-on-open = 두 번 누르면 사진 뷰어로 열기
view-slideshow-3 = 슬라이드쇼 3초마다
view-slideshow-5 = 슬라이드쇼 5초마다
view-slideshow-10 = 슬라이드쇼 10초마다
# 이 앱이 맡은 기본 탐색기 자리를 시스템의 것으로 돌려놓는다 (Windows와 macOS). 탐색기 대체가 켜져 있지 않아도 고를 수 있다.
view-system-explorer = { $os ->
        [macos] 기본 탐색기를 Finder로 되돌리기
       *[other] 기본 탐색기를 Windows 탐색기로 되돌리기
    }
# 탐색기 대체 (Windows에만 있다, WINX-01·07·08). 아래 두 줄은 켤 수 없는 이유.
view-winx = 탐색기 대체 (실험적)
view-winx-on = 켜기
view-winx-win-e = Win+E도
view-winx-escape = 탈출 키
view-winx-escape-shift = Shift
view-winx-escape-ctrl = Ctrl
view-winx-escape-alt = Alt
view-winx-escape-none = 없음
view-winx-win-e-opens = Win+E로 열 곳
view-winx-win-e-home = 홈 폴더
view-winx-win-e-this-pc = 내 PC
view-winx-win-e-last = 마지막 폴더
view-winx-portable = 포터블 실행에서는 쓸 수 없음
view-winx-no-launcher = 앱 옆에 rf-open.exe가 없어 쓸 수 없음
# 상주 모드 (Windows와 macOS, WINX-04·MACX-06): 로그인할 때 창 없이 시작하고, 마지막 창을 닫아도 트레이나 메뉴 막대에 남는다.
view-resident = { $os ->
        [macos] 로그인할 때 시작하고 메뉴 막대에 남기
       *[other] 로그인할 때 시작하고 트레이에 남기
    }
view-resident-blocked = { $os ->
        [macos] 로그인할 때 시작 (응용 프로그램 폴더로 옮긴 뒤에 쓸 수 있음)
       *[other] 로그인할 때 시작 (포터블 실행에서는 쓸 수 없음)
    }
# macOS에만 있다(MACX-01). 다른 앱의 메뉴에 있는 말 그대로 적는다.
view-file-viewer = 다른 앱의 'Finder에서 보기'를 여기서 열기
view-file-viewer-not-installed = 'Finder에서 보기' 받기 (응용 프로그램 폴더로 옮긴 뒤에 쓸 수 있음)
# Windows에만 있다.
view-system-menu-first = 오른쪽 클릭에 Windows 메뉴 바로 띄우기
# 새 버전 확인. 지금 확인은 확인이나 내려받기가 진행되는 동안 꺼진다.
view-update = 업데이트
view-update-auto = 자동으로 확인
view-update-now = 지금 확인
# 설치한 앱의 Windows에만 있다.
view-open-uninstaller = 제거 프로그램 열기

## 선택 메뉴

select-all = 모두 선택
select-none = 선택 해제
select-invert = 선택 반전
select-pattern = 패턴으로 선택…
select-same-extension = 같은 확장자 선택
# 보기 ▸ 설정에도 있다.
select-checkboxes = 체크박스로 선택
# 화면 낭독기가 듣는 메뉴의 이름.
select-menu-name = 선택 메뉴

## 패널

pane-left = 왼쪽 패널
pane-right = 오른쪽 패널
# 경로 줄과 경로를 고치는 칸의 이름.
pane-path = 경로
pane-loading = 불러오는 중…
pane-cannot-open = 이 폴더를 열 수 없습니다
pane-retry = 다시 시도
# macOS가 앱에 읽기를 허락하지 않은 폴더(전체 디스크 접근 권한). 이름은 macOS의 화면에 나오는 그대로입니다.
pane-privacy-way = 시스템 설정 ▸ 개인정보 보호 및 보안 ▸ 전체 디스크 접근 권한에서 이 앱을 켜 주세요. 이미 켜져 있으면 목록에서 뺐다가(−) 다시 넣어(+) 주세요. 그 뒤에 앱을 다시 시작해야 할 수 있습니다.
pane-privacy-settings = 시스템 설정 열기
# 여러 폴더의 항목을 모은 목록 위의 띠: 폴더 읽기를 멈추기, 목록을 닫고 폴더 보기.
deep-stop = 멈추기
# 찾은 것의 목록: 찾기 창을 그 조건으로 다시 연다.
deep-change = 조건 바꾸기
deep-close = 폴더로 돌아가기
# 썸네일 보기의 크기 막대.
pane-thumb-size = 썸네일 크기
# 경로 조각의 ›에 뜨는 도움말.
pane-subfolders-tip = 하위 폴더 보기
# ›가 여는 하위 폴더 목록과 경로 칸의 자동 완성 목록의 이름.
pane-subfolders = 하위 폴더
pane-path-completion = 경로 자동 완성
# 하위 폴더 목록에서 링크인 폴더.
pane-link = 바로 가기
list-items = 항목 목록
list-select-all = 모든 항목 선택
# 화면 읽기 프로그램이 이름 뒤에 듣는 말.
row-cut = 잘라낸 항목
row-split = 자모가 풀어진 이름
# 자모가 풀어진 이름 옆의 꼬리표. 짧아야 합니다.
split-tag = 자모
# 모음에 담긴 항목이 원래 자리에 없을 때와, 그 드라이브가 연결되지 않았을 때.
row-gone = 원래 자리에 없는 항목
gone-tag = 없음
row-offline = 드라이브가 연결되지 않은 항목
offline-tag = 연결 안 됨
# 클라우드 드라이브가 맡은 항목의 내용이 어디에 있는지. 속성 창에도 나옵니다.
row-online = 온라인 전용
row-local = 이 컴퓨터에 있음
row-kept = 이 컴퓨터에 항상 유지

## 탭

tab-pinned = 고정된 탭
tab-close-others = 다른 탭 닫기
tab-close-right = 오른쪽 탭 닫기
tab-duplicate = 복제
tab-unpin = 고정 풀기
tab-pin = 고정
tab-move-other = 반대 패널로 옮기기
tab-reopen = 닫은 탭 다시 열기
tab-close-button = 탭 닫기
tab-new = 새 탭
# 탭의 메뉴와 빠른 보기의 닫기.
common-close = 닫기
# 화면 낭독기가 듣는 탭 메뉴의 이름.
tab-menu-name = 탭 메뉴

## 사이드바

tree-title = 폴더 트리
sidebar-open-other = 반대 패널에 열기
sidebar-remove-favorite = 즐겨찾기에서 제거
sidebar-remove-collection = 모음 지우기…
# 라벨이나 태그의 줄: 그것이 있는 모든 항목에서 뗀다.
sidebar-take-off = 모두에서 떼기…
sidebar-move-up = 위로
sidebar-move-down = 아래로
sidebar-add-current = 현재 폴더를 즐겨찾기에 추가
sidebar-add-this = 이 폴더를 즐겨찾기에 추가
# 화면 낭독기가 듣는 메뉴의 이름: 즐겨찾기 줄, 사이드바의 빈 곳, 즐겨찾기가 아닌 폴더 줄, 모음, 휴지통의 메뉴.
favorite-menu-name = 즐겨찾기 메뉴
sidebar-menu-name = 사이드바 메뉴
sidebar-folder-menu-name = 사이드바 폴더 메뉴
collection-menu-name = 모음 메뉴
worn-menu-name = 라벨과 태그 메뉴
trash-menu-name = 휴지통 메뉴
sidebar-favorites = 즐겨찾기
# 사이드바에서 모음들의 머리이고, 보기 메뉴에서 모음을 고르는 항목.
sidebar-collections = 모음
# 내 PC와 드라이브 위의 머리 (내 PC 줄과 같은 말이 되지 않게).
sidebar-drives = 드라이브
# 드라이브 줄의 꺼내기 단추가 드라이브를 꺼내는 동안의 이름.
sidebar-ejecting = 꺼내는 중
# 즐겨찾기 사이에 끌어 놓을 자리의 표시.
sidebar-insert-here = 끼워 넣을 자리

## 미리 보기와 알림

preview-title = 미리 보기
preview-nothing = 미리 볼 항목이 없습니다
# 소리와 동영상 아래의 단추와, 화면 낭독기가 듣는 두 막대의 이름.
media-play = 재생
media-pause = 일시 정지
media-mute = 음소거
media-unmute = 음소거 해제
media-position = 재생 위치
media-volume = 음량
toast-close = 알림 닫기

## 사진 뷰어의 단추

photo-previous = 이전 사진
photo-next = 다음 사진
photo-smaller = 축소
photo-larger = 확대
photo-fit = 창에 맞추기
photo-actual = 실제 크기
photo-turn-left = 왼쪽으로 돌리기
photo-turn-right = 오른쪽으로 돌리기
photo-slideshow = 슬라이드쇼
photo-slideshow-stop = 슬라이드쇼 멈추기
photo-facts = 사진 정보
photo-facts-hide = 사진 정보 숨기기
photo-full-screen = 전체 화면
photo-full-screen-leave = 전체 화면 끝내기
photo-reading = 사진을 읽는 중…

## 텍스트 뷰어의 단추와 칸. 보이는 상태와 알리는 말은 text.ftl에 있다.

text-find = 찾기
# 바이트를 보일 때 찾기 칸에 적힌 말. ff d8은 그대로 둔다.
text-find-bytes = 글자나 16진수 (예: ff d8)
text-find-previous = 이전 찾기
text-find-next = 다음 찾기
text-exact-case = 대소문자 구분
text-regex = 정규식
text-close-bar = 닫기
# 줄 번호를 쓰는 칸과, 그 줄로 가는 단추. 바이트를 보일 때는 위치를 쓰는 칸.
text-line = 줄 번호
text-line-bytes = 위치 (16진수)
text-line-go = 이동
text-encoding = 인코딩
text-wrap = 자동 줄 바꿈
text-smaller = 글자 작게
text-larger = 글자 크게
text-full-screen = 전체 화면
text-full-screen-leave = 전체 화면 끝내기
text-reading = 파일을 읽는 중…
text-reload = 다시 읽기
text-note-close = 닫기

## PDF 뷰어의 단추와 칸. 다른 뷰어와 같은 단추는 위의 것을 쓴다.

pdf-page = 쪽 번호
pdf-fit-width = 너비에 맞추기
pdf-fit-page = 쪽에 맞추기
pdf-pairs = 두 쪽씩 보기
pdf-side = 옆 막대
pdf-outline = 목차
pdf-pages = 쪽
pdf-locked = 암호로 잠긴 문서입니다. 암호를 입력하세요.
pdf-wrong-password = 암호가 맞지 않습니다. 다시 입력하세요.
pdf-drawing = 쪽을 그리는 중…
pdf-print = 인쇄…

## 트레이 아이콘의 메뉴

tray-open-window = 창 열기
# 시스템의 파일 관리자로 홈 폴더를 연다.
tray-system-files = { $os ->
        [macos] Finder 열기
       *[other] 탐색기 열기
    }
tray-resume-all = 모두 계속
tray-pause-all = 모두 일시정지
tray-quit = 끝내기

## 보기 ▸ 테마의 언어 (고르면 바로 바뀐다). 언어의 이름은 어느 언어로든 그 언어로 쓴다.

view-language-system = 언어: 시스템 설정 따르기
view-language-ko = 언어: 한국어
view-language-en = 언어: English

## 대화상자들이 함께 쓰는 단추

common-cancel = 취소
common-ok = 확인
common-continue = 계속

## 이름이 겹칠 때 할 일: 충돌 창의 선택과 위치 고르기 창의 정책

policy-overwrite = 덮어쓰기
policy-skip = 건너뛰기
policy-if-newer = 더 새 파일만 덮어쓰기
policy-if-size-differs = 크기가 다를 때만 덮어쓰기

## 이름 충돌 창

conflict-newer-badge = 더 최근
conflict-size-label = 크기
conflict-modified-label = 수정한 날짜
conflict-question = 어떻게 할까요?
conflict-choice-keep-both = 이름 바꿔 둘 다 두기
conflict-apply-all = 남은 충돌에도 같은 선택 적용
conflict-cancel-job = 작업 취소

## 위치 고르기 창

# 이동/복사 고르기의 이름.
pick-mode = 작업
pick-mode-move = 이동
pick-mode-copy = 복사
pick-target = 대상 경로
pick-target-hint = 폴더 경로를 입력하세요
pick-filter = 폴더 이름으로 거르기
pick-tree = 대상 폴더 트리
pick-quick = 빠른 대상
pick-on-conflict = 이름이 겹치면
pick-choice-ask = 물어보기
pick-choice-rename = 이름 바꾸기
# 앞의 "이름이 겹치면"과 아래 줄이 나머지를 말한다(policy-if-newer).
pick-choice-if-newer = 더 새 파일만
pick-choice-if-size-differs = 크기가 다를 때만
pick-follow-links = 링크는 가리키는 것을 복사

## 속성 창

properties-window = 속성
properties-stop = 중지
properties-checksum = 체크섬
# 체크섬 목록의 이름(화면 읽기 프로그램).
properties-checksums = 체크섬
properties-algorithm = 알고리즘
properties-copy = 복사
properties-copied = 복사함
properties-stop-hashing = 계산 중지
properties-compare = 비교
properties-compare-hint = 붙여넣은 해시와 비교

## 작업 패널과 그 창

job-panel-title = 작업
job-panel-speed = 속도 그래프
job-panel-pause = 일시정지
job-panel-resume = 계속
job-panel-cancel = 취소
# 기다리는 작업을 대기열에서 한 자리 앞으로. 화면 읽기 프로그램은 -spoken을 듣는다(도구 모음에도 위로가 있다).
job-panel-move-up = 위로
job-panel-move-up-spoken = 작업 순서 위로
job-panel-move-down = 아래로
job-panel-move-down-spoken = 작업 순서 아래로
job-panel-waiting = 대기 중인 작업
job-panel-expand = 펼치기
job-panel-collapse = 접기
job-panel-clear = 지우기
job-panel-recent = 최근 완료
job-panel-details = 자세히
job-panel-save-log = 로그 저장…
job-panel-history = 되돌리기 기록
# 되돌리기 기록에서 단추가 다음에 할 줄.
job-panel-next = 다음
job-window-empty = 진행 중인 작업이 없습니다

## 대화상자

pattern-title = 패턴으로 선택
pattern-example-wildcards = 예: *.jpg;*.png
pattern-example-regex = 예: ^IMG_\d+\.jpe?g$
pattern-field = 패턴
pattern-syntax = 패턴 형식
pattern-wildcards = 와일드카드
pattern-regex = 정규식
pattern-ignore-case = 대소문자 무시
# 맞는 항목을 선택과 어떻게 합칠지 고르기의 이름.
pattern-mode = 고른 항목
pattern-replace = 선택 바꾸기
pattern-add = 선택에 더하기
pattern-select = 선택
# 태그를 다는 창 (META-02): 항목에 있는 태그가 칩으로 보이고, 아래 칸에 친다.
tags-window = 태그 달기
tags-field = 태그
tags-hint = 태그를 쓰고 Enter
tags-none = 아직 태그가 없습니다
# 칩에 덧붙는 말: 여러 항목 가운데 일부에만 있는 태그.
tags-some = 일부
# 칸 아래에 나오는, 이미 쓰고 있는 태그의 목록.
tags-used = 쓰고 있는 태그
# 라벨 일곱의 이름을 바꾸는 창 (META-01).
label-names-window = 라벨 이름 바꾸기
label-names-note = 비우면 색의 이름을 씁니다
# 압축 파일의 암호를 묻는 창.
password-title = 암호 입력
password-field = 암호
password-show = 암호 표시
password-keep = 앱을 끝낼 때까지 기억
password-trying = 암호를 확인하는 중…
# 압축하기 창 (ARC-03). 암호 표시는 password-show.
# PDF의 쪽을 뽑거나 암호를 거는 창 (CONV). 암호 칸의 말은 pack-password, pack-password-again, password-show를 쓴다.
convert-pages-window = 쪽 뽑기
convert-pages-field = 쪽
convert-pages-hint = 1-3, 5
convert-pages-start = 뽑기
convert-lock-window = PDF에 암호 걸기
convert-lock-start = 암호 걸기
pack-window = 압축하기
pack-name = 이름
pack-folder = 위치
pack-elsewhere = 바꾸기…
pack-format = 형식
pack-strength = 압축 수준
pack-store = 묶기만
pack-fast = 빠르게
pack-normal = 보통
pack-best = 최대
pack-password = 암호
pack-password-hint = 비우면 암호 없음
pack-password-again = 암호 확인
pack-password-again-hint = 한 번 더
pack-no-password = 이 형식에는 암호를 걸 수 없습니다
pack-hide-names = 파일 이름도 암호화
pack-split = 나누기
pack-whole = 안 함
pack-own-piece = 직접
pack-piece = 한 조각의 크기
pack-piece-hint = 50
pack-start = 압축하기
# 찾기 창 (FIND-02). 이름을 찾는 방식은 pattern-wildcards, filter-text, pattern-regex.
search-window = 찾기
search-name = 이름
search-name-hint = 예: 보고서, *.hwp;*.docx
search-name-by = 이름을 찾는 방식
search-content = 내용
search-content-hint = 파일 안에 든 글자
search-content-regex = 내용은 정규식
search-match-case = 이름과 내용의 대소문자 구분
search-kind = 종류
search-kind-all = 모두
search-kind-files = 파일
search-kind-folders = 폴더
search-kind-documents = 문서
search-kind-pictures = 사진
search-kind-videos = 동영상
search-kind-audio = 음악
search-kind-archives = 압축 파일
search-tags-hint = 예: 여행, 업무
search-size = 크기
search-size-min = 최소 크기
search-size-min-hint = 최소, 예: 10 MB
search-size-max = 최대 크기
search-size-max-hint = 최대
search-date = 날짜
search-by-modified = 수정한 날짜
search-by-created = 만든 날짜
search-from = 처음 날짜
search-from-hint = 처음, 예: 7일 전
search-until = 마지막 날짜
search-until-hint = 마지막, 예: 오늘
search-attributes = 속성
search-readonly = 읽기 전용
search-hidden = 숨김
search-system = 시스템
search-depth = 깊이
search-depth-hint = 끝까지
# 깊이 칸 뒤에 이어지는 말: 2 단계 아래까지.
search-depth-levels = 단계 아래까지
search-excluded = 제외할 폴더
search-excluded-hint = 예: node_modules;.git
search-clear = 조건 지우기
search-start = 찾기
# 여러 항목의 이름을 한꺼번에 바꾸는 창(REN). 규칙과 까닭의 말은 batch.ftl에 있다.
batch-window = 이름 바꾸기
batch-rules = 규칙
batch-add = 규칙 추가
batch-up = 규칙을 위로
batch-down = 규칙을 아래로
batch-remove = 규칙 지우기
batch-variable = 변수 넣기
batch-names = 바뀔 이름
batch-from = 지금 이름
batch-to = 새 이름
batch-next = 다음 문제
batch-presets = 프리셋
batch-apply = 적용
batch-drop = 제안 버리기

# 두 폴더를 비교하는 창 (SYNC-01~04). 줄의 종류, 진행, 묻는 말은 compare.ftl에 있다.
compare-swap = 왼쪽과 오른쪽 바꾸기
compare-basis = 비교 기준
compare-by-time = 크기와 날짜
compare-by-content = 내용까지
compare-mode = 동기화 방식
compare-mode-update = 업데이트
compare-mode-mirror = 똑같이 만들기
compare-mode-both = 양쪽 맞추기
compare-kinds = 보일 종류
compare-table = 비교 결과
compare-left = 왼쪽
compare-right = 오른쪽
compare-act = 할 일
compare-keep = 삭제한 것과 바뀐 옛 파일을 휴지통에 남기기
compare-again = 다시 비교
compare-stop = 중지
compare-sync = 동기화
# 중복 파일을 찾는 창 (DUP-01~03). 진행과 결과, 메뉴, 묻는 말은 dups.ftl에 있다.
dups-folders = 찾아볼 폴더
dups-add = 폴더 더하기
dups-remove = 목록에서 빼기
dups-by = 같은 것으로 볼 기준
dups-by-content = 내용
dups-by-name-and-size = 이름과 크기
dups-by-name = 이름만
dups-least = 파일 크기
dups-everything = 시스템 폴더와 프로그램 안도 찾기
dups-find = 찾기
dups-stop = 중지
dups-outdated = 조건이 바뀌었습니다. 다시 찾으면 반영됩니다.
dups-table = 중복 파일
dups-place = 폴더
dups-pick = 자동으로 고르기
dups-move = 옮기기…
dups-link = 하드 링크로…
dups-trash = 휴지통으로
# 디스크 사용량을 보는 창. 진행과 결과, 메뉴는 usage.ftl에 있다.
# 화면 낭독기가 읽는 이름: 보이는 폴더까지 이르는 폴더들, 그 폴더에 든 것의 목록.
usage-way = 폴더 경로
usage-list = 큰 순서로 본 항목
usage-again = 다시 계산
usage-stop = 중지
# 처리하지 못한 항목의 창: 실패한 항목만 다시 한다(XFER-09).
failures-retry = 다시 시도
# 파일마다 묻는 창(XFER-09).
error-ask-apply-all = 남은 오류에도 같은 선택
error-ask-stop = 중단
error-ask-skip = 건너뛰기
error-ask-retry = 다시 시도
# 지난번에 끝나지 않은 작업.
recovery-discard = 버리기
recovery-run-again = 다시 실행
preflight-skip-blocked = 막힌 항목 건너뛰기
# AI 설정 창 (AI-01~04, 보기 ▸ 설정 ▸ AI…). 상태에 따라 달라지는 말은 ai.ftl에 있다.
ai-window = AI 설정
ai-on = AI 기능 쓰기
ai-intro-cost = 내 API 키로 씁니다. 쓴 만큼 그 회사에 요금을 냅니다. ChatGPT Plus 같은 월 구독과는 별개입니다.
ai-intro-send = 누를 때만 보내고, 파일을 보내기 전에는 무엇을 보내는지 먼저 보여 드립니다.
ai-what-is-key = API 키는 이 앱이 내 계정으로 AI를 쓰게 해 주는 비밀번호 같은 글자입니다.
# 화면 낭독기가 읽는 이름: 회사를 고르는 세 줄.
ai-company = 쓸 회사
ai-step-join = 1. 가입하기
ai-step-key = 3. 키를 만들어 복사한 뒤 아래에 붙여 넣기(키는 만들 때 한 번만 보입니다)
ai-open-page = 페이지 열기
ai-limit-tip = 회사 페이지에서 한 달 한도를 작게 정해 두면 안심할 수 있습니다.
ai-key = API 키
ai-key-stays = 이 컴퓨터에 저장(끄면 앱을 끌 때까지만 기억합니다)
ai-key-again = 키 다시 넣기
ai-key-save = 저장
ai-key-check = 키 확인
ai-key-checking = 확인하는 중…
ai-key-check-note = 확인하면 아주 짧은 질문을 하나 보냅니다(1원 안팎).
ai-key-forget = 키 지우기
ai-gemini-paid = 결제를 연결한 키입니다
ai-gemini-adults = Gemini API는 만 18세 이상만 쓸 수 있습니다.
ai-stop = 멈추기
ai-grade = 답의 품질
ai-never = 보내지 않을 폴더
ai-never-note = 이 폴더 아래의 파일은 이름도 내용도 보내지 않습니다.
ai-never-add = 지금 폴더 추가
ai-never-remove = 빼기
ai-network = 이 앱이 인터넷을 쓰는 때
ai-network-update = 업데이트 확인과 내려받기(설정에서 끌 수 있습니다)
ai-network-ai = AI: 누를 때만, 고른 회사로
# 보내기 전에 보낼 글을 보이는 칸(이름 바꾸기, 묻기).
ai-send-shown = 아래에 보이는 글이 그대로 나갑니다.
ai-send-open = 펼치기
ai-send-fold = 접기
