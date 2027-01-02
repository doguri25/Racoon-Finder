# 되돌리기: 알림의 되돌리기 단추와 작업 패널의 되돌리기 기록 (OPS-12).

## 알림

toast-undo = 되돌리기
toast-details = 자세히
undo-order = 나중에 한 작업이 있어 먼저 그 작업을 되돌려야 합니다
undo-busy = 되돌리기나 다시 실행이 진행 중입니다. 끝난 뒤에 다시 해 보세요
# 한꺼번에 만든 폴더를 되돌렸을 때 그사이 무엇이 들어간 폴더.
undo-folders-kept = 비어 있지 않은 폴더 { $count }개는 남겨 두었습니다

## 되돌리기 기록의 머리

history-head = 되돌리기 기록 { $count }개
history-undo-section = 되돌릴 수 있음 { $count }개
history-redo-section = 다시 실행할 수 있음 { $count }개

## 기록의 줄 (words::history_action): "머리: 한 일" 꼴로 보인다.

history-rename = 이름 바꾸기
history-compose = 풀어진 이름 합치기
history-move = 이동
history-copy = 복사
history-unpack = 압축 풀기
history-pack = 압축하기
history-convert = 바꾸기
history-to-trash = 휴지통으로
history-new-file = 새 파일
history-new-folder = 새 폴더
history-delete = 삭제
history-from-trash = 휴지통에서 꺼내기
history-sync = 폴더 동기화
history-hardlink = 하드 링크로 바꾼 파일
history-link = 링크 만들기
history-unlink = 링크 지우기
# 폴더 여럿을 만든 기록의 줄 전체.
undo-folders-made = 폴더 { $count }개 만들기
# 이 판이 모르는 기록의 줄 전체.
history-other = 작업
# 여러 항목.
history-items = { $count }개 항목

## 기록의 둘째 줄과 단추 (words::history_note, words::history_time)

history-missing-undo = 항목이 목록에 보이지 않아 되돌리지 못할 수 있습니다
history-missing-redo = 항목이 목록에 보이지 않아 다시 실행하지 못할 수 있습니다
history-changed-undo = 그 뒤에 항목이 바뀌어 되돌리지 못할 수 있습니다
history-changed-redo = 그 뒤에 항목이 바뀌어 다시 실행하지 못할 수 있습니다
history-next-undo = 다음에 되돌릴 작업
history-next-redo = 다음에 다시 실행할 작업
history-redo-first = 먼저 다시 실행할 작업이 있습니다
# 오늘이 아닌 날의 시각. $month, $day: 수, $time: 14:32.
history-time-day = { $month }월 { $day }일 { $time }
history-undo-button = 되돌리기
history-redo-button = 다시 실행
