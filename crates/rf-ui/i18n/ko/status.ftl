# 패널의 상태 줄 (NAV-12): 고른 것, 항목 수, 거르기, 남은 공간. 조각을 " · "로 잇는다.

# 파일 속의 값으로 정렬하려고 폴더의 파일을 읽는 동안. $read / $of: 읽은 파일 / 읽을 파일.
status-reading = 파일 정보를 읽는 중 { $read }/{ $of }
status-selected = { $count }개 선택
# $size: 고른 파일의 크기를 더한 것.
status-size = 크기 { $size }
# 고른 것이 폴더뿐일 때.
status-folders = 폴더 { $count }개
# 파일과 함께 고른 폴더.
status-plus-folders = +폴더 { $count }개
status-items = 항목 { $count }개
# $filter: 거르기 글(끝을 줄였을 수 있다), $shown / $of: 보이는 항목 / 모든 항목.
status-filter = 거르기: { $filter } · { $shown }/{ $of }
# 거르기 칸의 글이 올바른 패턴이 아니어서 아무것도 거르지 않을 때. why는 notices.ftl의 pattern-*.
status-filter-wrong = 거르기: { $filter } · { $why }
# $free: 크기(내림).
status-free = 남은 공간 { $free }
