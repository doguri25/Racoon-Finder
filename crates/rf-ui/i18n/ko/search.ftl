# 찾기 창과 찾은 것의 목록 (FIND-02~04): 칸에 적을 수 있는 말, 틀린 칸의 까닭, 목록 위의 띠에 보이는 조건.
# 창의 칸 이름과 단추는 ui.ftl에 있다.

## 칸에 적는 말. 쉼표로 여러 말을 잇는다. 어느 언어에서나 영어(10 MB, today, 7 days)도 읽는다.

search-word-bytes = 바이트
search-word-today = 오늘
search-word-yesterday = 어제
# 7일 전: 뒤에 붙는 말.
search-word-ago = 전
search-word-days = 일
search-word-weeks = 주, 주일
search-word-months = 개월, 달
search-word-years = 년
# 2026년 12월 1일: 날짜의 숫자 뒤에 오는 말.
search-word-date-marks = 년, 월, 일

## 찾기 창

# $folder: 찾기 시작할 폴더의 이름.
search-place = { $folder }부터 그 아래 폴더까지
# $field: 틀린 칸, $problem: 까닭.
search-wrong-pattern =
    { $field ->
        [name] 이름
        [content] 내용
       *[excluded] 제외할 폴더
    }: { $problem }
search-wrong-size = 크기는 500 KB나 10 MB처럼 적어 주세요
search-wrong-size-order = 최소 크기가 최대 크기보다 큽니다
search-wrong-date = 날짜는 2026-12-01, 2026-12, 오늘, 7일 전처럼 적어 주세요
search-wrong-date-order = 처음 날짜가 마지막 날짜보다 늦습니다
search-wrong-depth = 깊이는 0, 1, 2처럼 숫자로 적어 주세요. 비우면 모든 하위 폴더에서 찾습니다
search-wrong-folder = 폴더에는 크기와 내용이 없습니다. 종류를 바꾸거나 두 칸을 비워 주세요
search-nothing = 이름이나 다른 조건을 하나 이상 적어 주세요
# 라벨을 고르는 메뉴. 그 아래에 일곱 라벨의 이름이 온다.
search-label-any = 상관없음
search-label-some = 라벨 있음

## 찾은 것의 목록

# 목록 위의 띠. $what: 조건을 쉼표로 이은 것.
search-title = 찾기: { $what }
search-part-content = 내용 “{ $text }”
# $name: 라벨의 이름. 태그는 하나마다 따로 적는다.
search-part-label = 라벨 { $name }
search-part-labels = 라벨 있음
search-part-tag = 태그 { $name }
search-part-size-from = { $size } 이상
search-part-size-to = { $size } 이하
search-part-size-between = { $min }~{ $max }
# $by: 어느 날짜인지, $when: 날짜나 범위.
search-part-time =
    { $by ->
        [created] 만든 날짜
       *[modified] 수정한 날짜
    } { $when }
search-part-from = { $day }부터
search-part-until = { $day }까지
search-part-between = { $from }~{ $until }
search-part-depth =
    { $depth ->
        [0] 하위 폴더 빼고
       *[other] { $depth }단계 아래까지
    }
search-part-excluded = { $names } 폴더 빼고
