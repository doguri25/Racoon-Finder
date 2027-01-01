# The window's notices and the words of the panes and views: folder lists, views,
# selecting by pattern, navigation sync, tabs, settings.

## Locations and folder lists

notice-remote-location = This kind of location isn't supported yet
# The list of subfolders (›).
tree-loading = Loading…
tree-no-subfolders = No subfolders
tree-links-unexamined = Some links were not checked
# Under the list of the address bar: how many folders it leaves out.
tree-more-folders = and { $count } more
drop-moved = The list changed, so the drop would land elsewhere. Drag the items again
notice-system-menu-moved = The list changed, so the command chosen in the Windows menu was not run. Open the menu again and choose a command
# $to: parent (the folder above) or home (the home folder).
notice-folder-gone =
    The folder “{ $name }” is gone, so the pane went to { $to ->
        [parent] the folder above it
       *[home] the home folder
    }
notice-archive-gone =
    The archive “{ $name }” is gone, so the pane went to { $to ->
        [parent] the folder it was in
       *[home] the home folder
    }
notice-folder-gone-sync-off =
    The folder “{ $name }” is gone, so the pane went to { $to ->
        [parent] the folder above it
       *[home] the home folder
    } and navigation sync was turned off
# $path: the path, its middle left out.
notice-start-folder-gone = Can't find the folder to open: { $path }
# Places another program asked to open at once. $most: how many open at most, $left: how many did not.
notice-places-left-out = Opened { $most } places, the most at once, and left out { $left } more
notice-background-failed = The system is low on resources, so the work couldn't start. Try again in a moment
notice-sort-failed = Couldn't sort this folder, so it keeps its earlier order

## The view of a folder

notice-computer-view-fixed = { $os ->
        [windows] This PC
       *[other] Computer
    } shows its drives as tiles only
view-applied-below = “{ $name }” and its subfolders now show in this view
view-apply-title = Apply to Subfolders
view-apply-below =
    Apply the view of “{ $name }” to its subfolders too?
    { $count ->
        [one] The view set for 1 subfolder will be removed.
       *[other] The views set for { $count } subfolders will be removed.
    }
view-apply-button = Apply
view-reset = The view of “{ $name }” was reset
view-not-kept = The path is too long to remember the view of this folder

## Selecting

select-no-extension = “{ $name }” has no extension
pattern-uncounted = Couldn't count the matches. Press Select to select them anyway
pattern-count = { $count ->
        [one] 1 match
       *[other] { $count } matches
    }
pattern-counting = Counting…
pattern-too-long = The pattern is too long (up to { $max } characters)
pattern-invalid = This is not a valid regular expression
pattern-too-complex = The pattern is too complex. Make it shorter

## Navigation sync, panes, tabs

sync-on = Navigation sync is on
sync-off = Navigation sync is off
sync-no-folder = The other pane has no folder “{ $name }”, so navigation sync was turned off
sync-cannot-follow = The other pane can't follow, so navigation sync was turned off
sync-off-by-swap = The panes were swapped, so navigation sync was turned off
pane-one-only = Not available with one pane
tab-last-stays = The last tab of a pane can't be moved
tab-moved-to-hidden = The tab moved to the hidden pane. View ▸ Layout ▸ Dual Pane (F12) shows it

## Settings

settings-not-saved = Couldn't save the settings. The tabs and view settings may not come back next time
settings-unreadable = Couldn't read the settings file, so the app started with the defaults. Changes made now won't be saved
# $path: where the settings file was moved to.
settings-backed-up = The settings file couldn't be read, so it was set aside and the app started with the defaults: { $path }

## The file of the labels and tags

labels-not-saved = Couldn't save the labels and tags, so what was changed now may not come back next time
labels-unreadable = The file of the labels and tags can't be read or copied, so changes to them won't be saved this time
labels-newer = A newer version of the app saved the file of the labels and tags, so this version neither reads nor saves it
# $path: where the damaged file was copied to.
labels-damaged = The file of the labels and tags is damaged, so the app took what it could read and kept the file as it was: { $path }
# Nothing could be read of the file, so what it was before the last day it was saved on was read.
labels-older = The file of the labels and tags is missing, so the app started with an older copy
labels-older-copied = The file of the labels and tags can't be read, so the app started with an older copy and kept the file as it was: { $path }
# After a change of labels or tags was undone, or done again.
labels-undone = { $count ->
        [one] Undid the label change of 1 item
       *[other] Undid the label changes of { $count } items
    }
labels-redone = { $count ->
        [one] Redid the label change of 1 item
       *[other] Redid the label changes of { $count } items
    }
tags-undone = { $count ->
        [one] Undid the tag change of 1 item
       *[other] Undid the tag changes of { $count } items
    }
tags-redone = { $count ->
        [one] Redid the tag change of 1 item
       *[other] Redid the tag changes of { $count } items
    }
# An undo or a redo finds that all of the items have other labels or tags by now.
labels-changed-since = The labels have changed since, so there is nothing to undo or redo
tags-changed-since = The tags have changed since, so there is nothing to undo or redo

## Replacing File Explorer (Windows): turned on and off in the settings and by --winx on|off

winx-on = Folders now open in this app instead of File Explorer. Hold the escape key while opening one to use File Explorer this once
winx-off = File Explorer replacement is off. Folders open in File Explorer again
# After "Make … the Default Again" in the settings. The second when there was nothing to put back.
system-explorer-back = { $os ->
        [macos] This app is no longer the default. Unless another app has taken its place, folders open in Finder (in apps that are open now, once they restart)
       *[other] This app is no longer the default. Unless another app has taken its place, folders open in File Explorer
    }
system-explorer-already = This app isn't the default file manager, so there was nothing to put back
winx-updated = File Explorer replacement was registered again with the new settings
# $reason: one line of an error, in English.
winx-failed = Couldn't change the File Explorer replacement: { $reason }
winx-portable = A portable copy can't replace File Explorer
winx-no-launcher = File Explorer can't be replaced: rf-open.exe isn't beside the app
winx-no-launcher-off = rf-open.exe isn't beside the app, so File Explorer replacement was turned off. Folders open in File Explorer again
winx-not-here = Replacing File Explorer is only available on Windows
winx-app-running = The app is running, so nothing was changed. Quit it and try again
winx-settings-unreadable = The settings file can't be read, so nothing was changed
# Arguments not understood. The argument names and exit code numbers are not translated.
winx-usage = Usage: --winx on|off (exit codes: 0 done, 1 failed, 2 portable, not Windows or bad arguments, 3 app running)

## The file viewer (macOS)

viewer-on = "Reveal in Finder" of other apps now opens here. Apps that are running now follow once they start again
viewer-off = "Reveal in Finder" of other apps opens where it did before
# $reason: one line of an error, in English.
viewer-failed = Couldn't change the app that opens "Reveal in Finder": { $reason }

## The resident mode (Windows, macOS): turned on and off in the settings and by --resident-setting on|off

resident-on = { $os ->
        [windows] The app now starts at sign-in without a window, and stays in the tray when you close its last one. To end it, choose Exit on its tray icon
        [macos] The app now opens at login without a window, and stays in the menu bar when you close its last one. To end it, choose Quit on its menu bar icon
       *[other] The app now starts at sign-in without a window, and stays in the tray when you close its last one. To end it, choose Quit on its tray icon
    }
resident-off = The app no longer starts at sign-in, and ends when you close its last window
# $reason: one line of an error, in English.
resident-failed = Couldn't change whether the app starts at sign-in: { $reason }
resident-blocked = { $os ->
        [macos] Only an app in the Applications folder can open at login
       *[other] A portable copy can't start at sign-in
    }
resident-not-here = Starting at sign-in is only available on Windows and macOS
# Arguments not understood. The argument names and exit code numbers are not translated.
resident-usage = Usage: --resident-setting on|off (exit codes: 0 done, 1 failed, 2 not available here or bad arguments, 3 app running)

## My theme (THEME-05)

theme-file-taken = Your theme is now { $name }
theme-file-saved = Theme saved: { $name }
theme-file-not-saved = Couldn't save the theme: { $reason }
theme-file-unread = Couldn't use the theme file: { $reason }
theme-file-large = This file is too large to be a theme
theme-file-syntax = This file isn't in the theme format (TOML)
theme-file-missing = The theme file has no { $key }
theme-file-unknown = The theme file has an entry no theme has: { $key }
theme-file-invalid = The theme file's value for { $key } can't be used
theme-file-faint = The theme file's { $key } is too close to its background to read
theme-file-left = Your theme file can't be used, so a theme of light shows instead
