# 영구 삭제와 휴지통 (OPS-03, NAV-16): 확인 창, 알림, 휴지통과 내 PC에서 할 수 없는 일.

## 영구 삭제

delete-permanently-title = 영구 삭제
delete-permanently-button = 영구 삭제
delete-permanently =
    항목 { $count }개를 영구 삭제할까요?
    휴지통을 거치지 않으며 되돌릴 수 없습니다.
# 압축 파일 안에서.
delete-in-archive =
    압축 파일에서 항목 { $count }개를 영구 삭제할까요?
    휴지통을 거치지 않으며 되돌릴 수 없습니다.

## 휴지통의 항목을 영구 삭제하기, 휴지통 비우기. $size: 모든 항목의 크기를 알 때 그 합.

trash-delete-items =
    휴지통의 항목 { $count }개를 영구 삭제할까요?
    되돌릴 수 없습니다.
trash-delete-items-sized =
    휴지통의 항목 { $count }개({ $size })를 영구 삭제할까요?
    되돌릴 수 없습니다.
trash-empty-title = 휴지통 비우기
trash-empty =
    휴지통의 항목 { $count }개를 모두 영구 삭제할까요?
    되돌릴 수 없습니다.
trash-empty-sized =
    휴지통의 항목 { $count }개({ $size })를 모두 영구 삭제할까요?
    되돌릴 수 없습니다.
trash-already-empty = 휴지통이 비어 있습니다
# 비우려고 휴지통을 읽는 동안 휴지통 비우기…를 다시 눌렀을 때.
trash-reading = 휴지통을 읽는 중입니다. 다 읽으면 비울지 묻습니다
# 비우기가 끝난 뒤. $count: 지운 항목의 수(확인 창이 뜬 뒤에 들어온 항목은 남는다). 0: 그사이 다른 앱이 모두 비웠다.
trash-emptied = { $count ->
        [0] 휴지통을 비웠습니다
       *[other] 휴지통을 비웠습니다(항목 { $count }개)
    }
# 휴지통 목록 위의 띠.
trash-note = 항목 { $count }개
trash-note-sized = 항목 { $count }개 · { $size }
# $reason: 오류 하나(error-*).
trash-unreadable = 휴지통을 읽지 못했습니다: { $reason }

## 복원

trash-place-unknown = 원래 위치를 모르는 항목이 있어 복원할 수 없습니다. 위치를 골라 꺼내기…로 꺼내세요.
# $folder: 항목이 모두 들어간 폴더의 이름.
trash-restored-to = 항목 { $count }개를 ‘{ $folder }’ 폴더로 복원했습니다
trash-restored = 항목 { $count }개를 각각 원래 위치로 복원했습니다
trash-folders-gone = 원래 폴더가 없어 항목 { $count }개를 복원하지 못했습니다
# 모두 복원이 끝난 뒤, 위의 알림에 이어 “ · ” 다음에.
trash-stay = 원래 위치를 모르는 항목 { $count }개는 휴지통에 남았습니다
trash-restore-elsewhere = 위치를 골라 꺼내기…
# 위치를 골라 꺼내기…에 여러 볼륨의 휴지통 항목을 함께 골랐을 때.
trash-restore-two-volumes = 고른 항목이 여러 드라이브(볼륨)의 휴지통에 있어 한 폴더로 꺼낼 수 없습니다. 드라이브마다 따로 골라 꺼내세요.
trash-item-not-opened = 휴지통 안의 항목은 열 수 없습니다. 먼저 복원하세요.
computer-drive-gone = 드라이브를 찾을 수 없습니다. 새로 고침({ $os ->
        [macos] ⌘R
       *[other] F5
    })으로 목록을 다시 읽으세요.

## 앱이 떠 있는 동안 꽂은 디스크. $name: 디스크의 이름. 여럿이면 쉼표로 이어 쓴다.

disk-came = ‘{ $name }’을(를) 연결했습니다
# 알림의 버튼. 디스크가 하나면 그 디스크를, 여럿이면 내 PC를 연다.
disk-came-open = 열기
disk-came-computer = 내 PC 열기

## 휴지통과 내 PC에서 할 수 없는 일 (words::shell_blocked)
#
# $place: trash(휴지통)나 computer(내 PC). $what: 할 수 없는 일.

shell-blocked =
    { $place ->
        [trash] 휴지통에서는
        [archive] 이 압축 파일 안에서는
        [collection] 모음에서는
        [label] 라벨의 목록에서는
        [tag] 태그의 목록에서는
       *[computer] 내 PC에서는
    } { $what ->
        [new_folder] 새 폴더를 만들
        [new_file] 새 파일을 만들
        [paste] 붙여넣을
        [rename] 이름을 바꿀
        [link] 링크를 만들
        [copy] 복사할
        [cut] 잘라낼
        [transfer] 복사하거나 옮길
        [copy_path] 경로를 복사할
        [properties] 속성을 볼
        [open_with] 다른 프로그램으로 열
        [terminal] 터미널을 열
        [system_files] { $os ->
            [macos] Finder에서
           *[other] 탐색기로
        } 열
        [preview] 미리 볼
        [share] 공유할
        [delete] 삭제할
        [flat_view] 하위 항목을 모아 볼
        [search] 하위 폴더를 찾아볼
        [pack] 압축할
        [convert] 바꿀
        [collect] 모음에 담을
        [sticker] 라벨이나 태그를 붙일
       *[favorite] 즐겨찾기에 추가할
    } 수 없습니다. { $place ->
        [trash] 항목은 복원하거나 영구 삭제할 수 있습니다.
        [archive] { $what ->
            [favorite] 압축 파일이 든 폴더는 추가할 수 있습니다.
            [open_with] 먼저 폴더로 복사하세요.
            [terminal] 먼저 폴더로 복사하세요.
            [system_files] 먼저 폴더로 복사하세요.
            [share] 먼저 폴더로 복사하세요.
            [link] 먼저 폴더로 복사하세요.
            [pack] 먼저 폴더로 복사하세요.
            [convert] 먼저 폴더로 복사하세요.
            [collect] 먼저 폴더로 복사하세요.
            [sticker] 먼저 폴더로 복사하세요.
           *[other] 폴더에 있는 ZIP과 7z(나뉜 것 제외)만 안을 고칠 수 있습니다.
        }
        [collection] 모음은 여러 곳에 있는 항목을 모아 보여 줄 뿐 폴더가 아닙니다.
        [label] 여러 곳에 있는 항목을 모아 보여 줄 뿐 폴더가 아닙니다.
        [tag] 여러 곳에 있는 항목을 모아 보여 줄 뿐 폴더가 아닙니다.
       *[computer] 드라이브를 열면 그 안에서 할 수 있습니다.
    }

## 휴지통으로 보내기

# 사이드바의 휴지통 위로 끌 때 포인터 옆.
drop-to-trash = 휴지통으로 보내기
trash-unavailable =
    휴지통을 쓸 수 없는 위치입니다.
    항목 { $count }개를 영구 삭제할까요? 되돌릴 수 없습니다.
trash-refused =
    휴지통이 받지 않은 항목이 { $count }개 있습니다.
    이 항목을 영구 삭제할까요? 되돌릴 수 없습니다.

## 복사를 되돌릴 때 휴지통이 받지 않은 복사본

copies-refused = 복사본을 휴지통으로 보낼 수 없습니다. 원본은 그대로 있습니다.
copies-delete = 복사본 { $count }개를 영구 삭제할까요? 되돌릴 수 없습니다.
copies-deleted = 복사본 { $count }개를 영구 삭제해 복사를 되돌렸습니다
copies-were-gone = 복사본이 이미 없어 복사를 되돌렸습니다
copies-checking = 원본을 확인하는 중…
# 복사본을 지우지 않은 까닭 (words::copy_kept).
copy-kept-original-missing = 원본이 없어 복사본을 지우지 않았습니다
copy-kept-original-changed = 원본이 바뀌어 복사본을 지우지 않았습니다
copy-kept-original-unknown = 원본을 확인할 수 없어 복사본을 지우지 않았습니다
copy-kept-copy-changed = 복사본이 바뀌어 지우지 않았습니다
copy-kept-copy-missing = 복사본이 이미 없습니다
copy-kept-copy-unknown = 복사본을 확인할 수 없어 지우지 않았습니다

## 꺼내기(내 PC와 사이드바의 외장 디스크, 메모리 카드, 디스크 이미지). $name: 디스크의 이름, $program: 디스크를 쓰는 프로그램의 이름, $reason: 이유(errors.ftl).

eject-after-job = ‘{ $name }’의 파일을 쓰는 작업이 끝나야 꺼낼 수 있습니다
eject-under-way = 디스크를 꺼내는 중이라 그 디스크를 쓰는 작업을 시작하지 않았습니다
# 꺼내는 데 시간이 걸리는 동안, 그리고 꺼내는 중인 디스크를 다시 꺼내려 할 때.
eject-going = ‘{ $name }’을(를) 꺼내는 중이니 아직 빼지 마세요
# 앱이 그 디스크에서 실행되고 있을 때.
eject-runs-here = 이 앱이 ‘{ $name }’에서 실행되고 있어 꺼낼 수 없습니다
eject-done = ‘{ $name }’을(를) 꺼냈으니 이제 빼도 됩니다
# 손으로 뺄 것이 없는 것: 디스크 이미지, 다른 컴퓨터의 공유 폴더.
eject-gone = ‘{ $name }’을(를) 꺼냈습니다
eject-in-use-by = ‘{ $name }’을(를) 꺼내지 못했습니다: { $program }에서 쓰고 있습니다
eject-in-use = ‘{ $name }’을(를) 꺼내지 못했습니다: 다른 프로그램에서 쓰고 있습니다
eject-stays = ‘{ $name }’을(를) 꺼내지 못했습니다: 드라이브가 디스크를 내놓지 않았습니다
# 시스템이 꺼내기가 끝났다고 답하지 않을 때. 아직 쓰고 있을 수 있다.
eject-unfinished = ‘{ $name }’에 파일을 다 썼는지 확인하지 못했으니 아직 빼지 마세요
eject-failed = ‘{ $name }’을(를) 꺼내지 못했습니다: { $reason }
