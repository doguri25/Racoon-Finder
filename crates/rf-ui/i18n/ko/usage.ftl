# 디스크 사용량을 보는 창. 단추와 목록의 머리글은 ui.ftl에 있다.

usage-window-failed = 디스크 사용량 창을 열지 못했습니다
# $folder: 세는 폴더나 드라이브의 이름.
usage-window-title = 디스크 사용량: { $folder } - { $app }
usage-only-disks = 디스크에 있는 폴더만 사용량을 볼 수 있습니다

## 진행

# $files: 세 자리마다 끊어 쓴 수, $size: 지금까지 찾은 용량.
usage-counting = 세는 중… 파일 { $files }개, { $size }
usage-entering = ‘{ $name }’ 폴더를 읽는 중…
# 너무 깊어 아직 세지 않은 폴더에 들어갈 때.
usage-counting-first = ‘{ $name }’ 폴더를 세는 중… 파일 { $files }개, { $size }
usage-stopped = 세기를 중지했습니다. 그때까지 찾은 것만 보입니다.
usage-failed = 끝까지 세지 못했습니다

## 네모를 그릴 것이 없을 때

usage-begun = 세는 중입니다
usage-stopped-at-once = 세기를 중지했습니다
usage-empty = 빈 폴더입니다
usage-no-bytes = 자리를 차지하는 파일이 없습니다
# 빼거나 읽지 못한 것이 있고, 나머지는 자리를 차지하지 않을 때.
usage-unknown = 이 폴더에 얼마나 들어 있는지 알 수 없습니다
usage-folder-unreadable = 이 폴더를 읽지 못했습니다: { $reason }
usage-folder-online = 온라인에만 있는 폴더라 들어가 보지 않았습니다

## 아래쪽. 여럿이면 " · "로 잇는다.

usage-sum = { $size } · 파일 { $files }개, 폴더 { $folders }개
usage-changed = 내용이 바뀌었습니다
# 드라이브 전체를 셌을 때. $used: 시스템이 말하는 사용 중인 용량, $found: 찾은 파일의 용량.
usage-found = 사용 중 { $used } 가운데 { $found }를 찾았습니다
# 이름이 여럿인 파일(하드 링크)은 이름마다 세고, 온라인 전용 파일은 내려받지 않아도 센다.
usage-found-more = 사용 중 { $used }보다 많은 { $found }를 찾았습니다(하드 링크와 온라인 전용 파일도 셉니다)
# $count: 세 자리마다 끊어 쓴 수.
usage-unreadable = 읽지 못한 폴더 { $count }개
usage-online = 아직 내려받지 않아 뺀 폴더 { $count }개
usage-elsewhere = 다른 드라이브라서 뺀 폴더 { $count }개

## 목록과 네모

# 다 세지 못한 크기: 1.2 GB+
usage-size-more = { $size }+
# 같은 것을 화면 낭독기가 읽는 말.
usage-size-at-least = { $size } 이상
usage-size-unknown = 알 수 없음
usage-share-small = 1% 미만
# $count: 세 자리마다 끊어 쓴 수.
usage-rest = 그 밖 { $count }개
# 화면 낭독기가 줄 하나에서 읽는 말. $share: 들어 있는 폴더에서 차지하는 비율(12%), $kind: 아래의 종류 하나.
usage-row-file = { $name }, { $size }, { $share }, { $kind }
usage-row-folder = { $name } 폴더, { $size }, { $share }, 가장 많은 것은 { $kind }
# 크기가 있는 파일이 없는 폴더.
usage-row-bare = { $name } 폴더, { $size }, { $share }
usage-row-online = { $name } 폴더, 온라인에만 있어 세지 않음

## 종류. 네모의 색과 그 설명. 폴더의 종류는 그 안에서 가장 많은 자리를 차지하는 것이다.

usage-kind-folder = 폴더
usage-kind-picture = 그림
usage-kind-video = 동영상
usage-kind-sound = 소리
usage-kind-document = 문서
usage-kind-code = 코드
usage-kind-archive = 압축 파일
usage-kind-other = 그 밖의 파일

## 메뉴

usage-menu-show = 패널에서 보기
