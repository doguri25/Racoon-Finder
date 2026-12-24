# The window that compares two folders and makes them alike (SYNC-01 to 04). Its buttons and the heads
# of its table are in ui.ftl.

compare-window-failed = Couldn't open the window that compares folders
compare-window-title = { $left } ↔ { $right } - { $app }

# The notices when the command cannot be used.
compare-needs-two = To compare folders, show two panes or select two folders
compare-only-disks = Only folders on a disk can be compared
compare-same-folder = Both panes show the same folder

## What each way to sync does

compare-says-update = Copies what is new or changed on the left to the right. What is only on the right, or newer there, stays as it is.
compare-says-mirror = Makes the right folder the same as the left one. What is only on the right is deleted, and files newer on the right are replaced too.
compare-says-both = Copies what is only on one side to the other, and the newer file replaces the older one. Nothing is deleted.

## The kinds of rows

compare-kind-only-left = Only on the left
compare-kind-left-newer = Newer on the left
compare-kind-differs = Different
compare-kind-right-newer = Newer on the right
compare-kind-only-right = Only on the right
compare-kind-trouble = Needs a look
compare-kind-same = The same

## What is to be done with a row

compare-act-to-right = Copy to the right
compare-act-to-left = Copy to the left
compare-act-delete = Delete
compare-act-leave = Leave as it is
compare-act-choose = Choose

## The menu of what is picked

compare-menu-to-right = Copy to Right
compare-menu-to-left = Copy to Left
compare-menu-delete = Delete
compare-menu-leave = Leave as It Is
compare-menu-planned = Follow the Sync Method
compare-menu-show = Show in Panes

## Why a row cannot be compared

compare-trouble-unread-left = Couldn't read the left one: { $reason }
compare-trouble-unread-right = Couldn't read the right one: { $reason }
compare-trouble-changing = Changed while being compared
compare-trouble-other-disk = Another disk is mounted here, so its items are left out
compare-trouble-name-twice = One side has two items that share one name on the other
compare-trouble-kind-differs = A folder on one side, a file on the other
compare-trouble-special = Neither a file nor a folder

## Progress and what came of it

compare-reading =
    { $count ->
        [one] Reading the folders… 1 item
       *[other] Reading the folders… { $count } items
    }
compare-contents = Comparing contents… { $done } of { $of }
compare-planning = Putting the work together…
compare-syncing = Syncing… { $percent }%
compare-queued = Waiting for the job before it…
compare-paused = The sync is paused
compare-waiting = Waiting for your answer in the job panel of the main window
compare-away = Waiting for the connection to come back…
compare-stopped = The comparison was stopped
compare-alike = The folders are the same
compare-empty = Both folders are empty
compare-none-shown = No items of the kinds selected above

compare-refused-same = Both sides are the same folder
compare-refused-inside = One folder is inside the other, so they can't be compared
compare-refused-place = Only folders on a disk can be compared
compare-refused-many = There are more than { $count } items, too many to compare at once
compare-refused-left = Couldn't read the left folder: { $reason }
compare-refused-right = Couldn't read the right folder: { $reason }

## The sums at the foot

# $count: how many, $size: how large.
compare-sum-to-right =
    { $count ->
        [one] 1 item to the right ({ $size })
       *[other] { $count } items to the right ({ $size })
    }
compare-sum-to-left =
    { $count ->
        [one] 1 item to the left ({ $size })
       *[other] { $count } items to the left ({ $size })
    }
compare-sum-delete =
    { $count ->
        [one] 1 item to delete
       *[other] { $count } items to delete
    }
compare-sum-choose =
    { $count ->
        [one] 1 item to choose for
       *[other] { $count } items to choose for
    }
compare-sum-none = Nothing to do

## What shows for a while

compare-choices-gone =
    { $count ->
        [one] The item you chose for follows the sync method again
       *[other] The { $count } items you chose for follow the sync method again
    }
compare-choices-lost =
    { $count ->
        [one] What you chose for 1 item no longer holds, because it changed
       *[other] What you chose for { $count } items no longer holds, because they changed
    }
compare-done = Sync finished
compare-failed =
    { $count ->
        [one] 1 item failed. The job panel says why.
       *[other] { $count } items failed. The job panel says why.
    }
compare-cancelled = The sync was stopped
compare-not-possible = That can't be done with the selected items

## What is asked before a sync

compare-ask = Sync the folders?
compare-ask-delete =
    { $count ->
        [one] Sync the folders and delete 1 item?
       *[other] Sync the folders and delete { $count } items?
    }
compare-ask-delete-left =
    { $count ->
        [one] 1 item is deleted on the left.
       *[other] { $count } items are deleted on the left.
    }
compare-ask-delete-right =
    { $count ->
        [one] 1 item is deleted on the right.
       *[other] { $count } items are deleted on the right.
    }
compare-ask-most-left = That is more than half of what is on the left. Check that these are the right folders.
compare-ask-most-right = That is more than half of what is on the right. Check that these are the right folders.
compare-ask-for-good =
    { $os ->
        [windows]
            { $count ->
                [one] 1 deleted or replaced item is not kept in the Recycle Bin, so it can't be undone.
               *[other] { $count } deleted or replaced items are not kept in the Recycle Bin, so they can't be undone.
            }
       *[other]
            { $count ->
                [one] 1 deleted or replaced item is not kept in the Trash, so it can't be undone.
               *[other] { $count } deleted or replaced items are not kept in the Trash, so they can't be undone.
            }
    }
compare-ask-no-trash =
    { $os ->
        [windows]
            { $count ->
                [one] The disk has no Recycle Bin: 1 deleted or replaced item can't be undone.
               *[other] The disk has no Recycle Bin: { $count } deleted or replaced items can't be undone.
            }
       *[other]
            { $count ->
                [one] The disk has no Trash: 1 deleted or replaced item can't be undone.
               *[other] The disk has no Trash: { $count } deleted or replaced items can't be undone.
            }
    }
compare-ask-kept =
    { $os ->
        [windows] Deleted and replaced files are kept in the Recycle Bin, so this can be undone.
       *[other] Deleted and replaced files are kept in the Trash, so this can be undone.
    }
compare-ask-hidden =
    { $count ->
        [one] This includes 1 item the table does not show now.
       *[other] This includes { $count } items the table does not show now.
    }
