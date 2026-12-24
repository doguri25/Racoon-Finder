# 두 폴더를 비교하고 맞추는 창 (SYNC-01~04). 단추와 표의 머리글은 ui.ftl에 있다.

compare-window-failed = 폴더를 비교하는 창을 열지 못했습니다
compare-window-title = { $left } ↔ { $right } - { $app }

# 명령을 쓸 수 없을 때의 알림.
compare-needs-two = 폴더를 비교하려면 패널을 둘 보이거나 폴더 둘을 고르세요
compare-only-disks = 디스크에 있는 폴더만 비교할 수 있습니다
compare-same-folder = 두 패널이 같은 폴더를 보이고 있습니다

## 동기화 방식이 하는 일

compare-says-update = 왼쪽에 새로 생긴 것과 바뀐 것을 오른쪽으로 복사합니다. 오른쪽에만 있는 것과 오른쪽이 더 새것인 파일은 그대로 둡니다.
compare-says-mirror = 오른쪽을 왼쪽과 똑같이 만듭니다. 오른쪽에만 있는 것은 삭제하고, 오른쪽이 더 새것인 파일도 왼쪽 것으로 바꿉니다.
compare-says-both = 한쪽에만 있는 것은 다른 쪽으로 복사하고, 양쪽에 있으면 새것이 옛것을 대신합니다. 삭제하는 것은 없습니다.

## 줄의 종류

compare-kind-only-left = 왼쪽에만
compare-kind-left-newer = 왼쪽이 새것
compare-kind-differs = 다름
compare-kind-right-newer = 오른쪽이 새것
compare-kind-only-right = 오른쪽에만
compare-kind-trouble = 확인 필요
compare-kind-same = 같음

## 줄에 할 일

compare-act-to-right = 오른쪽으로 복사
compare-act-to-left = 왼쪽으로 복사
compare-act-delete = 삭제
compare-act-leave = 그대로 두기
compare-act-choose = 골라 주세요

## 고른 줄의 메뉴

compare-menu-to-right = 오른쪽으로 복사
compare-menu-to-left = 왼쪽으로 복사
compare-menu-delete = 삭제
compare-menu-leave = 그대로 두기
compare-menu-planned = 방식대로 하기
compare-menu-show = 패널에서 보기

## 비교할 수 없는 줄의 까닭

compare-trouble-unread-left = 왼쪽을 읽지 못함: { $reason }
compare-trouble-unread-right = 오른쪽을 읽지 못함: { $reason }
compare-trouble-changing = 비교하는 동안 바뀜
compare-trouble-other-disk = 다른 디스크가 연결된 폴더라 들어가지 않음
compare-trouble-name-twice = 한쪽에서만 다른 이름으로 치는 항목이 둘 있음
compare-trouble-kind-differs = 한쪽은 폴더이고 한쪽은 파일임
compare-trouble-special = 파일도 폴더도 아님

## 진행과 결과

# $count: 세 자리마다 끊어 쓴 수.
compare-reading = 폴더를 읽는 중… { $count }개
# $done, $of: 세 자리마다 끊어 쓴 수.
compare-contents = 내용을 비교하는 중… { $done }/{ $of }
compare-planning = 할 일을 모으는 중…
compare-syncing = 동기화하는 중… { $percent }%
compare-queued = 앞선 작업이 끝나기를 기다리는 중…
compare-paused = 동기화가 일시정지되어 있습니다
compare-waiting = 주 창의 작업 패널에서 답을 기다리고 있습니다
compare-away = 연결이 돌아오기를 기다리는 중…
compare-stopped = 비교를 중지했습니다
compare-alike = 두 폴더가 같습니다
compare-empty = 두 폴더가 모두 비어 있습니다
compare-none-shown = 고른 종류에 드는 항목이 없습니다

compare-refused-same = 양쪽이 같은 폴더입니다
compare-refused-inside = 한 폴더가 다른 폴더 안에 있어 비교할 수 없습니다
compare-refused-place = 디스크에 있는 폴더만 비교할 수 있습니다
# $count: 세 자리마다 끊어 쓴 수.
compare-refused-many = 항목이 { $count }개를 넘어 한 번에 비교할 수 없습니다
compare-refused-left = 왼쪽 폴더를 읽지 못했습니다: { $reason }
compare-refused-right = 오른쪽 폴더를 읽지 못했습니다: { $reason }

## 아래쪽의 합계

# $count: 세 자리마다 끊어 쓴 수, $size: 용량.
compare-sum-to-right = 오른쪽으로 { $count }개 ({ $size })
compare-sum-to-left = 왼쪽으로 { $count }개 ({ $size })
compare-sum-delete = 삭제 { $count }개
compare-sum-choose = 골라야 할 것 { $count }개
compare-sum-none = 할 일이 없습니다

## 잠깐 뜨는 말

compare-choices-gone = 직접 고른 { $count }개는 다시 동기화 방식을 따릅니다
compare-choices-lost = 그사이 달라진 { $count }개는 직접 고른 것이 풀렸습니다
compare-done = 동기화를 마쳤습니다
compare-failed = { $count }개를 처리하지 못했습니다. 까닭은 작업 패널에 있습니다.
compare-cancelled = 동기화를 중지했습니다
compare-not-possible = 고른 항목에는 할 수 없는 일입니다

## 동기화하기 전에 묻는 말

compare-ask = 동기화할까요?
compare-ask-delete = 동기화하면서 { $count }개를 삭제할까요?
compare-ask-delete-left = 왼쪽에서 { $count }개를 삭제합니다.
compare-ask-delete-right = 오른쪽에서 { $count }개를 삭제합니다.
compare-ask-most-left = 왼쪽에 있는 것의 절반이 넘습니다. 두 폴더를 맞게 골랐는지 확인하세요.
compare-ask-most-right = 오른쪽에 있는 것의 절반이 넘습니다. 두 폴더를 맞게 골랐는지 확인하세요.
compare-ask-for-good = 삭제하거나 새것으로 바꾸는 { $count }개는 휴지통에 남지 않아 되돌릴 수 없습니다.
compare-ask-no-trash = 휴지통이 없는 디스크라서 삭제하거나 새것으로 바꾸는 { $count }개를 되돌릴 수 없습니다.
compare-ask-kept = 삭제한 것과 바뀐 옛 파일은 휴지통에 남아 되돌릴 수 있습니다.
compare-ask-hidden = 지금 표에 보이지 않는 { $count }개도 들어 있습니다.
