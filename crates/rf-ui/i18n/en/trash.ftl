# Deleting permanently, and the Recycle Bin or Trash (OPS-03, NAV-16): confirmations, notices,
# and what can't be done in the Recycle Bin or Trash and in This PC or Computer.

## Deleting permanently

delete-permanently-title = Delete Permanently
delete-permanently-button = Delete Permanently
delete-permanently =
    Permanently delete { $count ->
        [one] 1 item
       *[other] { $count } items
    }?
    This skips the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } and can't be undone.
# In an archive.
delete-in-archive =
    Permanently delete { $count ->
        [one] 1 item
       *[other] { $count } items
    } from the archive?
    This skips the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } and can't be undone.

## Deleting items of the Recycle Bin or Trash, and emptying it. $size: the size of all the
## items, when it is known.

trash-delete-items =
    Permanently delete { $count ->
        [one] 1 item
       *[other] { $count } items
    } from the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }?
    This can't be undone.
trash-delete-items-sized =
    Permanently delete { $count ->
        [one] 1 item
       *[other] { $count } items
    } ({ $size }) from the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }?
    This can't be undone.
trash-empty-title = { $os ->
        [windows] Empty Recycle Bin
       *[other] Empty Trash
    }
trash-empty =
    Permanently delete { $count ->
        [one] the 1 item
       *[other] all { $count } items
    } in the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }?
    This can't be undone.
trash-empty-sized =
    Permanently delete { $count ->
        [one] the 1 item
       *[other] all { $count } items
    } ({ $size }) in the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }?
    This can't be undone.
trash-already-empty = The { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } is empty
# Empty Trash pressed again while it is read for the question.
trash-reading = Still reading the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }. You'll be asked before it's emptied
# Once it is emptied. $count: the items deleted (what came after the question is still there). 0:
# another app had emptied it meanwhile.
trash-emptied = { $count ->
        [0] { $os ->
            [windows] Recycle Bin
           *[other] Trash
        } emptied
        [one] { $os ->
            [windows] Recycle Bin
           *[other] Trash
        } emptied (1 item)
       *[other] { $os ->
            [windows] Recycle Bin
           *[other] Trash
        } emptied ({ $count } items)
    }
# In the strip above its list.
trash-note = { $count ->
        [one] 1 item
       *[other] { $count } items
    }
trash-note-sized = { $count ->
        [one] 1 item
       *[other] { $count } items
    } · { $size }
# $reason: an error (error-*).
trash-unreadable = Couldn't read the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }: { $reason }

## Restoring

trash-place-unknown = The original location of some items isn't known, so they can't be restored. Take them out with Restore To….
# $folder: the name of the folder all the items went into.
trash-restored-to = { $count ->
        [one] 1 item
       *[other] { $count } items
    } restored to the folder “{ $folder }”
trash-restored = { $count ->
        [one] 1 item restored to its original location
       *[other] { $count } items restored, each to its original location
    }
trash-folders-gone = { $count ->
        [one] Couldn't restore 1 item: its original folder is gone
       *[other] Couldn't restore { $count } items: their original folders are gone
    }
# After Restore All, behind the notice above and “ · ”.
trash-stay = { $count ->
        [one] 1 item stayed in the { $os ->
            [windows] Recycle Bin
           *[other] Trash
        }: its original location isn't known
       *[other] { $count } items stayed in the { $os ->
            [windows] Recycle Bin
           *[other] Trash
        }: their original locations aren't known
    }
trash-restore-elsewhere = Restore To…
# Restore To… for items in the trashes of more than one volume.
trash-restore-two-volumes = The items are in the { $os ->
        [windows] Recycle Bins
       *[other] Trash
    } of more than one { $os ->
        [macos] volume
       *[other] drive
    }, so they can't go to one folder. Take out the items of each { $os ->
        [macos] volume
       *[other] drive
    } on their own.
trash-item-not-opened = Items in the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } can't be opened. Restore them first.
computer-drive-gone = Can't find the drive. Refresh ({ $os ->
        [macos] ⌘R
       *[other] F5
    }) to read the list again.

## A disk that was connected while the app runs. $name: the disk's name; with several, their names with commas.

disk-came = “{ $name }” was connected
# The button of the notice. It opens the disk, or This PC or Computer when several came.
disk-came-open = Open
disk-came-computer = Open { $os ->
        [windows] This PC
       *[other] Computer
    }

## What can't be done in the Recycle Bin or Trash and in This PC or Computer (words::shell_blocked)
#
# $place: trash or computer. $what: what can't be done.

shell-blocked =
    Can't { $what ->
        [new_folder] create a folder
        [new_file] create a file
        [paste] paste
        [rename] rename
        [link] create links
        [copy] copy
        [cut] cut
        [transfer] copy or move
        [copy_path] copy the path
        [properties] show properties
        [open_with] open with another app
        [terminal] open a terminal
        [system_files] { $os ->
            [macos] use Finder
           *[other] use File Explorer
        }
        [preview] preview
        [share] share
        [delete] delete
        [flat_view] show everything below
        [search] search
        [pack] pack
        [convert] convert
        [collect] add to a collection
        [sticker] add a label or a tag
       *[favorite] add to Favorites
    } in { $place ->
        [trash] the { $os ->
            [windows] Recycle Bin
           *[other] Trash
        }. Items there can be restored or deleted permanently.
        [archive] this archive. { $what ->
            [favorite] The folder it is in can be added.
            [open_with] Copy it to a folder first.
            [terminal] Copy it to a folder first.
            [system_files] Copy it to a folder first.
            [share] Copy it to a folder first.
            [link] Copy it to a folder first.
            [pack] Copy it to a folder first.
            [convert] Copy it to a folder first.
            [collect] Copy it to a folder first.
            [sticker] Copy it to a folder first.
           *[other] Only the inside of a ZIP or 7z in a folder, not split, can be changed.
        }
        [collection] a collection. It lists items of other folders and is no folder itself.
        [label] the list of a label. It shows items of other folders and is no folder itself.
        [tag] the list of a tag. It shows items of other folders and is no folder itself.
       *[computer] { $os ->
            [windows] This PC
           *[other] Computer
        }. Open a drive to do it there.
    }

## Moving to the Recycle Bin or Trash

# Beside the pointer while a drag is over the Recycle Bin or Trash of the sidebar.
drop-to-trash = { $os ->
        [windows] Move to Recycle Bin
       *[other] Move to Trash
    }
trash-unavailable =
    This location has no { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }.
    Permanently delete { $count ->
        [one] 1 item
       *[other] { $count } items
    }? This can't be undone.
trash-refused =
    The { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } didn't take { $count ->
        [one] 1 item
       *[other] { $count } items
    }.
    Permanently delete { $count ->
        [one] it
       *[other] them
    }? This can't be undone.

## Copies an undo of a copy could not move to the Recycle Bin or Trash

copies-refused = The copies can't be moved to the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }. The originals are still there.
copies-delete = Permanently delete { $count ->
        [one] 1 copy
       *[other] { $count } copies
    }? This can't be undone.
copies-deleted = { $count ->
        [one] 1 copy
       *[other] { $count } copies
    } deleted permanently, so the copy is undone
copies-were-gone = The copies were already gone, so the copy is undone
copies-checking = Checking the originals…
# Why a copy was not deleted (words::copy_kept).
copy-kept-original-missing = Not deleted: the original is gone
copy-kept-original-changed = Not deleted: the original has changed
copy-kept-original-unknown = Not deleted: the original couldn't be checked
copy-kept-copy-changed = Not deleted: the copy has changed
copy-kept-copy-missing = The copy is already gone
copy-kept-copy-unknown = Not deleted: the copy couldn't be checked

## Eject (an external disk, a memory card or a disk image of This PC and of the sidebar). $name: the disk's name, $program: the name of the program that uses it, $reason: why (errors.ftl).

eject-after-job = “{ $name }” can be ejected once the job that uses its files has finished
eject-under-way = The job didn't start because its disk is being ejected
# While ejecting takes its time, and when a disk that is being ejected is to be ejected again.
eject-going = “{ $name }” is being ejected, so don't remove it yet
# The app was started from that disk.
eject-runs-here = “{ $name }” can't be ejected while this app is running from it
eject-done = “{ $name }” was ejected and can be removed now
# What there is nothing to remove of: a disk image, a shared folder of another computer.
eject-gone = “{ $name }” was ejected
eject-in-use-by = Couldn't eject “{ $name }”: { $program } is using it
eject-in-use = Couldn't eject “{ $name }”: another program is using it
eject-stays = Couldn't eject “{ $name }”: the drive didn't let go of the disk
# The system hasn't said that it is done, and may still be writing.
eject-unfinished = Couldn't check that everything was written to “{ $name }”, so don't remove it yet
eject-failed = Couldn't eject “{ $name }”: { $reason }
