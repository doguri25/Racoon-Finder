# The PDF viewer (VIEW-05). Its buttons and their tooltips are in ui.ftl, and what it says as the text
# viewer does is in text.ftl.

pdf-window-failed = The PDF viewer could not be opened
pdf-window-title = { $name } - { $app }

# Why the document does not show.
pdf-locked-archive = Files in a password-protected archive are not shown
pdf-unavailable = The file cannot be read
pdf-broken = This is not a PDF file, or it is damaged
pdf-unknown-lock = This document is locked in a way the app does not know
pdf-too-large = The file is too large to be shown
pdf-no-pages = This document has no pages
pdf-no-reader = The program that reads PDF files could not be started

# Why a page does not show.
pdf-page-too-much = This page is too complex to be shown
pdf-page-failed = This page could not be drawn

# The name of a page. $number: the number with commas.
pdf-page-name = Page { $number }

# What is said over the pages for a while.
pdf-no-letters = There is no text to copy in the selection
# $address: a web address. The app shows it and does not open it.
pdf-web = This link leads to the web: { $address }
# $page: which of the pages is on its way. $all: how many there are.
pdf-printing = Printing page { $page } of { $all }…
pdf-printed = Sent to the printer
# $pages: the numbers of the pages.
pdf-printed-blank = Some pages could not be drawn and were printed blank: { $pages }
pdf-not-printed = The document could not be printed
