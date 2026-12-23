# The preview panel and Quick Look.

preview-unavailable = No preview available
preview-too-large = The file is too large to preview
# When the count of a folder's items goes past the most it counts.
preview-items-at-least = { $count } items or more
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
preview-online-only = Online-only files are not previewed
preview-locked = Password-protected files are not previewed
preview-no-room = The window is too narrow, so the preview panel is hidden. It comes back when the window is wider
