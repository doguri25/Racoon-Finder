# 중복 파일을 찾는 창 (DUP-01~03). 단추와 표의 머리글은 ui.ftl에 있다.

dups-window-failed = 중복 파일을 찾는 창을 열지 못했습니다
dups-window-title = 중복 파일 찾기 - { $app }
dups-only-disks = 디스크에 있는 폴더에서만 중복 파일을 찾을 수 있습니다

## 찾는 조건

dups-least-none = 빈 파일도 찾기
dups-least-empty = 빈 파일 빼기
# $size: 용량.
dups-least-size = { $size } 이상만

## 진행과 결과

dups-begin = 찾기를 누르면 고른 폴더에서 같은 파일을 찾습니다
dups-no-folder = 찾아볼 폴더를 더하세요
# $count: 세 자리마다 끊어 쓴 수.
dups-reading = 폴더를 읽는 중… { $count }개
# $done, $of: 세 자리마다 끊어 쓴 수.
dups-comparing = 내용을 비교하는 중… { $done }/{ $of }
dups-stopped = 찾기를 중지했습니다
dups-none = 같은 파일이 없습니다
dups-none-left = 남은 중복 파일이 없습니다
dups-refused-place = { $folder }: 디스크에 있는 폴더가 아니라서 찾을 수 없습니다
dups-refused-trash = { $folder }: 휴지통에서는 중복 파일을 찾지 않습니다
# $count: 세 자리마다 끊어 쓴 수.
dups-refused-many = 항목이 { $count }개를 넘어 한 번에 찾을 수 없습니다
dups-refused-folder = { $folder } 폴더를 읽지 못했습니다: { $reason }

## 표

# $count: 파일의 수, $size: 파일 하나의 용량, $spare: 하나만 남기면 줄어드는 용량.
dups-head-content = { $count }개 · 하나에 { $size } · { $spare } 줄일 수 있음
dups-head-name-and-size = { $name } · { $count }개 · 하나에 { $size } · { $spare } 줄일 수 있음
dups-head-name = { $name } · { $count }개
# 화면 낭독기가 묶음의 줄에서 읽는 말. $of: 묶음에 있는 파일의 수.
dups-head-going = { $of }개 가운데 { $count }개 고름
# $count: 같은 파일의 다른 이름(하드 링크)의 수.
dups-other-names = 다른 이름 { $count }개

## 아래쪽

dups-sum = 묶음 { $groups }개, 파일 { $files }개 · { $size } 줄일 수 있음
dups-sum-going = { $count }개 고름 · { $size }
dups-gathering = 할 일을 모으는 중…
dups-trashing = 휴지통으로 보내는 중… { $percent }%
dups-linking = 하드 링크로 바꾸는 중… { $percent }%
dups-moving = 옮기는 중… { $percent }%
dups-queued = 앞선 작업이 끝나기를 기다리는 중…
dups-paused = 작업이 일시정지되어 있습니다
dups-waiting = 주 창의 작업 패널에서 답을 기다리고 있습니다
dups-away = 연결이 돌아오기를 기다리는 중…

## 살펴보지 못한 것

dups-missed-folders = 읽지 못한 폴더 { $count }개
dups-missed-files = 읽지 못한 파일 { $count }개
dups-missed-changing = 찾는 동안 바뀐 파일 { $count }개
dups-missed-online = 온라인에만 있어 비교하지 않은 파일 { $count }개
dups-missed-one = { $place }: { $reason }

## 메뉴

dups-keep-oldest = 가장 오래된 것만 남기기
dups-keep-newest = 가장 최근 것만 남기기
dups-keep-shortest = 경로가 가장 짧은 것만 남기기
dups-keep-in = ‘{ $folder }’에 있는 것만 남기기
dups-keep-all = 고른 것 모두 풀기
dups-menu-choose = 고르기
dups-menu-let = 고르기 풀기
dups-menu-alone = 묶음에서 이것만 남기기
dups-menu-show = 패널에서 보기

## 잠깐 뜨는 말

dups-one-stays = 묶음마다 하나는 남겨야 합니다
dups-chosen = { $count }개를 골랐습니다
dups-chosen-none = 이 규칙으로 고를 파일이 없습니다
dups-nothing-to-do = 먼저 정리할 파일을 고르세요
dups-no-trash = 고른 파일이 휴지통이 없는 디스크에 있어 휴지통으로 보낼 수 없습니다
dups-no-links = 휴지통이 있는 디스크에서, 같은 디스크에 남는 파일이 있을 때만 하드 링크로 바꿀 수 있습니다
dups-all-there = 고른 파일이 모두 이미 그 폴더에 있습니다
dups-busy = 찾기나 작업이 끝난 뒤에 폴더를 더할 수 있습니다
dups-asked = 폴더를 더하려면 먼저 질문에 답하세요
dups-done = 모두 처리했습니다
dups-failed = { $count }개를 처리하지 못했습니다. 까닭은 작업 패널에 있습니다.
dups-cancelled = 작업을 중지했습니다

## 시작하기 전에 묻는 말

dups-ask-trash = { $count }개({ $size })를 휴지통으로 보낼까요?
dups-ask-trash-says = 묶음마다 하나는 남습니다. 자리는 휴지통을 비우면 늘어납니다.
dups-ask-trash-go = 휴지통으로 보내기
dups-ask-link = { $count }개({ $size })를 하드 링크로 바꿀까요?
dups-ask-link-says = 이름은 그대로 있고 내용은 남는 파일과 하나가 됩니다. 한쪽을 고치면 다른 쪽도 바뀝니다. 원래 파일은 휴지통으로 가므로 자리는 휴지통을 비우면 늘어납니다.
dups-ask-link-go = 하드 링크로 바꾸기
dups-ask-move = { $count }개({ $size })를 ‘{ $folder }’ 폴더로 옮길까요?
dups-ask-move-says = 묶음마다 하나는 제자리에 남습니다. 이름이 겹치면 번호를 붙입니다.
dups-ask-move-go = 옮기기
dups-ask-not-compared = 내용을 비교하지 않고 찾은 파일입니다. 이름이 같아도 내용은 다를 수 있습니다.
dups-ask-left = 휴지통이 없는 디스크에 있는 { $count }개는 그대로 둡니다.
dups-ask-left-link = 하드 링크로 바꿀 수 없는 { $count }개는 그대로 둡니다. 같은 디스크에 남는 파일이 있고 휴지통이 있어야 합니다.
dups-ask-left-move = 이미 그 폴더에 있는 { $count }개는 그대로 둡니다.
