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

## 라벨이나 태그의 목록: 그것이 있는 항목을 어느 폴더에 있든 모두 보인다. $kind: 라벨이면 label, 태그면 tag. $name: 그 이름. $count: 항목 수.

# 사이드바의 머리.
place-stickers = 라벨과 태그
worn-empty = { $kind ->
        [tag] 이 태그가 있는 항목이 없습니다. 파일이나 폴더를 여기에 끌어다 놓거나 메뉴의 ‘라벨과 태그’로 다세요
       *[label] 이 라벨이 있는 항목이 없습니다. 파일이나 폴더를 여기에 끌어다 놓거나 메뉴의 ‘라벨과 태그’로 붙이세요
    }
# 목록이나 사이드바의 줄에 끌어다 놓거나 붙여넣은 뒤.
worn-given = { $kind ->
        [tag] ‘{ $name }’ 태그를
       *[label] ‘{ $name }’ 라벨을
    } 항목 { $count }개에 붙였습니다
worn-has-them = 모두 이미 ‘{ $name }’ { $kind ->
        [tag] 태그가
       *[label] 라벨이
    } 있습니다
# 붙일 수 없는 것이 있었을 때. $left: 그 수.
worn-left-out = { $count ->
        [0] ‘{ $name }’ { $kind ->
            [tag] 태그를
           *[label] 라벨을
        } 새로 붙인 항목이 없습니다. { $left }개는 없거나 붙일 수 없는 항목입니다
       *[other] ‘{ $name }’ { $kind ->
            [tag] 태그를
           *[label] 라벨을
        } 항목 { $count }개에 붙였습니다. { $left }개는 없거나 붙일 수 없는 항목이라 건너뛰었습니다
    }
worn-taken-off = 항목 { $count }개에서 ‘{ $name }’ { $kind ->
        [tag] 태그를
       *[label] 라벨을
    } 뗐습니다. 원본은 그대로입니다
# 뗀 것 가운데 원본이 없는 항목이 있을 때.
worn-taken-off-gone = 항목 { $count }개에서 ‘{ $name }’ { $kind ->
        [tag] 태그를
       *[label] 라벨을
    } 뗐습니다
# 떼거나 이름을 바꾸려는데 그것이 있는 항목이 없을 때.
worn-by-none = ‘{ $name }’ { $kind ->
        [tag] 태그가
       *[label] 라벨이
    } 있는 항목이 없습니다
worn-nothing-gone = 이 목록에는 없어진 항목이 없습니다
# 원본을 휴지통으로 보낼 때, 고른 것 가운데 디스크가 없는 것이 있으면. $count: 그 수.
originals-left = 항목 { $count }개는 원본이 있는 드라이브나 서버에 연결되어 있지 않아 그대로 두었습니다

## 그 목록에서 할 수 없는 일 (나머지는 trash.ftl의 shell-blocked)

worn-deletes-nothing = { $kind ->
        [tag] 태그의
       *[label] 라벨의
    } 목록에서는 원본을 영구 삭제하지 않습니다. 원본이 있는 폴더에서 삭제하세요
worn-moves-nothing = { $kind ->
        [tag] 태그의 목록으로는 옮길 수 없습니다. 원본을 그대로 두고 태그를 달려면
       *[label] 라벨의 목록으로는 옮길 수 없습니다. 원본을 그대로 두고 라벨을 붙이려면
    } 붙여넣으세요

## 태그의 이름을 바꾸거나 모두에서 떼는 창

tag-rename-title = 태그 이름 바꾸기
tags-merge-title = 태그 합치기
# $to: 이미 있는 태그의 이름. $count: 그것이 있는 항목 수.
tags-merge = ‘{ $to }’ 태그가 이미 항목 { $count }개에 있습니다. ‘{ $from }’ 태그를 ‘{ $to }’ 태그에 합칠까요?
tags-merge-button = 합치기
worn-take-off-title = { $kind ->
        [tag] 태그
       *[label] 라벨
    } 모두 떼기
worn-take-off = 항목 { $count }개에서 ‘{ $name }’ { $kind ->
        [tag] 태그를
       *[label] 라벨을
    } 뗄까요? 원본은 그대로 있습니다
worn-take-off-button = 떼기
