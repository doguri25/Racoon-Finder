# Collections (FIND-07): items of many folders in one list, without moving them.

# The head in the sidebar, and what comes before the name of a collection in the address bar
# (Collections\Photos).
place-collections = Collections

## Putting in and taking out. $name: the name of the collection.

# $count: how many items were put in.
collection-kept = { $count ->
        [one] Added 1 item to “{ $name }”
       *[other] Added { $count } items to “{ $name }”
    }
collection-has-them = Already in “{ $name }”
# What was dropped or pasted is not there, is a drive, or has a path this app can't use. $left: how many
# were not put in.
collection-left-out = { $count ->
        [0] There is nothing to add to “{ $name }”. Only files and folders can be added
        [one] Added 1 item to “{ $name }”. Skipped { $left } that can't be added
       *[other] Added { $count } items to “{ $name }”. Skipped { $left } that can't be added
    }
# $most: how many items one collection can have, $all: how many all of them can have.
collection-full = { $count ->
        [0] “{ $name }” can't take more. One collection holds up to { $most } items, and all of them { $all }
        [one] Added 1 item to “{ $name }” and left out { $left }. One collection holds up to { $most } items, and all of them { $all }
       *[other] Added { $count } items to “{ $name }” and left out { $left }. One collection holds up to { $most } items, and all of them { $all }
    }
collection-taken-out = { $count ->
        [one] Removed 1 item from the collection. The original stays where it is
       *[other] Removed { $count } items from the collection. The originals stay where they are
    }
collection-put-back = { $count ->
        [one] Put 1 item back in the collection
       *[other] Put { $count } items back in the collection
    }
collection-nothing-gone = No item of this collection is missing

## What can't be done in a collection (the rest is shell-blocked in trash.ftl)

collection-deletes-nothing = A collection doesn't delete originals permanently. Delete them in the folder they are in
collection-moves-nothing = Items can't be moved into a collection. Paste to add them and leave the originals where they are
collection-gone = This collection no longer exists
original-gone = The original can't be found. Another app may have moved or deleted it
original-offline = The drive or server the original is on isn't connected. Connect it, then refresh

## The file the collections are kept in

collections-not-saved = Couldn't save the collections. What was changed now may not come back next time
collections-unreadable = Couldn't read the file of the collections, so the app started without them. Collections made now won't be saved
# $path: where the file was moved to.
collections-backed-up = The file of the collections couldn't be read, so it was set aside and the app started without them: { $path }
