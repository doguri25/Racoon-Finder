# Drag and drop (DND): the words beside the pointer, why a drop is refused, items dragged from
# another app, favorites.

## Beside the pointer: what a drop does. $folder: the name of the folder the items go into.

drop-badge-move = Move → { $folder }
drop-badge-copy = Copy → { $folder }
drop-badge-ask = Ask on Drop → { $folder }
drop-badge-link = Create Link: { $folder }
# $folder: the name of a collection. The items stay where they are, and are only put in it.
drop-badge-collect = Add to Collection → { $folder }
# $folder: what a label or a tag is called. The items stay where they are, and only get it.
drop-badge-label = Add Label → { $folder }
drop-badge-tag = Add Tag → { $folder }
# When the keys held refuse the drop.
drop-badge-refused = Can't drop here
# Over Convert in the toolbar: what the files become is asked once they are dropped.
drop-converts = Convert to Another Format

## Why a drop is refused (words::drop_refused)

drop-refused = Can't drop here
drop-refused-into-source = Can't drop here: it is the dragged folder or inside it
drop-refused-same-folder = Can't drop here: the items are already in this folder
drop-refused-not-a-folder = Can't drop here: it is not a folder
drop-refused-shell-place = Can't drop here: nothing can be put in the { $os ->
        [windows] Recycle Bin list or This PC
       *[other] Trash list or Computer
    }
drop-refused-in-archive = Can't drop here: this archive can only be read
# While items of an archive are dragged over the favorites or the Recycle Bin or Trash.
drop-refused-from-archive = Can't drop here: items of an archive only go into a folder
drop-refused-deep-list = Can't drop here: this list shows all subfolders. Drop on a folder in it
drop-refused-in-collection = Can't drop here: the items are already in this collection
# While rows of a collection are dragged over the Recycle Bin or Trash of the sidebar.
drop-refused-from-collection = Can't drop here: choose Remove from Collection or Move Originals to { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } in the menu
drop-refused-has-label = Can't drop here: the items already have this label
drop-refused-has-tag = Can't drop here: the items already have this tag
# While rows of the list of a label or a tag are dragged over the Recycle Bin or Trash of the sidebar.
drop-refused-from-wearing = Can't drop here: this list shows items of many places. Choose Move Originals to { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } in the menu
drop-refused-foreign-to-trash = Can't drop here: move items from another app to the { $os ->
        [windows] Recycle Bin
       *[other] Trash
    } in that app

## Items dragged from another app

drop-no-paths = Can't drop here: none of the paths can be taken
dropped-left-out = { $count ->
        [one] 1 dragged item was skipped: its path can't be taken
       *[other] { $count } dragged items were skipped: their paths can't be taken
    }
dropped-skipped = Nothing was taken: { $count ->
        [one] the dragged item has a path
       *[other] all { $count } dragged items have paths
    } that can't be taken

## Favorites and recent folders (NAV-05)

sidebar-recent = Recent Folders
drop-keeps = Add to Favorites
drop-only-folders = Only folders can be added to Favorites
drop-favorites-no-links = Release the link key and drop to add the folders to Favorites
favorite-already = Already in Favorites: { $name }
favorite-rename-title = Rename Favorite
