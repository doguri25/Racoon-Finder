# 창의 알림과 패널·보기의 말: 폴더 목록, 보기, 패턴 선택, 탐색 동기화, 탭, 설정.

## 위치와 폴더 목록

notice-remote-location = 아직 지원하지 않는 위치입니다
# 하위 폴더 목록(›).
tree-loading = 불러오는 중…
tree-no-subfolders = 하위 폴더가 없습니다
tree-links-unexamined = 바로 가기 일부는 확인하지 않았습니다
# 주소창 목록 아래: 보이지 않는 폴더의 수.
tree-more-folders = 외 { $count }개
drop-moved = 목록이 바뀌어 놓을 곳이 달라졌습니다. 다시 끌어다 놓으세요
notice-system-menu-moved = 목록이 바뀌어 Windows 메뉴에서 고른 명령을 하지 않았습니다. 메뉴를 다시 띄워 고르세요
# $to: parent(상위 폴더)나 home(홈 폴더).
notice-folder-gone =
    ‘{ $name }’ 폴더가 없어져 { $to ->
        [parent] 상위 폴더
       *[home] 홈 폴더
    }로 옮겼습니다
notice-archive-gone =
    압축 파일 ‘{ $name }’이(가) 없어져 { $to ->
        [parent] 들어 있던 폴더
       *[home] 홈 폴더
    }로 옮겼습니다
notice-folder-gone-sync-off =
    ‘{ $name }’ 폴더가 없어져 { $to ->
        [parent] 상위 폴더
       *[home] 홈 폴더
    }로 옮겼고 탐색 동기화를 껐습니다
# $path: 가운데를 줄인 경로.
notice-start-folder-gone = 열려던 폴더를 찾을 수 없습니다: { $path }
# 다른 앱이 한꺼번에 연 곳. $most: 여는 수의 끝, $left: 열지 않은 수.
notice-places-left-out = 한 번에 { $most }곳까지만 열어서 나머지 { $left }곳은 열지 않았습니다
notice-background-failed = 시스템 자원이 부족해 일을 시작하지 못했습니다. 잠시 뒤에 다시 해 보세요
notice-sort-failed = 이 폴더를 정렬하지 못해 이전 순서로 둡니다

## 폴더의 보기

notice-computer-view-fixed = 내 PC는 드라이브를 타일로만 보여 줍니다
view-applied-below = ‘{ $name }’ 폴더와 그 하위 폴더를 이 보기로 표시합니다
view-apply-title = 하위 폴더에 적용
view-apply-below =
    ‘{ $name }’ 폴더의 보기를 하위 폴더에도 적용할까요?
    하위 폴더 { $count }개에 따로 정한 보기가 지워집니다.
view-apply-button = 적용
view-reset = ‘{ $name }’ 폴더의 보기를 되돌렸습니다
view-not-kept = 경로가 너무 길어 이 폴더의 보기를 기억할 수 없습니다

## 고르기

select-no-extension = ‘{ $name }’에는 확장자가 없습니다
pattern-uncounted = 항목 수를 세지 못했습니다. 선택을 누르면 바로 맞춰 고릅니다
pattern-count = 맞는 항목 { $count }개
pattern-counting = 세는 중…
pattern-too-long = 패턴이 너무 깁니다 ({ $max }자까지)
pattern-invalid = 올바른 정규식이 아닙니다
pattern-too-complex = 패턴이 너무 복잡합니다. 더 짧게 써 주세요

## 탐색 동기화, 패널, 탭

sync-on = 탐색 동기화를 켰습니다
sync-off = 탐색 동기화를 껐습니다
sync-no-folder = 반대편 패널에 ‘{ $name }’ 폴더가 없어 탐색 동기화를 껐습니다
sync-cannot-follow = 반대편 패널이 따라갈 수 없어 탐색 동기화를 껐습니다
sync-off-by-swap = 패널을 맞바꿔 탐색 동기화를 껐습니다
pane-one-only = 한 패널 보기에서는 쓸 수 없습니다
tab-last-stays = 패널의 마지막 탭은 옮길 수 없습니다
tab-moved-to-hidden = 탭을 숨은 반대편 패널로 옮겼습니다. 보기 ▸ 배치 ▸ 듀얼 패널(F12)로 볼 수 있습니다

## 설정

settings-not-saved = 설정을 저장하지 못했습니다. 다음 실행 때 탭과 보기 설정이 돌아오지 않을 수 있습니다
settings-unreadable = 설정 파일을 읽지 못해 기본 설정으로 시작했습니다. 이번에 바꾼 설정은 저장하지 않습니다
# $path: 설정 파일을 옮겨 둔 곳.
settings-backed-up = 설정 파일을 읽을 수 없어 백업하고 기본값으로 시작했습니다: { $path }

## 라벨과 태그의 파일

labels-not-saved = 라벨과 태그를 저장하지 못해 지금 바꾼 것이 다음 실행 때 돌아오지 않을 수 있습니다
labels-unreadable = 라벨과 태그의 파일을 읽거나 복사해 둘 수 없어 이번에 바꾼 라벨과 태그는 저장하지 않습니다
labels-newer = 라벨과 태그의 파일을 더 새로운 버전의 앱이 저장했기 때문에 이 버전에서는 읽지도 저장하지도 않습니다
# $path: 손상된 파일을 복사해 둔 곳.
labels-damaged = 라벨과 태그의 파일이 손상되어 읽을 수 있는 것만 읽고 원래 파일을 따로 남겼습니다: { $path }
# 파일에서 아무것도 읽지 못해, 마지막으로 저장한 날보다 앞의 것을 읽었다.
labels-older = 라벨과 태그의 파일이 없어 예전에 남겨 둔 것으로 시작했습니다
labels-older-copied = 라벨과 태그의 파일을 읽을 수 없어 예전에 남겨 둔 것으로 시작하고 원래 파일을 따로 남겼습니다: { $path }
# 라벨이나 태그를 바꾼 것을 되돌리거나 다시 실행한 뒤.
labels-undone = 항목 { $count }개의 라벨을 되돌렸습니다
labels-redone = 항목 { $count }개의 라벨을 다시 바꿨습니다
tags-undone = 항목 { $count }개의 태그를 되돌렸습니다
tags-redone = 항목 { $count }개의 태그를 다시 바꿨습니다
# 되돌리거나 다시 실행하려는데 모든 항목의 라벨이나 태그가 그사이 바뀌었을 때.
labels-changed-since = 라벨이 그사이 바뀌어 되돌리거나 다시 실행할 것이 없습니다
tags-changed-since = 태그가 그사이 바뀌어 되돌리거나 다시 실행할 것이 없습니다

## 탐색기 대체 (Windows): 설정에서 켜고 끌 때와 --winx on|off

winx-on = 이제 폴더를 탐색기 대신 이 앱에서 엽니다. 탈출 키를 누른 채 열면 이번만 탐색기로 엽니다
winx-off = 탐색기 대체를 껐습니다. 폴더는 다시 탐색기에서 열립니다
# 설정의 '기본 탐색기를 … 되돌리기'를 고른 뒤. 둘째는 되돌릴 것이 없었을 때.
system-explorer-back = { $os ->
        [macos] 이 앱은 이제 기본 탐색기가 아닙니다. 다른 앱이 정해 두지 않았으면 폴더는 Finder에서 열립니다(켜져 있는 앱은 다시 시작한 뒤부터)
       *[other] 이 앱은 이제 기본 탐색기가 아닙니다. 다른 앱이 정해 두지 않았으면 폴더는 Windows 탐색기에서 열립니다
    }
system-explorer-already = 이 앱이 기본 탐색기로 설정되어 있지 않아 되돌릴 것이 없습니다
winx-updated = 탐색기 대체를 새 설정으로 다시 등록했습니다
# $reason: 영어로 된 오류 한 줄.
winx-failed = 탐색기 대체를 바꾸지 못했습니다: { $reason }
winx-portable = 포터블 실행에서는 탐색기를 대체할 수 없습니다
winx-no-launcher = 앱 옆에 rf-open.exe가 없어 탐색기를 대체할 수 없습니다
winx-no-launcher-off = 앱 옆에 rf-open.exe가 없어 탐색기 대체를 껐습니다. 폴더는 다시 탐색기에서 열립니다
winx-not-here = 탐색기 대체는 Windows에서만 쓸 수 있습니다
winx-app-running = 앱이 실행 중이라 아무것도 바꾸지 않았습니다. 앱을 끝낸 뒤 다시 하세요
winx-settings-unreadable = 설정 파일을 읽을 수 없어 아무것도 바꾸지 않았습니다
# 알 수 없는 인자. 인자 이름과 종료 코드의 숫자는 옮기지 않는다.
winx-usage = 사용법: --winx on|off (종료 코드: 0 완료, 1 실패, 2 포터블·Windows 아님·인자 오류, 3 앱 실행 중)

## 기본 파일 뷰어 (macOS)

viewer-on = 이제 다른 앱의 'Finder에서 보기'가 여기서 열립니다. 지금 켜져 있는 앱은 다시 시작한 뒤부터입니다
viewer-off = 다른 앱의 'Finder에서 보기'를 원래 열던 곳으로 돌렸습니다
# $reason: 영어로 된 오류 한 줄.
viewer-failed = 'Finder에서 보기'를 여는 앱을 바꾸지 못했습니다: { $reason }

## 상주 모드 (Windows, macOS): 설정에서 켜고 끌 때와 --resident-setting on|off

resident-on = { $os ->
        [macos] 이제 로그인할 때 창 없이 시작하고, 마지막 창을 닫아도 메뉴 막대에 남습니다. 끝내려면 메뉴 막대의 아이콘에서 끝내기를 고르세요
       *[other] 이제 로그인할 때 창 없이 시작하고, 마지막 창을 닫아도 트레이에 남습니다. 끝내려면 트레이 아이콘에서 끝내기를 고르세요
    }
resident-off = 이제 로그인할 때 시작하지 않고, 마지막 창을 닫으면 앱이 끝납니다
# $reason: 영어로 된 오류 한 줄.
resident-failed = 로그인할 때 시작하는 설정을 바꾸지 못했습니다: { $reason }
resident-blocked = { $os ->
        [macos] 응용 프로그램 폴더에 넣은 앱만 로그인할 때 시작할 수 있습니다
       *[other] 포터블 실행에서는 로그인할 때 시작할 수 없습니다
    }
resident-not-here = 로그인할 때 시작하는 설정은 Windows와 macOS에서만 쓸 수 있습니다
# 알 수 없는 인자. 인자 이름과 종료 코드의 숫자는 옮기지 않는다.
resident-usage = 사용법: --resident-setting on|off (종료 코드: 0 완료, 1 실패, 2 여기서 쓸 수 없음·인자 오류, 3 앱 실행 중)

## 내 테마 (THEME-05)

theme-file-taken = 내 테마로 바꿨습니다: { $name }
theme-file-saved = 지금 테마를 저장했습니다: { $name }
theme-file-not-saved = 테마를 저장하지 못했습니다: { $reason }
theme-file-unread = 테마 파일을 쓸 수 없습니다: { $reason }
theme-file-large = 테마 파일이라기에는 너무 큽니다
theme-file-syntax = 테마 파일의 형식(TOML)이 아닙니다
theme-file-missing = 테마 파일에 { $key } 항목이 없습니다
theme-file-unknown = 테마 파일에 모르는 항목이 있습니다: { $key }
theme-file-invalid = 테마 파일의 { $key } 값이 맞지 않습니다
theme-file-faint = 테마 파일의 { $key } 색이 바탕과 너무 비슷해 읽기 어렵습니다
theme-file-left = 내 테마 파일을 쓸 수 없어 빛의 테마로 보여 줍니다
