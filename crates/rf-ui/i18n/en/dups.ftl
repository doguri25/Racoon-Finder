# The window that finds duplicate files (DUP-01 to 03). Its buttons and the heads of its table are in
# ui.ftl.

dups-window-failed = The window that finds duplicate files couldn't be opened
dups-window-title = Find Duplicate Files - { $app }
dups-only-disks = Duplicate files can only be found in folders on a disk

## What to look for

dups-least-none = Empty files too
dups-least-empty = No empty files
# $size: a size.
dups-least-size = { $size } or larger

## How far it is, and what came of it

dups-begin = Press Find to look for duplicate files in the folders above
dups-no-folder = Add a folder to look in
# $count: a number with separators.
dups-reading = Reading folders… { $count }
# $done, $of: numbers with separators.
dups-comparing = Comparing contents… { $done } of { $of }
dups-stopped = The search was stopped
dups-none = There are no duplicate files
dups-none-left = There are no duplicate files left
dups-refused-place = { $folder }: only folders on a disk can be searched
dups-refused-trash =
    { $os ->
        [windows] { $folder }: the Recycle Bin isn't searched for duplicates
       *[other] { $folder }: the Trash isn't searched for duplicates
    }
# $count: a number with separators.
dups-refused-many = There are more than { $count } items, too many for one search
dups-refused-folder = The folder { $folder } couldn't be read: { $reason }

## The table

# $count: how many files, $size: the size of one, $spare: what goes free when one of them stays.
dups-head-content = { $count } files · { $size } each · { $spare } to free
dups-head-name-and-size = { $name } · { $count } files · { $size } each · { $spare } to free
dups-head-name = { $name } · { $count } files
# What a screen reader says of a group. $of: how many files are in it.
dups-head-going = { $count } of { $of } chosen
# $count: how many other names (hard links) of the same file there are.
dups-other-names =
    { $count ->
        [one] 1 other name
       *[other] { $count } other names
    }

## The foot

dups-sum =
    { $groups ->
        [one] 1 group, { $files } files · { $size } to free
       *[other] { $groups } groups, { $files } files · { $size } to free
    }
dups-sum-going =
    { $count ->
        [one] 1 file chosen · { $size }
       *[other] { $count } files chosen · { $size }
    }
dups-gathering = Working out what to do…
dups-trashing =
    { $os ->
        [windows] Moving to the Recycle Bin… { $percent }%
       *[other] Moving to the Trash… { $percent }%
    }
dups-linking = Replacing with hard links… { $percent }%
dups-moving = Moving… { $percent }%
dups-queued = Waiting for the jobs before it…
dups-paused = The job is paused
dups-waiting = The job waits for an answer in the job panel of the main window
dups-away = Waiting for the connection to come back…

## What was not looked at

dups-missed-folders =
    { $count ->
        [one] 1 folder couldn't be read
       *[other] { $count } folders couldn't be read
    }
dups-missed-files =
    { $count ->
        [one] 1 file couldn't be read
       *[other] { $count } files couldn't be read
    }
dups-missed-changing =
    { $count ->
        [one] 1 file changed meanwhile
       *[other] { $count } files changed meanwhile
    }
dups-missed-online =
    { $count ->
        [one] 1 online-only file wasn't compared
       *[other] { $count } online-only files weren't compared
    }
dups-missed-one = { $place }: { $reason }

## Menus

dups-keep-oldest = Keep Only the Oldest
dups-keep-newest = Keep Only the Newest
dups-keep-shortest = Keep Only the Shortest Path
dups-keep-in = Keep Only What Is in “{ $folder }”
dups-keep-all = Clear the Choice
dups-menu-choose = Choose
dups-menu-let = Don't Choose
dups-menu-alone = Keep Only This One of the Group
dups-menu-show = Show in Pane

## What is said for a while

dups-one-stays = One file of each group has to stay
dups-chosen =
    { $count ->
        [one] 1 file is chosen
       *[other] { $count } files are chosen
    }
dups-chosen-none = This rule chooses no file
dups-nothing-to-do = Choose files first
dups-no-trash =
    { $os ->
        [windows] Nothing chosen can go to the Recycle Bin: its disk has none
       *[other] Nothing chosen can go to the Trash: its disk has none
    }
dups-no-links =
    { $os ->
        [windows] A file can only become a hard link on a disk with a Recycle Bin and with a file of its group that stays
       *[other] A file can only become a hard link on a disk with a Trash and with a file of its group that stays
    }
dups-all-there = Every chosen file is in that folder already
dups-busy = Folders can be added once the search or the job has ended
dups-asked = Answer the question first to add folders
dups-done = Everything is done
dups-failed =
    { $count ->
        [one] 1 file couldn't be done. The job panel says why.
       *[other] { $count } files couldn't be done. The job panel says why.
    }
dups-cancelled = The job was stopped

## What is asked before it begins

dups-ask-trash =
    { $os ->
        [windows]
            { $count ->
                [one] Move 1 file ({ $size }) to the Recycle Bin?
               *[other] Move { $count } files ({ $size }) to the Recycle Bin?
            }
       *[other]
            { $count ->
                [one] Move 1 file ({ $size }) to the Trash?
               *[other] Move { $count } files ({ $size }) to the Trash?
            }
    }
dups-ask-trash-says =
    { $os ->
        [windows] One file of each group stays. The space goes free once the Recycle Bin is emptied.
       *[other] One file of each group stays. The space goes free once the Trash is emptied.
    }
dups-ask-trash-go =
    { $os ->
        [windows] Move to Recycle Bin
       *[other] Move to Trash
    }
dups-ask-link =
    { $count ->
        [one] Replace 1 file ({ $size }) with a hard link?
       *[other] Replace { $count } files ({ $size }) with hard links?
    }
dups-ask-link-says =
    { $os ->
        [windows] The names stay, and share their content with the file that is kept: a change to one is a change to the other. The files themselves go to the Recycle Bin, so the space goes free once it is emptied.
       *[other] The names stay, and share their content with the file that is kept: a change to one is a change to the other. The files themselves go to the Trash, so the space goes free once it is emptied.
    }
dups-ask-link-go = Replace with Hard Links
dups-ask-move =
    { $count ->
        [one] Move 1 file ({ $size }) to the folder “{ $folder }”?
       *[other] Move { $count } files ({ $size }) to the folder “{ $folder }”?
    }
dups-ask-move-says = One file of each group stays where it is. Files of one name get numbers.
dups-ask-move-go = Move
dups-ask-not-compared = These files were found without comparing their contents: files of the same name may differ.
dups-ask-left =
    { $os ->
        [windows]
            { $count ->
                [one] 1 file stays, for its disk has no Recycle Bin.
               *[other] { $count } files stay, for their disk has no Recycle Bin.
            }
       *[other]
            { $count ->
                [one] 1 file stays, for its disk has no Trash.
               *[other] { $count } files stay, for their disk has no Trash.
            }
    }
dups-ask-left-link =
    { $os ->
        [windows]
            { $count ->
                [one] 1 file that can't become a hard link stays. That takes a disk with a Recycle Bin and with a file of the group that stays.
               *[other] { $count } files that can't become hard links stay. That takes a disk with a Recycle Bin and with a file of the group that stays.
            }
       *[other]
            { $count ->
                [one] 1 file that can't become a hard link stays. That takes a disk with a Trash and with a file of the group that stays.
               *[other] { $count } files that can't become hard links stay. That takes a disk with a Trash and with a file of the group that stays.
            }
    }
dups-ask-left-move =
    { $count ->
        [one] 1 file is in that folder already and stays as it is.
       *[other] { $count } files are in that folder already and stay as they are.
    }
