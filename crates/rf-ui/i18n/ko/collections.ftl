# 모음 (FIND-07): 여러 폴더의 항목을 옮기지 않고 한 목록으로 묶는다.

# 사이드바의 머리, 그리고 주소 칸에서 모음의 이름 앞에 온다(모음\사진).
place-collections = 모음

## 담기와 빼기. $name: 모음의 이름.

# $count: 담은 항목의 수.
collection-kept = ‘{ $name }’ 모음에 { $count }개를 담았습니다
collection-has-them = 이미 ‘{ $name }’ 모음에 있습니다
# 새로 담은 것은 없고, 일부는 이미 있고 일부는 담을 수 없을 때. $had: 이미 있던 수, $left: 담지 못한 수.
collection-none-new = ‘{ $name }’ 모음에 새로 담은 항목이 없습니다. { $had }개는 이미 있고 { $left }개는 없거나 담을 수 없는 항목입니다
# 원본이 없거나, 드라이브이거나, 이 앱이 다루지 못하는 경로를 끌어다 놓거나 붙여넣었을 때. $left: 담지 못한 수.
collection-left-out = { $count ->
        [0] ‘{ $name }’ 모음에 담을 항목이 없습니다. 디스크에 있는 파일과 폴더만 담을 수 있습니다
       *[other] ‘{ $name }’ 모음에 { $count }개를 담았습니다. { $left }개는 없거나 담을 수 없는 항목이라 건너뛰었습니다
    }
# $most: 모음 하나에 담을 수 있는 수, $all: 모든 모음에 담을 수 있는 수.
collection-full = { $count ->
        [0] ‘{ $name }’ 모음에 더 담을 수 없습니다. 모음 하나에 { $most }개, 모든 모음에 { $all }개까지 담습니다
       *[other] ‘{ $name }’ 모음에 { $count }개를 담고 { $left }개는 담지 못했습니다. 모음 하나에 { $most }개, 모든 모음에 { $all }개까지 담습니다
    }
collection-taken-out = ‘{ $name }’ 모음에서 { $count }개를 뺐습니다. 원본은 그대로입니다
# 뺀 것 가운데 원본이 없는 항목이 있을 때.
collection-taken-out-gone = ‘{ $name }’ 모음에서 { $count }개를 뺐습니다
collection-put-back = ‘{ $name }’ 모음에 { $count }개를 다시 담았습니다
# 되돌리거나 다시 실행하려는데 모음이 이미 그 모습일 때.
collection-changed-since = ‘{ $name }’ 모음이 그사이 바뀌어 되돌리거나 다시 실행할 것이 없습니다
collection-nothing-gone = 이 모음에는 없어진 항목이 없습니다

# 빈 모음의 목록 자리에 나온다.
collection-empty = 빈 모음입니다. 파일이나 폴더를 끌어다 놓거나 메뉴의 ‘모음에 담기’로 담으세요

## 만들기, 이름 바꾸기, 지우기

collection-new-title = 새 모음
# 새 모음의 이름 칸에 처음 들어 있는 이름. 이미 있으면 뒤에 번호가 붙는다.
collection-new-name = 새 모음
collection-rename-title = 모음 이름 바꾸기
collection-name-empty = 모음의 이름을 입력하세요
# $most: 쓸 수 있는 글자 수.
collection-name-long = 모음의 이름은 { $most }자까지 쓸 수 있습니다
collection-name-taken = 같은 이름의 모음이 이미 있습니다
# $most: 만들 수 있는 모음의 수.
collection-too-many = 모음은 { $most }개까지 만들 수 있습니다
collection-remove-title = 모음 지우기
# $count: 담긴 항목의 수.
collection-remove = { $count ->
        [0] ‘{ $name }’ 모음을 지울까요? 담긴 항목이 없습니다
       *[other] ‘{ $name }’ 모음을 지울까요? 담긴 항목 { $count }개의 원본은 그대로 있습니다
    }
collection-remove-button = 지우기

## 모음에서 할 수 없는 일 (나머지는 trash.ftl의 shell-blocked)

collection-deletes-nothing = 모음에서는 원본을 영구 삭제하지 않습니다. 원본이 있는 폴더에서 삭제하세요
collection-moves-nothing = 모음으로는 옮길 수 없습니다. 원본을 그대로 두고 담으려면 붙여넣으세요
collection-gone = 이 모음은 이제 없습니다
original-gone = 원본을 찾을 수 없습니다. 다른 앱이 옮겼거나 지웠을 수 있습니다
original-offline = 원본이 있는 드라이브나 서버에 연결되어 있지 않습니다. 연결한 다음 새로 고치세요

## 모음을 적어 두는 파일

collections-not-saved = 모음을 저장하지 못했습니다. 다음 실행 때 지금 바꾼 모음이 돌아오지 않을 수 있습니다
collections-unreadable = 모음 파일을 읽지 못해 모음 없이 시작했습니다. 이번에 만든 모음은 저장하지 않습니다
# $path: 파일을 옮겨 둔 곳.
collections-backed-up = 모음 파일을 읽을 수 없어 따로 옮겨 두고 모음 없이 시작했습니다: { $path }
