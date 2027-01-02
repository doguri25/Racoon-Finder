# Errors and refusals: errors of the system, why a job refused an item, names and sizes that
# do not fit the target.

## The kind of error the system or a location gave (words::error_kind)

error-not-found = Not found
error-permission-denied = Access denied
# macOS: not the item's own permissions, but what the user has not allowed in the system's settings.
error-privacy-denied = macOS keeps this app from reading it (Full Disk Access)
error-already-exists = An item with the same name already exists
error-invalid-path = The name or path can't be used
error-not-a-directory = Part of the path is not a folder
error-is-a-directory = It is a folder, not a file
error-directory-not-empty = The folder is not empty
error-storage-full = There is not enough disk space
error-read-only = The location is read-only
error-crosses-devices = Items can't be moved to another drive in one step
error-busy = Another program is using it
error-timed-out = It took too long to answer, so it was stopped
error-disconnected = The drive or network location isn't connected
error-interrupted = The work was cut off; try again
error-file-too-large = The file is too large for this location
error-unsupported = This can't be done with this item or location
error-cancelled = Cancelled
error-password-needed = A password is needed
error-password-wrong = The password is wrong
error-damaged = The archive is damaged or in a format that cannot be read
error-swells = It unpacks to far more than it says, so it was stopped
error-archive-changed = The archive has changed since it was opened; refresh the list
error-part-missing = A part of the split archive is missing
error-out-of-memory = There is not enough memory, or it asks for too much
error-other = An unknown error occurred

# What went wrong with a server (words::server_problem).
error-login-needed = The server needs a password
error-login-refused = The user name or password is not correct
error-not-trusted = Not connected, because the server could not be verified
error-no-host = The server could not be found; check the address
error-not-that-service = The server does not accept this type of connection; check the type and port
error-too-old = The server's encryption is too old to connect
error-bad-key-file = The key file cannot be read, or its passphrase is not correct
error-server-lost = The connection to the server was lost
error-server-slow = The server did not answer in time
error-name-refused = The server refused it; check the name and your permissions
error-server-odd = The server's answer could not be understood

# $reason: one of the errors above.
error-cannot-open = Can't open: { $reason }
error-cannot-transfer = Can't copy or move: { $reason }

## Why a job refused an item (words::failure_reason)

failure-into-itself = A folder can't be copied or moved into itself
failure-no-target-folder = The target is a whole drive, so the item can't be put there
failure-target-not-a-folder = The target is not a folder
failure-too-deep = Skipped: it is too deep inside folders
failure-link-loop = The link points back to a folder that holds it, so it can't be followed
failure-too-many-links = The link leads through too many other links to follow
failure-link-changed = The link changed while it was followed
failure-absolute-link = Links in this location can't be followed
failure-unsafe-link = The link leads out of the folder it is unpacked to, so it wasn't made
failure-archive-in-itself = An archive can't be put into itself
# Why a file could not be made into another kind (CONV).
failure-convert-broken = The file is damaged, or it is not of the kind its name says
failure-convert-too-large = The file is too large to convert
failure-convert-too-much = It took too much memory or time and was stopped
failure-convert-password = It is locked with a password
failure-convert-locked = Its password has to be removed in the program it was made with first
failure-convert-nothing = The file has none of the pages or content asked for
failure-convert-not-smaller = It can't be made any smaller
failure-convert-no-codec = This computer has no codec for this format
failure-convert-no-font = No font on this computer has the letters of this document
failure-convert-no-values = The values of its formulas are not saved, so open and save it once in Excel first
failure-convert-partly = It was created without something of the original, such as a chart, a hidden sheet, subtitles or a signature
failure-convert-no-program = Converting music and videos needs FFmpeg on this computer
failure-unseen-there = Not moved: it is a hidden macOS file that wouldn't show in the archive
failure-archive-read-only = What is in this archive can't be changed
failure-not-a-regular-file = Skipped: it is a special file, such as a device or a pipe
failure-source-cut-short = The original file got shorter while it was copied, so no copy was made
failure-not-the-same = Three copies in a row didn't read back like the original, so none was kept
failure-copied-again = The copy didn't match the original and was made again, so check the disk
failure-kind-mismatch = An item with the same name exists, and a file and a folder can't replace each other
failure-no-free-name = Every numbered name is taken as well
failure-onto-itself = Not moved: the target is the folder it is already in
failure-changed-while-moved = Left as it was: the item changed while it was moved
failure-copy-gone = The copy was not at the target any more, so the original was kept
failure-kept-as-target-folder = Not deleted: the original folder is the target folder
failure-cannot-tell-own-folder = Not deleted: it can't be told whether the original folder is the target folder
failure-other-volume = Skipped: the item is on another drive
failure-trash-refused = Can't be moved to the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }
failure-deleted-not-trashed = It was deleted permanently instead of moved to the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }, and can't be brought back
failure-changed-while-deleted = Left as it was: the item changed while it was deleted
failure-overwritten = The old contents of a replaced file can't be brought back
failure-changed-since-copy = Not undone: it changed after it was made
failure-changed-since-replaced = Not undone: it has changed since, and what it replaced is still in the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }
failure-copy-partly-deleted = Part of the copy may be deleted already, so the rest can't be compared safely and was left
failure-changed-since-compared = Left as it was: it changed after the folders were compared
failure-kept-for-what-did-not-come = Left as it was, not deleted for good, because something else could not be copied
failure-changed-since-found = Left as it was: it changed after the duplicates were found
failure-none-would-be-left = Left as it was: the file to keep is gone, has changed, or is this very file
failure-only-in-trash = It could not be put back in its place and is in the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    }
failure-no-more-names = No more hard links: the file has as many names as this disk allows
failure-changed-since-created = Not undone: it became another kind of item after it was created
failure-not-empty = Not undone: something was put in it after it was created
failure-trash-location-unknown = Can't be undone: where it went in the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } is not known
failure-across-locations = Renaming can't move an item to another location
failure-link-not-local = Links can only be made on this computer's drives
failure-link-needs-privilege = To make symbolic links, turn on Developer Mode or run as administrator
failure-link-target-missing = What the link points to is missing
failure-changed-since-linked = Not undone: the link changed or another item took its place
failure-left-aside = It is left under a temporary name, and gets its own back when you undo this or restart the app
failure-temp-left-behind = A temporary file couldn't be deleted and is left behind
# A file to unpack is no archive, and an item in an archive cannot be unpacked.
failure-no-archive = It isn't an archive or is in a format that can't be read here
failure-compressed-unknown = It is compressed in a way that can't be unpacked here
failure-trash-item-changed = The { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } has changed. Refresh the list and try again.
failure-original-folder-gone = The original folder is gone. Restore To… can put it in another folder.
failure-left-the-trash = It's no longer in the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } (another app restored or deleted it). Refresh the list.
failure-restore-never-replaces = Restoring never replaces an item that is in its place
failure-unknown = Couldn't be processed, for an unknown reason

## What does not fit the target: the fact (words::issue_kind)

# $char: the character in quotes (‘:’), or its code (U+0001).
issue-invalid-character = The name has the character { $char }, which the target doesn't allow
issue-reserved-name = Windows uses this name for a device (CON, NUL and others)
issue-trailing-dot-or-space = The name ends with a dot or a space
issue-name-too-long = The name is too long
issue-path-too-long = The path is too long
# $size, $max: sizes (rounded up, rounded down).
issue-file-too-large = The file is larger than the target can hold ({ $size }, at most { $max })
# $other: the name of the item that is there.
issue-case-collision = An item “{ $other }” that differs only in upper and lower case already exists
# $needed, $available: sizes (rounded up, rounded down).
issue-not-enough-space = The target drive doesn't have enough space ({ $needed } needed, { $available } free)
# $size, $packed: sizes (unpacked, of the archive).
issue-inflates = It unpacks to { $size }, far more than the archive has ({ $packed })
issue-unknown = The item doesn't fit the target

# The fact ($issue), then what it means for the item ($consequence).
issue-and-consequence = { $issue }. { $consequence }

## When a job refused a name or an item for it (words::failure_reason)

refused-name-too-long = Make it shorter
refused-path-too-long = Use a folder nearer the top or a shorter name
refused-name = This name can't be used
refused-no-space = Free up space or choose another location
refused-other = It can't be put in this location

## The review a transfer shows before it writes (words::preflight_issue)

preflight-no-space = If it goes on, it may stop halfway for lack of space
preflight-inflates = It may be made to fill the disk, so go on only if you trust it
preflight-warning = As it is, it may be hard to open on Windows
preflight-blocked = This item can't be put in the target

## The window of the review (words::preflight_title, words::preflight_line)

preflight-title = Some items don't fit the target
# $name: the item's name, $issue: the fact (issue-*), $follows: what follows (preflight-*).
preflight-line =
    { $name }: { $issue }.
    { $follows }
