# 색 라벨과 태그 (META).

## 라벨의 이름: 사용자가 이름을 붙이지 않은 라벨은 색으로 부른다.

label-red = 빨강
label-orange = 주황
label-yellow = 노랑
label-green = 초록
label-blue = 파랑
label-purple = 보라
label-gray = 회색

## 라벨과 태그로 거르기: 거르기 칸 옆의 칩과 상태 줄, 메뉴. $name: 라벨이나 태그의 이름.

filter-chip-any = 라벨·태그 있음
filter-chip-label = 라벨 { $name }
filter-chip-tag = 태그 { $name }
# 화면 읽기 프로그램이 칩을 읽는 말. $ko-to: 이름을 읽을 때 ㄹ이 아닌 받침으로 끝나면 yes, 아니면 no.
filter-says-any = 라벨이나 태그가 있는 것만 보는 중
filter-says-label =
    라벨 { $name }{ $ko-to ->
        [yes] 으로
       *[no] 로
    } 거르는 중
filter-says-tag =
    태그 { $name }{ $ko-to ->
        [yes] 으로
       *[no] 로
    } 거르는 중
# 칩의 × 단추.
filter-drop-any = 라벨·태그 있는 것만 보기 끄기
filter-drop-label = 라벨 { $name } 거르기 끄기
filter-drop-tag = 태그 { $name } 거르기 끄기
# 메뉴의 라벨이나 태그 하나. $count: 이 폴더에서 그것이 있는 항목 수.
filter-menu-item = { $name } ({ $count })

## 붙이고 떼기

# 자리가 없어 붙이지 못한 항목이 있을 때. $count: 그대로 둔 항목 수. $items: 붙일 수 있는 항목의 한도. $tags: 한 항목의 태그 한도. $kinds: 태그 종류의 한도.
labels-over = 라벨이나 태그는 항목 { $items }개까지 붙일 수 있어 항목 { $count }개는 그대로 두었습니다
tags-over = 태그는 항목 { $items }개까지, 항목마다 { $tags }개, 모두 { $kinds }가지까지 붙일 수 있어 항목 { $count }개는 그대로 두었습니다

# Ctrl+Z나 Ctrl+Y를 눌렀는데 앞서 시킨 라벨이나 태그의 일이 아직 끝나지 않았을 때.
stickers-busy = 라벨이나 태그를 바꾸는 중이니 끝난 뒤에 다시 해 보세요

## 태그 달기 창 (META-02)

# 화면 읽기 프로그램이 칩을 읽는 말. 모든 항목에 있는 태그는 filter-chip-tag.
tag-says-some = 태그 { $name }, 일부 항목에만 있음
tag-says-taken = 태그 { $name }, 뗌
# 친 글이 태그가 되지 못하는 까닭. $most: 한도.
tag-too-long = 태그는 { $most }자까지 쓸 수 있습니다
tag-too-many = 태그는 항목마다 { $most }개까지 붙일 수 있습니다

## 라벨 이름 바꾸기 창

# 화면 읽기 프로그램이 이름 칸을 읽는 말. $name: 라벨의 색.
label-field = { $name } 라벨의 이름
label-name-too-long = 라벨의 이름은 { $most }자까지 쓸 수 있습니다
