# The window that gives many items new names (REN-01 to 06): the kinds of rules and their fields, the
# variables, and why an item cannot have its new name. The window's buttons and the heads of its table
# are in ui.ftl.

# Beside the title of the window: how many items are selected.
batch-items =
    { $count ->
        [one] 1 item
       *[other] { $count } items
    }

## The kinds of rules

batch-kind-name = New Name
batch-kind-replace = Find and Replace
batch-kind-number = Add Numbers
batch-kind-insert = Add Text
batch-kind-remove = Remove Text
batch-kind-case = Change Case
batch-kind-extension = Change Extension
batch-kind-tidy = Clean Up Spaces and Symbols
batch-kind-compose = Join Split Names

## What the list of rules says beside the kind

batch-says-replace = “{ $find }” → “{ $with }”
batch-says-delete = delete “{ $find }”
batch-says-text = “{ $text }”
batch-says-number = { $first }, { $second }, …
# $from: from which letter on, $count: how many letters.
batch-says-remove =
    { $end ->
        [back] { $count } from { $from } from the end
       *[front] { $count } from { $from }
    }
batch-says-no-extension = no extension
batch-says-nothing = still empty

## The names of the fields

batch-field-text = New name
batch-field-inserted = Text to add
batch-field-find = Find
batch-field-with = Replace with
batch-field-part = Apply to
batch-field-start = First number
batch-field-step = Step
batch-field-digits = Digits
batch-field-between = Between
batch-field-place = Where
batch-field-at = After letters
batch-field-back = Count from
batch-field-from = From letter
batch-field-count = Letters
batch-field-letters = Write as
batch-field-extension = Extension

batch-hint-text = e.g. Jeju {"{"}n:001{"}"}
batch-hint-with = Empty deletes it
batch-hint-extension = e.g. jpg (empty removes it)

## The boxes

batch-box-regex = Regular expression
batch-box-match-case = Match case
batch-box-first-only = Only the first in each name
batch-box-per-folder = Start again in each folder
batch-box-spaces = Extra spaces
batch-box-signs = Symbols names cannot have, to _

## The choices

batch-part-stem = Name
batch-part-extension = Extension
batch-part-whole = Both
batch-place-front = Start
batch-place-back = End
batch-place-at = Inside
batch-end-front = Start
batch-end-back = End
batch-letters-lower = lower
batch-letters-upper = UPPER
batch-letters-title = Each Word
batch-letters-sentence = First only

## The variables

batch-variable-name = Current Name
batch-variable-ext = Current Extension
batch-variable-parent = Containing Folder
batch-variable-n = Number
batch-variable-modified = Date Modified
batch-variable-created = Date Created
batch-variable-taken = Date Taken
batch-variable-camera = Camera
batch-variable-width = Width in Pixels
batch-variable-height = Height in Pixels
batch-variable-title = Song Title
batch-variable-artist = Artist
batch-variable-album = Album
batch-variable-track = Track Number

## Rules that cannot be followed

# $number: which rule, $why: the reason.
batch-wrong = Rule { $number }: { $why }
batch-wrong-number = { $field } takes a number from { $least } to { $most }
batch-wrong-pattern = The regular expression cannot be read
batch-wrong-complex = The regular expression is too complex
batch-wrong-long = The text is too long
batch-wrong-group = The regular expression has no group { $group }
batch-wrong-brace = A brace has no partner. Write a brace itself twice
batch-wrong-variable = There is no variable { $name }
batch-wrong-format = The format of the variable { $name } cannot be read

## What the end of a row of the table says

batch-row-twice = Same name twice
batch-row-taken = Name already exists
batch-row-empty = Empty name
batch-row-dots = Not a possible name
batch-row-long = Name too long
# $name: what the variable stands for (Date Taken).
batch-row-lacks = No value: { $name }
batch-row-not-text = Name cannot be read
batch-row-reading = Reading

## Below the table

batch-sum-changes =
    { $count ->
        [one] 1 name changes
       *[other] { $count } names change
    }
batch-sum-lacks =
    { $count ->
        [one] 1 without a value stays as it is
       *[other] { $count } without a value stay as they are
    }
batch-sum-reading =
    { $count ->
        [one] Reading 1 file
       *[other] Reading { $count } files
    }
batch-sum-troubles =
    { $count ->
        [one] 1 item cannot have its new name
       *[other] { $count } items cannot have their new names
    }
batch-sum-nothing = No name changes
batch-sum-no-rules = Add at least one rule
batch-sum-looking = Checking the folder for items with the same names
batch-sum-failed = The new names could not be worked out. Choose Apply to try again

## Proposed names

# $key: the key that changes the name of a row (F2).
batch-given = While the proposed names are used, the rules are not. Double-click a row or press { $key } to change its name

## Presets

batch-preset-last = Rules Used Last
batch-preset-keep = Save These Rules as a Preset…
batch-preset-forget = Remove a Preset
batch-preset-title = Save Preset
batch-preset-taken = A preset with this name already exists
batch-preset-full = At most { $most } presets can be kept
