# 폴더 아래의 모든 항목을 모은 목록 (FIND): 목록 위의 띠, 빈 목록, 그 목록에서 하지 않는 일.

## 띠: 무엇을 모았는지 (words::deep_title).

deep-title-files = 하위 파일 모아 보기
deep-title-items = 하위 항목 모아 보기
deep-title-by-folder = 폴더별로 묶은 하위 파일
# 탭과 방문 기록 메뉴의 이름. $name: 폴더 이름.
deep-place-flat = { $name } (하위 폴더까지)
deep-place-search = { $name } (찾기)
# 경로 열: 목록의 폴더에 바로 든 항목.
deep-here = 이 폴더

## 띠: 몇 개인지와 얼마나 읽었는지. 조각을 " · "로 잇는다 (words::deep_note).

deep-found = { $count }개
# 폴더를 읽는 중.
deep-going = 폴더 { $count }개 확인 중…
# 사용자가 멈췄을 때.
deep-stopped = 폴더 { $count }개까지 확인하고 멈춤
# $count: 목록 하나에 담는 가장 많은 수.
deep-limited = { $count }개까지만 보여 줍니다
# 폴더별로 묶었을 때: 앞의 수는 파일만 센 것이다.
deep-limited-folders = 폴더까지 세어 { $count }개까지만 보여 줍니다
deep-unread-folders = 읽지 못한 폴더 { $count }개
deep-unread-files = 읽지 못한 파일 { $count }개

## 행이 없을 때

deep-empty-going = 하위 폴더를 확인하는 중…
deep-empty-files = 하위 폴더에도 파일이 없습니다
deep-empty-items = 하위 항목이 없습니다
deep-empty-search = 조건에 맞는 항목이 없습니다

## 하지 않는 일

# $key: 위로의 키.
deep-blocked =
    하위 폴더까지 모은 목록에는 { $what ->
        [new_folder] 새 폴더를 만들
        [new_file] 새 파일을 만들
       *[paste] 붙여넣을
    } 수 없습니다. 위로({ $key })를 누르면 폴더로 돌아갑니다

# $name: 항목의 이름, $key: 숨김 파일 보기의 키.
location-hidden = ‘{ $name }’은(는) 숨김 항목이라 폴더의 목록에 보이지 않습니다. 숨김 파일 보기({ $key })를 켜면 보입니다
# 시스템이 보호하는 항목은 숨김 파일 보기를 켜도 보이지 않는다.
location-protected = ‘{ $name }’은(는) 시스템이 보호하는 항목이라 폴더의 목록에 보이지 않습니다
