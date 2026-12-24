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
