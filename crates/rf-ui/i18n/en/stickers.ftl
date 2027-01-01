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
