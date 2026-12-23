# The text viewer (VIEW-06). Its buttons and their tooltips are in ui.ftl.

text-window-failed = The text viewer could not be opened
text-window-title = { $name } - { $app }

# Why there is no text.
text-empty = The file is empty
text-online-only = Online-only files are not shown until they are downloaded
text-locked = Password-protected files are not shown
text-too-large = A large file in an archive has to be extracted to be shown
text-unavailable = The file cannot be read

# How many lines there are. $count: the number with commas. While they are counted: how many so far.
text-lines = { $count ->
    [one] { $count } line
   *[other] { $count } lines
}
text-lines-counting = Over { $count } lines, counting…
# While bytes show. $count: the number with commas.
text-bytes = { $count ->
    [one] { $count } byte
   *[other] { $count } bytes
}

# What is said beside the text for a while.
text-changed = Another program changed this file
text-gone = This file cannot be read any more
# $limit: a size, like 64 MB.
text-too-much = Up to { $limit } can be copied at once
text-copied = Copied
text-not-copied = The text could not be copied to the clipboard

# How many places were found. $count: the number with commas.
text-found-none = None
text-found-looking = { $count }, searching…
text-found-many = Over { $count }
text-found-wrong = Regex error

# The list of the encodings a file is read in. $name: the one the app found out.
text-encoding-auto = Automatic
text-encoding-auto-named = Automatic ({ $name })
text-encoding-korean = Korean (CP949)
text-encoding-japanese = Japanese (Shift_JIS)
text-encoding-chinese = Simplified Chinese (GB18030)
text-encoding-taiwanese = Traditional Chinese (Big5)
text-encoding-western = Western (Windows-1252)
# Shows the bytes, and no letters.
text-encoding-bytes = Hexadecimal
