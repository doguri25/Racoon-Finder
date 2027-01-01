# The status line of a pane (NAV-12): what is selected, the items, the filter, the free space.
# The parts are joined with " · ".

# While the files of the folder are read to be sorted by what is in them. $read / $of: the files read
# / the files to read.
status-reading = Reading file details { $read }/{ $of }
# While the folders of the list are counted, before the button Stop. $done / $of: folders that were
# counted / to count.
status-counting = Calculating folder sizes { $done }/{ $of }
# What a screen reader hears of the size of a folder. $size: "1.2 GB" or "at least 1.2 GB".
folder-size-spoken = Size { $size }
# A folder that has changed and was not counted again yet.
folder-size-before = Size { $size }, calculated earlier
# A folder that is counted for the first time.
folder-size-counting = Calculating the size
status-selected = { $count } selected
# $size: the sizes of the selected files added up.
status-size = Size { $size }
# When only folders are selected.
status-folders = { $count ->
        [one] 1 folder
       *[other] { $count } folders
    }
# Folders selected with files.
status-plus-folders = +{ $count ->
        [one] 1 folder
       *[other] { $count } folders
    }
status-items = { $count ->
        [one] 1 item
       *[other] { $count } items
    }
# $filter: the filter's text (its end may be cut), $shown / $of: the items shown / all items.
status-filter = Filter: { $filter } · { $shown }/{ $of }
# The text of the filter box is no pattern, so nothing is filtered. why is a pattern-* of notices.ftl.
status-filter-wrong = Filter: { $filter } · { $why }
# $free: a size (rounded down).
status-free = { $free } free
