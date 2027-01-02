# 여러 항목의 이름을 한꺼번에 바꾸는 창 (REN-01~06): 규칙의 종류와 칸, 변수, 새 이름을 쓸 수 없는 까닭.
# 창의 단추와 표의 머리글은 ui.ftl에 있다.

# 창의 제목 옆: 고른 항목의 수.
batch-items = { $count }개 항목

## 규칙의 종류

batch-kind-name = 새 이름 짓기
batch-kind-replace = 찾아 바꾸기
batch-kind-number = 번호 붙이기
batch-kind-insert = 글자 넣기
batch-kind-remove = 글자 지우기
batch-kind-case = 대소문자 바꾸기
batch-kind-extension = 확장자 바꾸기
batch-kind-tidy = 공백과 기호 정리
batch-kind-compose = 풀어진 이름 합치기

## 규칙 목록에서 종류 옆에 보이는 요약

batch-says-replace = “{ $find }” → “{ $with }”
batch-says-delete = “{ $find }” 지우기
batch-says-text = “{ $text }”
batch-says-number = { $first }, { $second }, …
# $from: 몇째 글자부터, $count: 몇 글자.
batch-says-remove =
    { $end ->
        [back] 뒤에서 { $from }번째부터 { $count }글자
       *[front] 앞에서 { $from }번째부터 { $count }글자
    }
batch-says-no-extension = 확장자 없애기
batch-says-nothing = 아직 비어 있음

## 칸의 이름

batch-field-text = 새 이름
batch-field-inserted = 넣을 글자
batch-field-find = 찾을 글자
batch-field-with = 바꿀 글자
batch-field-part = 적용할 곳
batch-field-start = 첫 번호
batch-field-step = 간격
batch-field-digits = 자릿수
batch-field-between = 사이 글자
batch-field-place = 넣을 곳
batch-field-at = 글자 수
batch-field-back = 세는 방향
batch-field-from = 시작 위치
batch-field-count = 글자 수
batch-field-letters = 쓰는 방법
batch-field-extension = 확장자

batch-hint-text = 예: 제주 {"{"}n:001{"}"}
batch-hint-with = 비우면 지웁니다
batch-hint-extension = 예: jpg (비우면 없앱니다)

## 상자

batch-box-regex = 정규식
batch-box-match-case = 대소문자 구분
batch-box-first-only = 이름마다 처음 하나만
batch-box-per-folder = 폴더마다 처음부터
batch-box-spaces = 겹친 공백과 양 끝의 공백
batch-box-signs = 쓸 수 없는 기호를 _로

## 고르는 것

batch-part-stem = 이름
batch-part-extension = 확장자
batch-part-whole = 전체
batch-place-front = 앞
batch-place-back = 뒤
batch-place-at = 중간
batch-end-front = 앞에서
batch-end-back = 뒤에서
batch-letters-lower = 소문자
batch-letters-upper = 대문자
batch-letters-title = 단어마다
batch-letters-sentence = 첫 글자만

## 변수

batch-variable-name = 지금 이름
batch-variable-ext = 지금 확장자
batch-variable-parent = 들어 있는 폴더
batch-variable-n = 번호
batch-variable-modified = 수정한 날짜
batch-variable-created = 만든 날짜
batch-variable-taken = 찍은 날짜
batch-variable-camera = 카메라
batch-variable-width = 너비(픽셀)
batch-variable-height = 높이(픽셀)
batch-variable-title = 곡 제목
batch-variable-artist = 음악가
batch-variable-album = 앨범
batch-variable-track = 곡 번호

## 따를 수 없는 규칙

# $number: 몇 번째 규칙인지, $why: 까닭.
batch-wrong = 규칙 { $number }: { $why }
batch-wrong-number = { $field }에는 { $least }부터 { $most }까지의 숫자를 적어 주세요
batch-wrong-pattern = 정규식을 읽을 수 없습니다
batch-wrong-complex = 정규식이 너무 복잡합니다
batch-wrong-long = 글자가 너무 많습니다
batch-wrong-group = 정규식에 { $group } 묶음이 없습니다
batch-wrong-brace = 중괄호의 짝이 맞지 않습니다. 중괄호 자체는 두 번 겹쳐 적습니다
batch-wrong-variable = { $name } 변수는 없습니다
batch-wrong-format = { $name } 변수의 형식을 읽을 수 없습니다

## 표의 줄 끝에 보이는 말

batch-row-twice = 같은 새 이름이 둘 이상
batch-row-taken = 이미 있는 이름
batch-row-empty = 빈 이름
batch-row-dots = 쓸 수 없는 이름
batch-row-long = 너무 긴 이름
# $name: 변수의 뜻(찍은 날짜).
batch-row-lacks = { $name } 없음
batch-row-not-text = 읽을 수 없는 이름
batch-row-reading = 읽는 중

## 표 아래의 말

batch-sum-changes = { $count }개의 이름이 바뀝니다
batch-sum-lacks = 값이 없는 { $count }개는 그대로 둡니다
batch-sum-reading = 파일 { $count }개를 읽는 중입니다
batch-sum-troubles = { $count }개는 새 이름을 쓸 수 없습니다
batch-sum-nothing = 바뀌는 이름이 없습니다
batch-sum-no-rules = 규칙을 하나 이상 더해 주세요
batch-sum-looking = 폴더에 같은 이름이 있는지 살펴보는 중입니다
batch-sum-failed = 새 이름을 계산하지 못했습니다. 적용을 누르면 다시 계산합니다

## 제안된 이름

# $key: 줄의 이름을 고치는 키(F2).
batch-given = 제안된 이름을 쓰는 동안 규칙은 쓰이지 않습니다. 줄을 두 번 누르거나 { $key } 키를 누르면 이름을 고칠 수 있습니다

## 프리셋

batch-preset-last = 지난번에 쓴 규칙
batch-preset-keep = 지금 규칙을 프리셋으로 저장…
batch-preset-forget = 프리셋 지우기
batch-preset-title = 프리셋 저장
batch-preset-taken = 같은 이름의 프리셋이 이미 있습니다
batch-preset-full = 프리셋은 { $most }개까지 저장할 수 있습니다
