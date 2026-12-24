# Names: of a new folder and a new file, the windows that ask for a name, and the names of the
# items a confirmation lists.

name-new-folder = { $os ->
        [macos] untitled folder
       *[other] New folder
    }
name-new-folder-title = New Folder
# The name of an empty text file. Keep its extension, .txt.
name-new-file = New Text File.txt
name-new-file-title = New File
name-rename-title = Rename
# $char: the character in quotes (‘:’), or its code (U+0001).
name-has-character = A name can't contain the character { $char }
name-is-dots = ‘.’ and ‘..’ can't be used as names

## The names of a confirmation: up to three in quotes, joined with ", ", then how many more.

names-quoted = “{ $name }”
names-more = and { $count } more

# The notice after many names were changed.
names-renamed = { $count ->
        [one] Renamed 1 item
       *[other] Renamed { $count } items
    }

## Joining split names (I18N-04): the window that Join Split Names… of the menu opens, and the
## notice at the end.

compose-title = Join Split Names
compose-button = Join
# When $count of the items chosen have names of split Hangul letters.
compose-names =
    Join the split Hangul letters in { $count ->
        [one] 1 name
       *[other] { $count } names
    }?
    The letters and the files' contents stay the same, and you can undo it.
# When the names chosen are all whole, and $count of the items are folders.
compose-in-folders =
    Find the names with split Hangul letters in { $count ->
        [one] 1 folder
       *[other] { $count } folders
    } and join them?
    The letters and the files' contents stay the same, and you can undo it.
compose-inside = Join the names in the folders too
compose-done = { $count ->
        [one] 1 name joined
       *[other] { $count } names joined
    }
compose-nothing = There are no names with split Hangul letters
