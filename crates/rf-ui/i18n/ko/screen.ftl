# 이름이나 키가 들어가는 창의 말: Rust가 만들어(words.rs) 창의 속성이나 모델의 칸으로 준다.
# 인자가 없는 창의 말은 ui.ftl(`Tr`)에 있다.

# 경로 조각 뒤의 ›: 그 폴더의 하위 폴더 목록을 연다. $name: 그 조각의 이름.
crumb-subfolders = ‘{ $name }’ 하위 폴더
# 줄 앞 체크박스의 이름(화면 읽기 프로그램). $name: 줄의 이름.
row-select = { $name } 선택
# Finder가 단 태그(화면 읽기 프로그램). $names: 태그의 이름들(빨강, 여행).
row-tags = 태그: { $names }
# 빠른 보기 아래의 안내. $key: 빠른 보기를 닫는 키(Space).
quick-look-hint = ← → 이전·다음 파일 · { $key } 닫기
# 소리와 동영상에서. $play: 재생·일시 정지 키, $back과 $ahead: 앞뒤로 가는 키, $seconds: 한 번에 가는 초.
quick-look-player-hint = { $play } 재생·일시 정지 · { $back } { $ahead } { $seconds }초 이동 · ← → 이전·다음 파일 · { $key } 닫기
# 작업 패널의 최근 완료 머리. $count: 끝난 작업의 수.
job-panel-recent-head = 최근 완료 { $count }개
