# The preview panel and Quick Look.

preview-unavailable = No preview available
preview-too-large = The file is too large to preview
# When the count of a folder's items goes past the most it counts.
preview-items-at-least = { $count } items or more
# After how many files and folders an archive has, with " · ". $size: how large they are unpacked.
preview-unpacked = { $size } unpacked
# After that, with " · ": the archive has more than $count items, and only the first show.
preview-first-items = only the first { $count } shown
# How many fonts a font file has (two or more).
preview-fonts = { $count ->
    [one] { $count } font
   *[other] { $count } fonts
}
# The sentences of a font's sample: one for each language, with many of its letters.
preview-font-korean = 다람쥐 헌 쳇바퀴에 타고파
preview-font-latin = The quick brown fox jumps over the lazy dog
preview-font-digits = 0123456789
preview-font-kana = いろはにほへと ちりぬるを アイウエオ
preview-font-chinese = 天地玄黃 宇宙洪荒
# How many pages a PDF document has. $count: with commas.
preview-pages = { $count ->
    [one] { $count } page
   *[other] { $count } pages
}
# After the encoding of a text or preview-bytes, with " · ". $size: the size of the first part
# shown (256 KB).
preview-text-first = only the first { $size } shown
# After the encoding of a table (CSV), with " · ": it has more rows or columns.
preview-table-part = only the first part of the table shown
# When a file that is no text shows its bytes.
preview-bytes = Hexadecimal
# When the system has no codec that reads the picture (HEIC, AVIF, a camera's raw file).
preview-no-codec = There is no codec for this picture
# On Windows.
preview-no-codec-windows = There is no codec for this picture. HEIC and AVIF need the HEIF Image Extensions and the HEVC or AV1 Video Extensions from the Microsoft Store
preview-document-opening = Opening the document
# macOS draws only the first page of a document.
preview-document-page = First page
preview-document-nobody = No program on this computer previews this kind of document
# “Unblock” is what the properties window of Windows says.
preview-document-internet = Documents from the internet are not previewed. If you trust the file, choose “Unblock” in the OS properties window
preview-document-archive = Documents in archives from the internet are not previewed. If you trust the archive, choose “Unblock” in its OS properties window
# The way is that of the window “Internet Options” of Windows.
preview-document-far = Documents on servers that Windows counts as the internet are not previewed. If you trust the server, add its address under Internet Options ▸ Security ▸ Local intranet
# When a handler hung or fell with two documents in a row. It is asked again after 10 minutes.
preview-document-paused = The program that shows these documents keeps stopping. Select the file again in a few minutes
preview-document-ended = The program that showed the document has stopped
preview-online-only = Online-only files are not previewed
preview-locked = Password-protected files are not previewed
# The bitrate of a sound. $rate: kilobits a second.
preview-bitrate = { $rate } kbps
# Why a sound or a video does not play.
media-no-feature = This system cannot play sounds or videos
# On an edition of Windows without its media features (N).
media-no-feature-windows = Windows has no media features here. Add the Media Feature Pack in Settings, under optional features, to play this
media-no-codec = There is no codec for this format
media-no-codec-windows = There is no codec for this format. HEVC and AV1 videos need the video extensions from the Microsoft Store
media-no-sound-device = There is no device to play sound on
# Of a video whose pictures play all the same.
media-silent = There is no device to play sound on, so this plays without its sound
media-not-allowed = You do not have permission to read this file
media-broken = This cannot be played. The file may be damaged
media-gone = The file cannot be found
# What a screen reader says of the place. $at, $length: "1 min 20 sec".
media-said = { $at } of { $length }
preview-no-room = The window is too narrow, so the preview panel is hidden. It comes back when the window is wider
