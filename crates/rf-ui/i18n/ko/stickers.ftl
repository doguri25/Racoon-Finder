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
