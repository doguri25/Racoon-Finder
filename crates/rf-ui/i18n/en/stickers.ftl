# Color labels and tags (META).

## What the labels are called: one that the user gave no name is called by its color.

label-red = Red
label-orange = Orange
label-yellow = Yellow
label-green = Green
label-blue = Blue
label-purple = Purple
label-gray = Gray

## The filter by labels and tags: the chips beside the filter box and the status line, and the menu. $name: what the label or the tag is called.

filter-chip-any = Any label or tag
filter-chip-label = Label { $name }
filter-chip-tag = Tag { $name }
# What a screen reader says for a chip.
filter-says-any = Showing only items with a label or a tag
filter-says-label = Filtering by label { $name }
filter-says-tag = Filtering by tag { $name }
# The × of a chip.
filter-drop-any = Stop showing only items with a label or a tag
filter-drop-label = Stop filtering by label { $name }
filter-drop-tag = Stop filtering by tag { $name }
# A label or a tag in the menu. $count: how many items of this folder have it.
filter-menu-item = { $name } ({ $count })

## Giving them and taking them off

# There was no room for some items. $count: how many stay as they were. $items: the most items that can have any. $tags: the most tags of one item. $kinds: the most different tags.
labels-over = At most { $items } items can have a label or a tag, so { $count } { $count ->
        [one] item was
       *[other] items were
    } left as { $count ->
        [one] it was
       *[other] they were
    }
tags-over = At most { $items } items can have tags, each { $tags }, and { $kinds } different ones in all, so { $count } { $count ->
        [one] item was
       *[other] items were
    } left as { $count ->
        [one] it was
       *[other] they were
    }

# An undo or a redo was asked for before the last change of labels or tags was done.
stickers-busy = Labels or tags are being changed, so try again when it's done

## The window with the tags (META-02)

# What a screen reader says for a chip. That of a tag all items have is filter-chip-tag.
tag-says-some = Tag { $name }, on some of the items only
tag-says-taken = Tag { $name }, removed
# Why what was typed is no tag. $most: the limit.
tag-too-long = A tag can have at most { $most } characters
tag-too-many = An item can have at most { $most } tags

## The window with the names of the labels

# What a screen reader says for a field. $name: the label's color.
label-field = Name of the { $name } label
label-name-too-long = The name of a label can have at most { $most } characters

## The list of a label or a tag: all items that have it, whatever folder they are in. $kind: label or tag. $name: what it is called. $count: how many items.

# The head in the sidebar.
place-stickers = Labels and Tags
worn-empty = No item has this { $kind ->
        [tag] tag. Drop files or folders here, or use Label and Tags in their menu
       *[label] label. Drop files or folders here, or use Label and Tags in their menu
    }
# After a drop or a paste into the list, or a drop on its row in the sidebar.
worn-given = Added the { $kind ->
        [tag] tag
       *[label] label
    } “{ $name }” to { $count ->
        [one] 1 item
       *[other] { $count } items
    }
worn-has-them = All of them already have the { $kind ->
        [tag] tag
       *[label] label
    } “{ $name }”
# When some of them can't have it. $left: how many.
worn-left-out = { $count ->
        [0] No other item got the { $kind ->
            [tag] tag
           *[label] label
        } “{ $name }”: { $left } missing or not a file or folder on a disk
       *[other] Added the { $kind ->
            [tag] tag
           *[label] label
        } “{ $name }” to { $count ->
            [one] 1 item
           *[other] { $count } items
        }. Skipped { $left } that are missing or can't have it
    }
worn-taken-off = Removed the { $kind ->
        [tag] tag
       *[label] label
    } “{ $name }” from { $count ->
        [one] 1 item. The original stays where it is
       *[other] { $count } items. The originals stay where they are
    }
# When the original of one of them is missing.
worn-taken-off-gone = Removed the { $kind ->
        [tag] tag
       *[label] label
    } “{ $name }” from { $count ->
        [one] 1 item
       *[other] { $count } items
    }
# It was to come off, or to be called otherwise, and no item has it.
worn-by-none = No item has the { $kind ->
        [tag] tag
       *[label] label
    } “{ $name }”
worn-nothing-gone = No item of this list is missing
originals-left = { $count ->
        [one] 1 item was left where it is: its drive or server isn't connected
       *[other] { $count } items were left where they are: their drives or servers aren't connected
    }

## What can't be done in such a list (the rest is shell-blocked in trash.ftl)

worn-deletes-nothing = The list of a { $kind ->
        [tag] tag
       *[label] label
    } doesn't delete originals permanently. Delete them in the folder they are in
worn-moves-nothing = Items can't be moved into the list of a { $kind ->
        [tag] tag. Paste to give them the tag
       *[label] label. Paste to give them the label
    } and leave the originals where they are

## The windows that rename a tag, and take a label or a tag off all items

tag-rename-title = Rename Tag
tags-merge-title = Merge Tags
# $to: the tag there is already. $count: how many items have it.
tags-merge = { $count ->
        [one] 1 item already has
       *[other] { $count } items already have
    } the tag “{ $to }”. Merge “{ $from }” into it?
tags-merge-button = Merge
worn-take-off-title = Remove { $kind ->
        [tag] Tag
       *[label] Label
    } from All Items
worn-take-off = Remove the { $kind ->
        [tag] tag
       *[label] label
    } “{ $name }” from { $count ->
        [one] 1 item? The original stays where it is
       *[other] { $count } items? The originals stay where they are
    }
worn-take-off-button = Remove
