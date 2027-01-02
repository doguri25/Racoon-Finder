# AI (AI-01 to AI-09): what the settings window says by its state, what is said before something is sent,
# and what is said when it does not work. The labels and buttons of that window, and what it always says,
# are in ui.ftl.
# $service: Claude, ChatGPT, Gemini.

## The settings window (View ▸ Settings ▸ AI…)

ai-pick-claude = Paid, from $5
ai-pick-chatgpt = Paid
ai-pick-gemini = Free to start. Pupils' data isn't sent
ai-step-pay = 2. Add a payment method and credit
ai-step-pay-gemini = 2. Set up billing (you can skip this)
ai-step-key-claude = When you make the key, choose one workspace.

ai-key-none = No key yet.
ai-key-saved = A key is saved.
ai-key-this-run = Kept only until you quit the app. The company's page won't show the key again, so keep your own note of it.
ai-key-place-windows = The key is stored in Windows Credential Manager.
ai-key-place-macos = The key is stored in the macOS keychain. If a window asks for your password, choose "Always Allow". It may ask again after an update.
ai-key-shared = Anyone using this account can use AI with this key, and its owner pays. Don't save it on a shared computer.
ai-key-kept-off = The key wasn't deleted.
ai-key-asks = macOS will ask about using the key. Press Continue to see its window.
ai-key-go-on = Continue
ai-key-works = The key is right and ready to use.
ai-key-no-credit = The key is right, but there is no credit.
# $grade: the name of the quality of the answers.
ai-key-lacks = This key can't use "{ $grade }".
ai-key-other = This looks like a key for { $service }. Please check the field.
ai-key-admin = Admin keys can't be used here. Please create a regular API key.
ai-key-odd = The key contains characters it can't have. Please copy it again.
ai-key-not-stored = The key couldn't be stored. It is kept until you quit the app.
ai-key-not-forgotten = The key couldn't be deleted. Please try again.
# The mark beside the key that billing is set up was not written.
ai-paid-not-noted = Whether billing is set up couldn't be saved. Please try again.

ai-keeps-claude = Anthropic doesn't train on what is sent through the API. With "Best", what you send and the answers are kept for at least 30 days for safety checks. With "Fast and cheap", they may also be kept for a time.
ai-keeps-openai = OpenAI doesn't train on what you send unless your account allows it. It may keep it for up to 30 days to detect abuse.
ai-keeps-gemini-free = With a free key, Google uses what you send to improve its products, and people may read it. Don't send names or personal information.
ai-keeps-gemini-paid = With a billed key, what you send isn't used to improve products. It is kept for 55 days to detect abuse.

ai-grade-good = Best
ai-grade-cheap = Fast and cheap
# $cost: about $0.12.
ai-grade-price = { $cost } to read 10,000 characters
# $month: January 2027.
ai-grade-note = Finding and making rules always use "Fast and cheap". Prices as of { $month }.
# $year: four digits, $month: 1 to 12.
ai-month =
    { $month ->
        [1] January
        [2] February
        [3] March
        [4] April
        [5] May
        [6] June
        [7] July
        [8] August
        [9] September
        [10] October
        [11] November
       *[12] December
    } { $year }

ai-never-missing = Not found
ai-never-broken = The list of folders never sent couldn't be read, so AI is off. Please make the list again.

## Costs

# $dollars: 0.12.
ai-cost-about = about ${ $dollars }
ai-cost-less = less than $0.01

## Before something is sent

ai-send-to = This goes to { $service }.
# $count: in groups of three digits.
ai-send-names =
    { $count ->
        [one] { $count } file name and your sentence are sent. Contents are not.
       *[other] { $count } file names and your sentence are sent. Contents are not.
    }
# $count, $letters: in groups of three digits.
ai-send-contents =
    { $count ->
        [one] The name, kind, size and dates of { $count } file and { $letters } characters of text are sent.
       *[other] The names, kinds, sizes and dates of { $count } files and { $letters } characters of text are sent.
    }
# $cost: about $0.12, $most: $0.12.
ai-send-cost = { $cost } (at most { $most }).
ai-send-cost-unknown = The price of this model isn't known.
# The length of the text, in the line of a folded file.
ai-send-letters =
    { $letters ->
        [one] { $letters } character
       *[other] { $letters } characters
    }

## When it does not work

ai-settings-open = Open settings
ai-settings-busy = Please close the open dialog in the main window first.
ai-credit-page = Open the credit page
ai-limit-page = Open the limits page
ai-page-failed = Couldn't open the page: { $reason }
# $cost: about $0.12.
ai-no-cheap = The fast, cheap model isn't available. Use "Best"? { $cost }
# $model: the name of the model that is offered.
ai-no-good = This model isn't available. Use { $model }? { $cost }
ai-use-it = Use it
ai-changed = The company or key has changed. Please check again.

ai-trouble-no-curl = The system program for the connection (curl) wasn't found.
ai-trouble-offline = Couldn't reach { $service }. Please check your internet connection.
ai-trouble-blocked = The internet works, but the AI company couldn't be reached. A school or company network may block it. Try a phone hotspot, or ask your IT staff.
ai-trouble-slow = No answer came, so it was stopped. Please try again later.
ai-trouble-bad-key = The key isn't accepted. If you just made it, try again in a minute. Otherwise enter it again in settings.
ai-trouble-key-scope = This key can't be used. Please make a new key for one workspace.
ai-trouble-retention = This account can't use this model. Please change the answer quality to "Fast and cheap".
ai-trouble-no-permission = This key isn't allowed to do that. Please check its permissions on the { $service } site.
ai-trouble-no-credit = There is no credit left. Please add credit and try again.
ai-trouble-no-billing = A payment method has to be added first.
ai-trouble-spend-limit = Your spending limit is reached.
ai-trouble-too-fast = Too many requests in a short time. Please try again shortly.
# $time: 16:00.
ai-trouble-day-quota = Today's quota is used up. You can use it again from about { $time }.
ai-trouble-busy = { $service } is busy right now. Please try again later.
ai-trouble-no-model = This model is no longer available. Please update the app or change the answer quality.
ai-trouble-too-long = The text is too long. Please choose fewer files.
ai-trouble-refused = { $service } declined to answer this.
ai-trouble-personal = It didn't answer because the text looks like it has personal information.
ai-trouble-cut-off = The answer was too long and was cut off. Please try with fewer files.
ai-trouble-unusable = The answer can't be used. Please try again or put it another way.
ai-trouble-broken = The app didn't understand { $service }. Please update the app.
ai-trouble-no-key = There is no key. Please add one in settings.
ai-trouble-key-kept = The saved key couldn't be read. Please enter it again.
