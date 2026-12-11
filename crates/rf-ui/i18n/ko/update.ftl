# 업데이트 (PRD 4.3): 보기 ▸ 설정 ▸ 업데이트의 확인, 새 버전 창, 내려받기와 설치.
# $app: 앱 이름. $new, $current: 버전(0.7.1). 버전 숫자 뒤에는 조사를 붙이지 않는다.

## 새 버전 창

update-title = 새 버전
update-message = 새 버전이 나왔습니다: { $app } { $new } (지금 { $current })
# 설치를 제안하지 않을 때 그 까닭 한 줄.
update-why-unsigned = 이 버전은 자동 설치를 지원하지 않습니다. 내려받기 페이지에서 받아 주세요.
update-why-invalid = 이 버전의 서명을 확인하지 못해 자동으로 설치하지 않습니다.
update-why-page-only = 이 사본은 스스로 바꿀 수 없습니다. 내려받기 페이지에서 받아 주세요.
update-install-button = 설치하고 다시 시작
update-page-button = 내려받기 페이지
update-later-button = 나중에
# 내려받기가 끝났을 때 다른 창이나 입력이 떠 있으면, 앱을 끝내기 전에 한 번 더 묻는다.
update-downloaded = 새 버전을 내려받았습니다. 지금 설치하고 다시 시작할까요?

## 알림

# 지금 확인이 새 버전을 찾지 못했을 때.
update-latest = 최신 버전입니다 ({ $current })
# $why: 아래 update-error-* 하나.
update-check-failed = 새 버전을 확인하지 못했습니다: { $why }
update-downloading = 새 버전을 내려받는 중…
update-download-failed = 새 버전을 내려받지 못했습니다: { $why }
# $reason: 시스템이 말한 까닭(영어일 수 있다).
# 설치 프로그램이 시작되지 않았거나(Windows), 새 버전을 준비하지 못했을 때(macOS, Linux).
update-installer-failed = 새 버전을 설치하지 못해 앱을 그대로 둡니다: { $reason }
update-page-failed = 내려받기 페이지를 열지 못했습니다: { $reason }
# update-page-failed의 $reason: 릴리스가 가리킨 주소가 GitHub의 릴리스 페이지 모양이 아닐 때.
update-not-release-page = GitHub의 릴리스 페이지 주소가 아닙니다
# 설치를 넘기기를 기다리는 동안 창이 보이는 말(Windows는 설치 프로그램의 시작, macOS와 Linux는
# 새 버전의 준비와 도우미의 시작). 넘기면 앱이 끝난다.
update-starting = 새 버전을 설치하는 중…

## 확인이나 내려받기가 실패한 까닭(오류의 종류마다)

update-error-curl = 시스템에 curl이 없습니다
update-error-network = 서버에 연결하지 못했습니다(네트워크, 프록시 또는 서버 문제)
update-error-format = 서버의 응답을 읽을 수 없습니다
update-error-signature = 서명이 맞지 않습니다
update-error-version = 버전이 맞지 않습니다
update-error-mismatch = 내려받은 파일이 서명된 목록과 다릅니다
update-error-io = 파일을 읽거나 쓰지 못했습니다
update-error-stopped = 중단되었습니다
