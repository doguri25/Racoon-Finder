# 압축 파일 만들기 (ARC-03): 메뉴의 항목, 창이 아직 만들 수 없는 까닭. 창의 칸 이름과 단추는 ui.ftl에 있다.

# 묻지 않고 만드는 메뉴 항목. $name: 만들 압축 파일의 이름, $format: 그 이름의 끝(zip, 7z, tar, tar.gz…).
pack-into =
    { $format ->
        [zip] ‘{ $name }’으로 압축
       *[other] ‘{ $name }’로 압축
    }
# 여러 항목이 든 곳에 이름이 없을 때(드라이브의 맨 위) 압축 파일의 이름. 끝은 뒤에 붙는다.
pack-no-name = 압축 파일
pack-nothing = 압축할 항목을 선택해 주세요

## 창이 아직 만들 수 없는 까닭. 단추 위에 한 줄로 보인다.

# 바꾸기 (CONV): 바꿀 것이 없을 때, 그리고 쪽이나 암호를 묻는 창의 단추가 꺼진 까닭.
convert-nothing = 바꿀 수 있는 파일을 선택해 주세요
# 도구 모음의 ‘파일 바꾸기’: 선택한 파일이 없이 눌렀을 때, 그리고 끌어 온 것이나 선택한 것을 바꿀 수 없는 까닭.
convert-how = 바꿀 파일을 선택하고 누르거나, 파일을 ‘파일 바꾸기’ 버튼에 끌어 놓으세요
convert-not-here = 휴지통과 내 PC의 항목은 바꿀 수 없습니다
convert-not-files = 파일만 바꿀 수 있습니다: 폴더나 링크는 빼 주세요
convert-in-archive = 압축 파일 안의 항목은 먼저 풀어야 바꿀 수 있습니다
convert-not-kind = 그림, PDF, HWP·HWPX·DOCX·PPTX·XLSX·CSV, 소리, 동영상만 바꿀 수 있습니다
convert-mixed = 종류가 달라서 함께 바꿀 수 있는 형식이 없습니다
convert-wrong-no-pages = 뽑을 쪽을 적어 주세요
convert-wrong-pages = 쪽은 ‘1-3, 5’처럼 적어 주세요
convert-wrong-no-password = 걸 암호를 적어 주세요
# 바꾼 파일의 이름에서 원래 이름의 뒤에 붙는 말. 확장자는 그 뒤에 온다: ‘보고서_쪽 1-3,5.pdf’, ‘사진 외 4개.pdf’.
# $pages: 적은 쪽, $count: 첫 파일 말고 몇 개를 더 묶었는지.
convert-name-smaller = _줄임
convert-name-table = _엑셀용
convert-name-pages = _쪽 { $pages }
convert-name-locked = _암호
convert-name-unlocked = _암호 해제
convert-name-more = 외 { $count }개
pack-wrong-no-name = 압축 파일의 이름을 적어 주세요
# 지난번에 끝내지 못한 압축을 다시 할 때. 암호는 어디에도 적어 두지 않는다.
pack-wrong-no-password = 암호를 걸던 압축 파일이므로 암호를 다시 적어 주세요
pack-wrong-password-once = 확인 칸에 암호를 한 번 더 적어 주세요
pack-wrong-passwords-differ = 두 암호가 서로 다릅니다
pack-wrong-no-piece = 한 조각의 크기를 적어 주세요
pack-wrong-piece = 한 조각의 크기는 50이나 { $size }처럼 1 MB 이상으로 적어 주세요

## 고를 압축 수준이 없는 형식

pack-only-stores = TAR는 줄이지 않고 하나로 묶기만 합니다
pack-one-strength = TAR.ZST는 한 가지 수준으로만 압축합니다
