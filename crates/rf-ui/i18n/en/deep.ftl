# The list of everything below a folder (FIND): the strip above it, the empty list, and what is
# not done in it.

## The strip: what the list is (words::deep_title).

deep-title-files = Files in all subfolders
deep-title-items = Everything below this folder
deep-title-by-folder = Files in all subfolders, by folder
# The name on the tab and in the history menu. $name: the folder's name.
deep-place-flat = { $name } (with subfolders)
deep-place-search = { $name } (search)
# The Path column: an item right in the folder of the list.
deep-here = This folder

## The strip: how many, and how far it is. The parts are joined with " · " (words::deep_note).

deep-found =
    { $count ->
        [one] { $count } item
       *[other] { $count } items
    }
# While folders are being read.
deep-going =
    { $count ->
        [one] reading, { $count } folder so far…
       *[other] reading, { $count } folders so far…
    }
# Once the user stopped it.
deep-stopped =
    { $count ->
        [one] stopped after { $count } folder
       *[other] stopped after { $count } folders
    }
# $count: the most a list holds.
deep-limited = only the first { $count } are shown
# Grouped by folder: the number before it counts the files alone.
deep-limited-folders = only the first { $count }, folders included, are shown
deep-unread-folders =
    { $count ->
        [one] { $count } folder could not be read
       *[other] { $count } folders could not be read
    }
deep-unread-files =
    { $count ->
        [one] { $count } file could not be read
       *[other] { $count } files could not be read
    }

## Without rows

deep-empty-going = Reading the subfolders…
deep-empty-files = There are no files here or in the subfolders
deep-empty-items = There is nothing below this folder
deep-empty-search = Nothing here matches the search

## What is not done

# $key: the key of Up.
deep-blocked =
    { $what ->
        [new_folder] You cannot make a new folder
        [new_file] You cannot make a new file
       *[paste] You cannot paste
    } in a list of all subfolders. Press Up ({ $key }) to go back to the folder

# $name: the item's name, $key: the key of Show Hidden Files.
location-hidden = “{ $name }” is hidden, so the folder’s list does not show it. Show Hidden Files ({ $key }) shows it
# A protected item does not show with hidden files either.
location-protected = “{ $name }” is protected by the system, so the folder’s list does not show it
