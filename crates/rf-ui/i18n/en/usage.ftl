# The window that shows what takes the room of a disk. Its buttons and column heads are in ui.ftl.

usage-window-failed = The disk usage window couldn't be opened
# $folder: the name of the folder or drive that is counted.
usage-window-title = Disk Usage: { $folder } - { $app }
usage-only-disks = Usage can only be shown for folders on a disk

## Progress

# $files: a number grouped with commas, $size: what was found so far.
usage-counting =
    { $files ->
        [one] Counting… 1 file, { $size }
       *[other] Counting… { $files } files, { $size }
    }
usage-entering = Reading the folder “{ $name }”…
# When a folder is entered that was too deep to be counted before.
usage-counting-first =
    { $files ->
        [one] Counting the folder “{ $name }”… 1 file, { $size }
       *[other] Counting the folder “{ $name }”… { $files } files, { $size }
    }
usage-stopped = The count was stopped. Only what was found until then is shown.
usage-failed = The count couldn't be finished

## When there is nothing to draw

usage-begun = The count has begun
usage-stopped-at-once = The count was stopped
usage-empty = This folder is empty
usage-no-bytes = No file here takes any room
# Something in it was left out or couldn't be read, and nothing else in it takes room.
usage-unknown = It isn't known how much this folder holds
usage-folder-unreadable = This folder couldn't be read: { $reason }
usage-folder-online = This folder is online only, so it wasn't looked into

## At the foot. Several are joined with " · ".

usage-sum =
    { $files ->
        [one] { $size } · 1 file
       *[other] { $size } · { $files } files
    }{ $folders ->
        [one] , 1 folder
       *[other] , { $folders } folders
    }
usage-changed = Something has changed here
# After a whole drive was counted. $used: what the system says is used, $found: the size of the files found.
usage-found = Found { $found } of the { $used } in use
# A file with several names (hard links) counts for each, and an online-only file counts undownloaded.
usage-found-more = Found { $found }, more than the { $used } in use (hard links and online-only files count too)
# $count: a number grouped with commas.
usage-unreadable =
    { $count ->
        [one] 1 folder couldn't be read
       *[other] { $count } folders couldn't be read
    }
usage-online =
    { $count ->
        [one] 1 folder isn't downloaded yet and was left out
       *[other] { $count } folders aren't downloaded yet and were left out
    }
usage-elsewhere =
    { $count ->
        [one] 1 folder is on another drive and was left out
       *[other] { $count } folders are on other drives and were left out
    }

## The list and the tiles

# A size that was not counted to the end: 1.2 GB+
usage-size-more = { $size }+
# The same as a screen reader says it.
usage-size-at-least = at least { $size }
usage-size-unknown = Unknown
usage-share-small = under 1%
# $count: a number grouped with commas.
usage-rest =
    { $count ->
        [one] 1 other
       *[other] { $count } others
    }
# What a screen reader says of a row. $share: how much of the folder it is (12%), $kind: one of the kinds below.
usage-row-file = { $name }, { $size }, { $share }, { $kind }
usage-row-folder = { $name } folder, { $size }, { $share }, mostly { $kind }
# A folder without a file that takes room.
usage-row-bare = { $name } folder, { $size }, { $share }
usage-row-online = { $name } folder, online only and not counted

## The kinds: what the colors of the tiles mean. That of a folder is the one that takes most of its room.

usage-kind-folder = Folder
usage-kind-picture = Pictures
usage-kind-video = Videos
usage-kind-sound = Sound
usage-kind-document = Documents
usage-kind-code = Code
usage-kind-archive = Archives
usage-kind-other = Other files

## Menus

usage-menu-show = Show in Pane
