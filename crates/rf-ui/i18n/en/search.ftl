# The search window and the list of what it found (FIND-02 to FIND-04): the words its fields take,
# why a field is wrong, and the conditions in the strip above the list. The names of the fields and
# the buttons are in ui.ftl.

## The words of the fields, with commas between them. English is read in every language.

search-word-bytes = byte, bytes
search-word-today = today
search-word-yesterday = yesterday
# 7 days ago: the word after it.
search-word-ago = ago
search-word-days = day, days
search-word-weeks = week, weeks
search-word-months = month, months
search-word-years = year, years
# The words after the numbers of a date (Korean has them); a separator here.
search-word-date-marks = /

## The search window

# $folder: the name of the folder it starts from.
search-place = In { $folder } and its subfolders
# $field: the field that is wrong, $problem: why.
search-wrong-pattern =
    { $field ->
        [name] Name
        [content] Content
       *[excluded] Skip folders
    }: { $problem }
search-wrong-size = Write a size like 500 KB or 10 MB
search-wrong-size-order = The smallest size is larger than the largest
search-wrong-date = Write a date like 2026-12-01, 2026-12, today or 7 days ago
search-wrong-date-order = The first date is after the last
search-wrong-depth = Write the depth as a number, like 0, 1 or 2. Leave it empty for all subfolders
search-wrong-folder = Folders have no size and no content. Choose another kind, or empty those fields
search-nothing = Fill in a name or at least one other condition
# The menu of the labels. Below these are the names of the seven.
search-label-any = Any or None
search-label-some = Has a Label

## The list of what was found

# The strip above the list. $what: the conditions, with commas between them.
search-title = Found: { $what }
search-part-content = content “{ $text }”
# $name: the name of the label. Each tag has its own.
search-part-label = label { $name }
search-part-labels = with a label
search-part-tag = tag { $name }
search-part-size-from = { $size } or larger
search-part-size-to = { $size } or smaller
search-part-size-between = { $min } to { $max }
# $by: which date, $when: the date or the range.
search-part-time =
    { $by ->
        [created] created
       *[modified] modified
    } { $when }
search-part-from = since { $day }
search-part-until = until { $day }
search-part-between = { $from } to { $until }
search-part-depth =
    { $depth ->
        [0] without subfolders
        [one] { $depth } level down
       *[other] { $depth } levels down
    }
search-part-excluded = skipping { $names }
