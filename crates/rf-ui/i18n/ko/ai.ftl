# AI (AI-01~09): 설정 창이 상태에 따라 고르는 말, 보내기 전에 보이는 말, 되지 않을 때의 말.
# 설정 창의 이름표와 단추, 늘 같은 설명은 ui.ftl에 있다.
# $service: Claude, ChatGPT, Gemini. 모두 모음으로 끝난다.

## 설정 창 (보기 ▸ 설정 ▸ AI…)

ai-pick-claude = 유료, 처음 5달러부터
ai-pick-chatgpt = 유료
ai-pick-gemini = 무료로 시작할 수 있음. 학생 자료는 보내지 않음
ai-step-pay = 2. 결제 수단 등록하고 충전하기
ai-step-pay-gemini = 2. 결제 연결하기(건너뛰어도 됩니다)
ai-step-key-claude = 키를 만들 때 작업 공간(workspace)을 하나 고르세요.

ai-key-none = 키가 없습니다.
ai-key-saved = 키가 저장되어 있습니다.
ai-key-this-run = 앱을 끌 때까지만 기억합니다. 키는 회사 페이지에서 다시 볼 수 없으니 따로 적어 두세요.
ai-key-place-windows = 키는 Windows 자격 증명 관리자에 저장합니다.
ai-key-place-macos = 키는 macOS 키체인에 저장합니다. 암호를 묻는 창이 나오면 '항상 허용'을 누르세요. 업데이트한 뒤에는 다시 물을 수 있습니다.
ai-key-shared = 이 계정을 쓰는 사람은 누구나 이 키로 AI를 쓸 수 있고 요금은 키 주인이 냅니다. 함께 쓰는 컴퓨터에서는 저장하지 마세요.
ai-key-kept-off = 키는 지우지 않았습니다.
ai-key-asks = macOS가 키를 쓸지 묻습니다. 계속을 누르면 macOS의 창이 나옵니다.
ai-key-go-on = 계속
ai-key-works = 키도 맞고 쓸 수 있습니다.
ai-key-no-credit = 키는 맞지만 충전한 돈이 없습니다.
# $grade: 답의 품질의 이름.
ai-key-lacks = 이 키로는 "{ $grade }"을 쓸 수 없습니다.
ai-key-other = { $service }의 키처럼 보입니다. 맞는 칸인지 확인해 주세요.
ai-key-admin = 관리자 키는 쓸 수 없습니다. 일반 API 키를 만들어 주세요.
ai-key-odd = 키에 들어갈 수 없는 글자가 있습니다. 다시 복사해 주세요.
ai-key-not-stored = 키를 저장하지 못해 앱을 끌 때까지만 기억합니다.
ai-key-not-forgotten = 키를 지우지 못했습니다. 다시 시도해 주세요.
# 결제를 연결했다는 표시를 키 옆에 적지 못했다.
ai-paid-not-noted = 결제를 연결했는지 저장하지 못했습니다. 다시 시도해 주세요.

ai-keeps-claude = Anthropic은 API로 보낸 내용을 학습에 쓰지 않습니다. "좋음"으로 보낸 내용과 답은 안전 점검을 위해 적어도 30일 보관합니다. "빠르고 쌈"도 일정 기간 보관할 수 있습니다.
ai-keeps-openai = OpenAI는 계정에서 허락하지 않는 한 보낸 내용을 학습에 쓰지 않습니다. 잘못된 사용을 찾으려고 최대 30일 보관할 수 있습니다.
ai-keeps-gemini-free = 무료로 쓰는 키로 보낸 내용은 Google이 제품 개선에 쓰고 사람이 읽을 수 있습니다. 사람 이름이나 개인정보는 보내지 마세요.
ai-keeps-gemini-paid = 결제를 연결한 키로 보낸 내용은 제품 개선에 쓰지 않습니다. 잘못된 사용을 찾으려고 55일 보관합니다.

ai-grade-good = 좋음
ai-grade-cheap = 빠르고 쌈
# $cost: 약 $0.12.
ai-grade-price = 만 글자를 읽는 데 { $cost }
# $month: 2027년 1월.
ai-grade-note = 말로 찾기와 규칙 만들기는 언제나 "빠르고 쌈"으로 합니다. 값은 { $month } 기준입니다.
# $year: 네 자리 수, $month: 1~12.
ai-month = { $year }년 { $month }월

ai-never-missing = 찾을 수 없음
ai-never-broken = 보내지 않을 폴더 목록을 읽지 못해 AI를 껐습니다. 목록을 다시 만들어 주세요.

## 값

# $dollars: 0.12.
ai-cost-about = 약 ${ $dollars }
ai-cost-less = $0.01 미만

## 보내기 전

ai-send-to = { $service }에 보냅니다.
# $count: 세 자리마다 끊어 쓴 수.
ai-send-names = 파일 이름 { $count }개와 쓴 문장을 보냅니다. 내용은 보내지 않습니다.
# $count, $letters: 세 자리마다 끊어 쓴 수.
ai-send-contents = 파일 { $count }개의 이름, 종류, 크기, 날짜와 글 { $letters }자를 보냅니다.
# $cost: 약 $0.12, $most: $0.12.
ai-send-cost = { $cost }(많아야 { $most })입니다.
ai-send-cost-unknown = 이 모델의 값은 알지 못합니다.
# 접힌 파일의 줄에 있는 글자 수.
ai-send-letters = { $letters }자

## 되지 않을 때

ai-settings-open = 설정 열기
ai-settings-busy = 먼저 주 창에 열려 있는 창을 닫아 주세요.
ai-credit-page = 충전 페이지 열기
ai-limit-page = 한도 페이지 열기
ai-page-failed = 페이지를 열지 못했습니다: { $reason }
# $cost: 약 $0.12.
ai-no-cheap = 빠르고 싼 모델을 쓸 수 없습니다. "좋음"으로 할까요? { $cost }
# $model: 권하는 모델의 이름.
ai-no-good = 이 모델을 쓸 수 없습니다. { $model }로 할까요? { $cost }
ai-use-it = 그 모델로
ai-changed = 그사이 회사나 키가 바뀌었습니다. 다시 확인해 주세요.

ai-trouble-no-curl = 인터넷 연결에 쓰는 시스템 프로그램(curl)을 찾지 못했습니다.
ai-trouble-offline = { $service }에 연결하지 못했습니다. 인터넷 연결을 확인해 주세요.
ai-trouble-blocked = 인터넷은 되지만 AI 회사에 연결하지 못했습니다. 학교나 회사 네트워크가 막는 것일 수 있습니다. 휴대폰 핫스팟으로 해 보거나 전산 담당자에게 물어보세요.
ai-trouble-slow = 답이 오지 않아 멈췄습니다. 잠시 뒤 다시 시도해 주세요.
ai-trouble-bad-key = 키가 맞지 않습니다. 방금 만든 키라면 1분 뒤에 다시 해 보세요. 아니면 설정에서 키를 다시 넣어 주세요.
ai-trouble-key-scope = 이 키로는 쓸 수 없습니다. 작업 공간(workspace) 하나를 골라 키를 새로 만들어 주세요.
ai-trouble-retention = 이 계정에서는 이 모델을 쓸 수 없습니다. 답의 품질을 "빠르고 쌈"으로 바꿔 주세요.
ai-trouble-no-permission = 이 키로는 할 수 없습니다. { $service } 사이트에서 키의 권한을 확인해 주세요.
ai-trouble-no-credit = 남은 금액이 없습니다. 충전한 뒤 다시 해 주세요.
ai-trouble-no-billing = 결제 수단을 먼저 등록해야 합니다.
ai-trouble-spend-limit = 정해 둔 요금 한도에 닿았습니다.
ai-trouble-too-fast = 짧은 시간에 너무 많이 물었습니다. 잠시 뒤 다시 시도해 주세요.
# $time: 16:00.
ai-trouble-day-quota = 오늘 쓸 수 있는 만큼을 다 썼습니다. { $time }쯤부터 다시 쓸 수 있습니다.
ai-trouble-busy = { $service }가 지금 바쁩니다. 잠시 뒤 다시 시도해 주세요.
ai-trouble-no-model = 이 모델을 더는 쓸 수 없습니다. 앱을 업데이트하거나 답의 품질을 바꿔 주세요.
ai-trouble-too-long = 글이 너무 깁니다. 파일을 줄여 주세요.
ai-trouble-refused = { $service }가 이 내용에는 답하지 않았습니다.
ai-trouble-personal = 개인정보로 보이는 내용이 있어 답하지 않았습니다.
ai-trouble-cut-off = 답이 너무 길어 끊겼습니다. 파일을 줄여 다시 시도해 주세요.
ai-trouble-unusable = AI의 답을 쓸 수 없습니다. 다시 시도하거나 말을 바꿔 주세요.
ai-trouble-broken = 앱이 { $service }의 답을 이해하지 못했습니다. 앱을 업데이트해 주세요.
ai-trouble-no-key = 키가 없습니다. 설정에서 넣어 주세요.
ai-trouble-key-kept = 저장된 키를 읽지 못했습니다. 키를 다시 넣어 주세요.
