# 압축 파일을 폴더처럼 여는 일 (ARC). 압축 파일 안에서 할 수 없는 일은 trash.ftl의 shell-blocked.

# 암호를 묻는 창. $name: 압축 파일 이름.
archive-password = 압축 파일 ‘{ $name }’의 암호를 입력하세요.
# 바꾸기가 읽을 PDF나 문서가 잠겨 있을 때. $name: 파일 이름.
document-password = 문서 ‘{ $name }’의 암호를 입력하세요.
# 이름은 압축 파일이지만 이 앱이 읽지 못하는 파일. $name: 파일 이름.
archive-not-read = ‘{ $name }’은(는) 여기서 열 수 없는 파일이라 연결된 프로그램으로 엽니다
# 압축 파일로 열어 달라고 했는데 그렇게 읽을 수 없는 파일. $name: 파일 이름.
archive-not-one = ‘{ $name }’은(는) 여기서 열 수 있는 압축 파일이 아닙니다
# 압축 파일의 목록을 아직 읽는 동안 그 안을 고치려 했을 때.
archive-still-read = 압축 파일을 아직 읽고 있어 안을 고칠 수 없습니다
# 압축 파일 안의 항목을 창 밖으로 끌고 나갔을 때 한 번 뜬다.
archive-items-stay = 압축 파일 안의 항목은 창 밖으로 끌 수 없습니다. 먼저 폴더로 복사하세요.

## 압축 풀기 (ARC-05)

# 메뉴의 항목. $name: 새 폴더의 이름(압축 파일 이름에서).
unpack-into = ‘{ $name }’ 폴더에 풀기
# 압축 파일을 여럿 골랐을 때.
unpack-into-each = 압축 파일마다 새 폴더에 풀기
unpack-looking = 압축 파일을 살펴보는 중…
unpack-no-archive = 풀 수 있는 압축 파일만 선택해 주세요
unpack-nothing = 압축 파일이 비어 있습니다

## 압축 파일 안의 파일이 열면 실행되는 것일 때 먼저 묻는 창 (words::open_program). $name: 파일 이름.

open-program-title = 실행되는 파일
open-program = ‘{ $name }’을(를) 열까요?
open-program-detail = 열면 프로그램이 실행됩니다. 믿을 수 있는 곳에서 받은 파일만 여세요. 다른 파일이 함께 필요한 프로그램이면 먼저 모두 폴더로 복사하세요.
open-program-button = 열기
