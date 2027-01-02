# The words of the window (I18N-01): each property of the Slint global `Tr` (ui/tr.slint) is a key
# of this file (`Tr.command-new-folder` ↔ `command-new-folder`), which Rust fills as the window is
# made (`ui_bridge::speak`). These take no argument but `$os`; words with a name or a number in
# them are made by Rust and given to the window (screen.ftl). Menus and buttons are in title case,
# as the messages that name them quote them (View ▸ Layout ▸ Dual Pane).

## The toolbar

toolbar-back = Back
toolbar-forward = Forward
toolbar-up = Up
# After Back's and Forward's tooltip, with its key.
toolbar-visits = Recent Locations
toolbar-delete = Delete
# The button that makes files into other kinds (CONV). Files are dropped on it, or chosen before it is pressed.
toolbar-convert = Convert
toolbar-convert-note = drop files here, or select them and press
toolbar-select = Select
toolbar-view = View
toolbar-filter = Filter
filter-menu-name = Filter By
filter-wildcards = Wildcards (*, ?)
filter-text = Plain Text
filter-regex = Regex
filter-worn = Filter by Label or Tag
filter-worn-any = All with a Label or Tag
# Opens the search window (FIND-02): in the filter box's menu and in a folder's.
command-search = Find in Subfolders…

## Commands: the toolbar and the menus of items and folders

command-new-folder = New Folder
command-copy-to = Copy To…
command-move-to = Move To…
command-rename = Rename
# For several items.
command-rename-many = Rename Items…
command-compose-names = Join Split Names…
command-compare = Compare Folders…
command-dups = Find Duplicates…
command-usage = Show Disk Usage
command-undo = Undo
# What they are called when a change of labels or tags was the last thing that was done.
command-undo-label = Undo Label
command-undo-tags = Undo Tags
command-redo = Redo
command-cut = Cut
command-copy = Copy
command-paste = Paste
# macOS's paste that moves (⌥⌘V); the other systems have none.
command-paste-move = Move Item Here
command-copy-path = Copy Path
command-create-link = Create Link
command-share = Share…
command-new-file = New File
command-new-text-file = Empty Text File
command-open = Open
command-run-as-admin = Run as Administrator
command-open-with = Open With…
# A document or app file that is an archive too (docx, jar), and an archive that opens as a folder.
command-open-as-archive = Open as Archive
command-open-in-app = Open in Default App
# The menu of archives (ARC-05): one item at the top comes out as it is, more into a new folder.
command-unpack = Unpack Automatically
# The submenu of the other ways, and the toolbar's button in an archive.
command-unpack-ways = Unpack
command-unpack-here = Unpack Here
command-unpack-to = Unpack To…
# What is chosen in an archive, into the folder the archive is in.
command-unpack-beside = Unpack Beside Archive
# Opens the window that makes an archive (ARC-03). The item that asks nothing is pack-into in
# pack.ftl.
command-pack = Pack…
# Makes files of another kind (CONV): the title of the submenu, and its items.
command-convert = Convert
convert-one-pdf = One PDF
convert-pages-jpg = Each Page as JPG
convert-pages-png = Each Page as PNG
convert-pick = Extract Pages…
convert-merge = Merge Into One PDF
convert-lock = Lock with Password…
convert-unlock = Remove Password
convert-text = Text Only (TXT)
convert-csv = CSV for Excel
convert-sound = Sound Only (MP3)
convert-gif = GIF (First 15 Seconds)
convert-smaller = Reduce File Size
convert-smaller-well = Keep It Looking Good
convert-at-most-1 = 1 MB or Less
convert-at-most-2 = 2 MB or Less
convert-at-most-5 = 5 MB or Less
convert-at-most-10 = 10 MB or Less
# A submenu: how many pixels the long side of a picture is to have.
convert-sides = Shrink the Long Side
convert-no-program = Install FFmpeg to Convert These
command-quick-look = Quick Look
command-show-photos = View in Photo Viewer
command-show-text = View in Text Viewer
command-show-pdf = View in PDF Viewer
command-open-terminal = Open in Terminal
# In a list of many folders: opens the folder an item is in, in a new tab.
command-open-location = Open File Location
# The system's own file manager (WINX-08), also while the app stands in for File Explorer.
command-system-files = { $os ->
        [macos] Open in Finder
       *[other] Open in File Explorer
    }
command-add-favorite = Add to Favorites
# Collections (FIND-07): items of many folders in one list, without moving them. The menu lists them.
command-collect = Add to Collection
command-new-collection = New Collection…
# The sub-menu that gives the items a label with a color, and tags, with what is in it (META).
command-stickers = Label and Tags
command-label-off = Remove Label
command-tags = Edit Tags…
command-label-names = Rename Labels…
# In a collection's menu: out of the list only. The originals stay.
command-take-out = Remove from Collection
# Delete in the list of a tag. In that of a label it is command-label-off.
command-tag-off = Remove Tag
command-take-out-missing = Remove All Missing Items
command-trash-originals = { $os ->
        [windows] Move Originals to Recycle Bin
       *[other] Move Originals to Trash
    }
command-trash = { $os ->
        [windows] Move to Recycle Bin
       *[other] Move to Trash
    }
command-delete-permanently = Delete Permanently
# The app's own properties window.
command-properties = Properties
# The system's (Windows' Properties, Finder's Get Info).
command-system-properties = { $os ->
        [windows] Properties in File Explorer
        [macos] Get Info in Finder
       *[other] Open System Properties
    }
# Windows' own menu (Shift+F10).
command-more-options = Show More Options
command-restore = { $os ->
        [macos] Put Back
       *[other] Restore
    }
command-restore-to = Restore To…
command-eject = Eject
command-delete-from-trash = Delete Permanently…
command-empty-trash = { $os ->
        [windows] Empty Recycle Bin…
       *[other] Empty Trash…
    }
command-restore-all = { $os ->
        [macos] Put Back All
       *[other] Restore All
    }
command-refresh = Refresh
# In the folder's menu while the toolbar is hidden.
command-show-toolbar = Show Toolbar
# The names screen readers hear for the menu of items and the menu of a list's part without
# items (the folder's).
item-menu-name = Item Menu
folder-menu-name = Folder Menu

## The menu of a drop that asks

# Its name for screen readers.
drop-menu-name = Drop Menu
drop-menu-move = Move Here
drop-menu-copy = Copy Here
drop-menu-link = Create Links Here
# Makes an archive of what was dropped here.
drop-menu-pack = Pack Here
drop-menu-cancel = Cancel

## The forms of Copy Path

path-form-full = Full Path
path-form-name = Name Only
path-form-quoted = Full Path in Quotes
path-form-unc = UNC Path
path-form-slashes = Forward Slashes
path-form-url = File URL

## The column heads of Details (also the View menu's columns and sort, the heads' menu, Rust's)

column-name = Name
column-size = Size
column-modified = Date Modified
column-created = Date Created
column-kind = { $os ->
        [macos] Kind
       *[other] Type
    }
column-extension = Extension
column-attributes = Attributes
column-accessed = Date Accessed
column-path = Path
column-original = Original Location
column-deleted = Date Deleted
# The columns that are read from the files. A size shows as 1920 × 1080, a length as 3:05.
column-dimensions = Dimensions
column-taken = Date Taken
column-length = Length
column-artist = Artist
column-album = Album
column-pages = PDF Pages
column-label = Label
column-tags = Tags

## The View menu

view-mode = View As
view-thumbnails = Thumbnails
view-extra-large-icons = Extra Large Icons
view-large-icons = Large Icons
view-medium-icons = Medium Icons
view-small-icons = Small Icons
view-list = List
view-details = Details
view-tiles = Tiles
view-thumb-size = Adjust Thumbnail Size
view-apply-to-subfolders = Apply to Subfolders
view-reset-to-default = Reset to Default
view-sort = Sort By
view-ascending = Ascending
view-descending = Descending
view-then-sort = Then By
view-then-none = None
view-folders-first = Folders First
view-columns = Columns
# View > View Mode: every file below the folder in one list (FIND-06).
view-flat = Show Files of All Subfolders
# The folders in that list too.
view-flat-folders = Include Folders
# The files of each folder below that folder's own row.
view-flat-by-folder = Group by Folder
# A sub-menu: the columns that are read from the files (Dimensions to PDF Pages).
view-file-facts = File Details
view-column-order = Column Order
view-column-left = Move Left
view-column-right = Move Right
view-fit-columns = Size All Columns to Fit
# A sub-menu: how large the folders of the list are, in the size column. The first three are where that is
# calculated without being asked for (META-06).
sizes-menu = Folder Sizes
sizes-local = Calculate Automatically: Local Drives Only
sizes-everywhere = Calculate Automatically: Everywhere
sizes-off = Calculate Automatically: Never
sizes-chosen = Calculate Selected Folders
sizes-again = Calculate This List Again
# Screen readers hear this for the button Stop of the status line too.
sizes-stop = Stop Calculating
# The bars below the sizes: how large each item is beside the largest of the list.
sizes-bars = Show Size Bars
# The name screen readers hear for the menu of the column heads.
head-menu-name = Column Header Menu
view-theme = Theme
# A sub-menu: the themes the light of the folder shows in, and how that light moves.
view-theme-glow = Light Themes
view-theme-glow-system = Light (Match System)
view-theme-aurora = Aurora (Dark)
view-theme-deep = Deep Sea (Dark)
view-theme-dusk = Sunset (Dark)
view-theme-firefly = Firefly (Dark)
view-theme-hologram = Hologram (Light)
view-theme-dew = Dew (Light)
view-theme-moon = Moonlight (Light)
view-theme-dawn = Dawn (Light)
view-theme-own = My Theme
view-theme-own-show = Use My Theme
view-theme-own-use = Use the Selected File as My Theme
view-theme-own-save = Save This Theme as a File Here
view-theme-accent = Use the System's Accent Color (Light and Dark)
view-motion-flowing = Motion: Flowing
view-motion-calm = Motion: Calm
view-motion-still = Motion: Still
view-theme-light = Light
view-theme-dark = Dark
view-theme-high-contrast = High Contrast
view-theme-system = Use System Setting
view-density-compact = Density: Compact
view-density-normal = Density: Normal
view-density-roomy = Density: Roomy
view-text-size-90 = Text Size: 90%
view-text-size-100 = Text Size: 100%
view-text-size-115 = Text Size: 115%
view-text-size-130 = Text Size: 130%
view-show-hidden = Show Hidden Files
view-show-extensions = Show File Extensions
view-toolbar = Toolbar
view-tree-shared = Shared Tree
view-tree-per-pane = Tree for Each Pane
view-tree-hidden = Hide Tree
view-focus-tree = Go to Folder Tree
view-preview = Preview Panel
view-job-panel = Job Panel
view-jobs-window = Separate Window
view-layout = Layout
view-dual-pane = Dual Pane
view-split = Split Top and Bottom
view-even-split = Equal Pane Sizes
view-divider-up = Move Divider Up
view-divider-left = Move Divider Left
view-divider-down = Move Divider Down
view-divider-right = Move Divider Right
view-swap-panes = Swap Panes
view-same-folder = Same Folder in Other Pane
view-sync = Sync Navigation
view-new-window = New Window
view-close-window = Close Window
view-quit = { $os ->
        [windows] Exit
       *[other] Quit
    }
view-tab = Tab
view-tab-duplicate = Duplicate Tab
view-tab-unpin = Unpin Tab
view-tab-pin = Pin Tab
view-tab-move-other = Move Tab to Other Pane
view-tab-move-left = Move Tab Left
view-tab-move-right = Move Tab Right
# The encoding the names in an archive are read in, where it does not say itself.
view-encoding = Name Encoding
encoding-auto = Automatic
encoding-utf-8 = UTF-8
encoding-korean = Korean (CP949)
encoding-japanese = Japanese (Shift_JIS)
encoding-chinese-simplified = Simplified Chinese (GBK)
encoding-chinese-traditional = Traditional Chinese (Big5)
encoding-western = Western European (CP437)
view-settings = Settings
view-drop-menu = Drag and Drop
view-drop-move = Move
view-drop-copy = Copy
view-drop-system = System Default
view-drop-ask = Ask Each Time
view-show-thumbnails = Show Thumbnails
view-system-icons = Show System Icons
view-split-names = Mark Split Hangul Names
view-long-press-menu = Long Press
view-long-press = Long Press Opens Menu
view-long-press-300 = Long Press: 300 ms
view-long-press-500 = Long Press: 500 ms
view-long-press-800 = Long Press: 800 ms
view-long-press-1200 = Long Press: 1200 ms
view-move-undo-toast = Offer Undo After a Dragged Move
# Copy and Move: the two that follow, then when and by what a copy is read back and compared with its
# source (XFER-08), and which jobs run at the same time (XFER-02).
view-transfers = Copy and Move
view-ask-on-error = Ask on Each Copy or Move Error
view-pick-from-last = Start Copy and Move at Last Folder
view-transfers-compose = Join Split Letters in Names When Copying
view-verify = Check After Copying
view-verify-moves = Moves Only
view-verify-always = Copies and Moves
view-verify-never = Never Check
view-verify-xxh3 = Compare by xxHash3 (Fastest)
view-verify-blake3 = Compare by BLAKE3
view-verify-sha256 = Compare by SHA-256
view-order = Job Order
view-order-auto = Together on Different Disks
view-order-together = Always Together
view-order-in-order = Always One at a Time
# Opens the AI settings window (AI-01).
view-ai = AI…
# How dates and sizes are written (I18N-03).
view-format = Dates and Sizes
view-dates-system = Dates: As the System Writes Them
view-dates-iso = Dates: 2026-12-24 15:05
view-sizes-kb = Sizes: KB and MB (1 KB = 1,024 Bytes)
view-sizes-kib = Sizes: KiB and MiB (1 KiB = 1,024 Bytes)
view-sizes-decimal = Sizes: KB and MB (1 KB = 1,000 Bytes)
# Where a folder another program asks the app to open goes (a second start, the launcher).
view-open-in = Folders Opened from Outside
view-open-in-tab = New Tab
view-open-in-window = New Window
view-open-in-pane = Active Pane
# How archives open, and what shows of them.
view-archives = Archives
view-archives-here = Open as Folders
view-archives-mac-files = Hide macOS Info Files
view-archives-compose = Join Split Letters in Names
# The photo viewer (VIEW-04): where a picture opens, and how long each photo of a slideshow shows.
view-photos = Photos
view-photos-on-open = Double-Click Opens the Photo Viewer
view-slideshow-3 = Slideshow Every 3 Seconds
view-slideshow-5 = Slideshow Every 5 Seconds
view-slideshow-10 = Slideshow Every 10 Seconds
# Gives the place of the default file manager back to the system's own (Windows and macOS), also when the replacement isn't on.
view-system-explorer = { $os ->
        [macos] Make Finder the Default Again
       *[other] Make File Explorer the Default Again
    }
# Replacing File Explorer (Windows only, WINX-01, 07, 08). The last two say why it cannot be turned on.
view-winx = Replace File Explorer (Experimental)
view-winx-on = On
view-winx-win-e = Win+E Too
view-winx-escape = Escape Key
view-winx-escape-shift = Shift
view-winx-escape-ctrl = Ctrl
view-winx-escape-alt = Alt
view-winx-escape-none = None
view-winx-win-e-opens = Win+E Opens
view-winx-win-e-home = Home Folder
view-winx-win-e-this-pc = This PC
view-winx-win-e-last = Last Folder
view-winx-portable = Unavailable in a Portable Copy
view-winx-no-launcher = Unavailable Without the Launcher
# The resident mode (Windows and macOS, WINX-04, MACX-06): the app starts at sign-in without a window, and stays in the tray or the menu bar when its last window closes.
view-resident = { $os ->
        [macos] Open at Login and Stay in Menu Bar
       *[other] Start at Sign-In and Stay in Tray
    }
view-resident-blocked = { $os ->
        [macos] Open at Login (Move the App to Applications First)
       *[other] Start at Sign-In (Unavailable in a Portable Copy)
    }
# macOS only (MACX-01). The words are those of the other apps' menus.
view-file-viewer = Open "Reveal in Finder" from Other Apps Here
view-file-viewer-not-installed = Take "Reveal in Finder" (Move the App to Applications First)
# Windows only.
view-system-menu-first = Right-Click Shows Windows Menu
# Looking for a newer version. Check Now is off while a check or a download is under way.
view-update = Updates
view-update-auto = Check Automatically
view-update-now = Check Now
# Only an installed app on Windows.
view-open-uninstaller = Open Uninstaller

## The Select menu

select-all = Select All
select-none = Select None
select-invert = Invert Selection
select-pattern = Select by Pattern…
select-same-extension = Select Same Extension
# Also in View ▸ Settings.
select-checkboxes = Select with Check Boxes
# Its name for screen readers.
select-menu-name = Select Menu

## The panes

pane-left = Left Pane
pane-right = Right Pane
# The name of the path row and of the field that edits the path.
pane-path = Path
pane-loading = Loading…
pane-cannot-open = Can't open this folder
pane-retry = Try Again
# A folder that macOS keeps from the app (Full Disk Access). The names are those of macOS.
pane-privacy-way = Turn this app on in System Settings ▸ Privacy & Security ▸ Full Disk Access. If it is on already, remove it from the list (−) and add it again (+). You may have to restart the app afterwards.
pane-privacy-settings = Open System Settings
# The strip above a list of many folders: stop reading them; close the list and show the folder.
deep-stop = Stop
# The list of what was found: opens the search window with its conditions again.
deep-change = Change Search
deep-close = Back to the Folder
# The size slider of the thumbnails.
pane-thumb-size = Thumbnail Size
# The tooltip of a path piece's ›.
pane-subfolders-tip = Show Subfolders
# The names of the list of subfolders a › opens, and of the path field's suggestions.
pane-subfolders = Subfolders
pane-path-completion = Path Suggestions
# A folder of the list of subfolders that is a link.
pane-link = { $os ->
        [windows] Shortcut
        [macos] Alias
       *[other] Link
    }
list-items = Items
list-select-all = Select All Items
# What a screen reader hears after the name.
row-cut = Cut item
row-split = Name with split Hangul letters
# The tag beside a name whose Hangul letters are split. It must be short.
split-tag = Jamo
# An item of a collection that is no longer where it was, and one whose drive is not connected.
row-gone = No longer where it was
gone-tag = Missing
row-offline = Drive not connected
offline-tag = Offline
# Where the content of an item of a cloud drive is. The properties window shows these too.
row-online = Online only
row-local = On this computer
row-kept = Always kept on this computer

## Tabs

tab-pinned = Pinned
tab-close-others = Close Other Tabs
tab-close-right = Close Tabs to the Right
tab-duplicate = Duplicate
tab-unpin = Unpin
tab-pin = Pin
tab-move-other = Move to Other Pane
tab-reopen = Reopen Closed Tab
tab-close-button = Close Tab
tab-new = New Tab
# A tab's menu, and Quick Look's button.
common-close = Close
# The name screen readers hear for a tab's menu.
tab-menu-name = Tab Menu

## The sidebar

tree-title = Folder Tree
sidebar-open-other = Open in Other Pane
sidebar-remove-favorite = Remove from Favorites
sidebar-remove-collection = Delete Collection…
# On the row of a label or a tag: it comes off all items that have it.
sidebar-take-off = Remove from All Items…
sidebar-move-up = Move Up
sidebar-move-down = Move Down
sidebar-add-current = Add Current Folder to Favorites
sidebar-add-this = Add This Folder to Favorites
# The names screen readers hear for the menus of a favorite, of the sidebar's empty part, of a
# folder row that is no favorite, of a collection and of the Recycle Bin or Trash.
favorite-menu-name = Favorite Menu
sidebar-menu-name = Sidebar Menu
sidebar-folder-menu-name = Sidebar Folder Menu
collection-menu-name = Collection Menu
worn-menu-name = Labels and Tags Menu
trash-menu-name = { $os ->
        [windows] Recycle Bin Menu
       *[other] Trash Menu
    }
sidebar-favorites = Favorites
# The head over the collections in the sidebar, and the item of the View menu that lists them.
sidebar-collections = Collections
# The head over This PC (or Computer) and the drives: not the name of its first row.
sidebar-drives = Drives
# The name of the Eject button in a drive's row while the drive is being ejected.
sidebar-ejecting = Ejecting
# Where a dragged favorite would go, between the others.
sidebar-insert-here = Insertion Point

## The preview and the notices

preview-title = Preview
preview-nothing = Nothing to preview
# The buttons under a sound or a video, and the names of the two bars for a screen reader.
media-play = Play
media-pause = Pause
media-mute = Mute
media-unmute = Unmute
media-position = Playback Position
media-volume = Volume
toast-close = Dismiss

## The buttons of the photo viewer

photo-previous = Previous Photo
photo-next = Next Photo
photo-smaller = Zoom Out
photo-larger = Zoom In
photo-fit = Fit to Window
photo-actual = Actual Size
photo-turn-left = Rotate Left
photo-turn-right = Rotate Right
photo-slideshow = Slideshow
photo-slideshow-stop = Stop Slideshow
photo-facts = Photo Info
photo-facts-hide = Hide Photo Info
photo-full-screen = Full Screen
photo-full-screen-leave = Exit Full Screen
photo-reading = Reading the photo…

## The buttons and fields of the text viewer. What it says of the file is in text.ftl.

text-find = Find
# In the field of the search while bytes show. ff d8 stays as it is.
text-find-bytes = Letters or Hexadecimal (ff d8)
text-find-previous = Find Previous
text-find-next = Find Next
text-exact-case = Match Case
text-regex = Regex
text-close-bar = Close
# The field for the number of a line, and the button that goes there. While bytes show, the field
# for a place among them.
text-line = Line Number
text-line-bytes = Offset (Hexadecimal)
text-line-go = Go
text-encoding = Encoding
text-wrap = Wrap Lines
text-smaller = Smaller Text
text-larger = Larger Text
text-full-screen = Full Screen
text-full-screen-leave = Exit Full Screen
text-reading = Reading the file…
text-reload = Reload
text-note-close = Close

## The buttons and fields of the PDF viewer. Those the other viewers have too are above.

pdf-page = Page Number
pdf-fit-width = Fit Width
pdf-fit-page = Fit Page
pdf-pairs = Two Pages
pdf-side = Sidebar
pdf-outline = Contents
pdf-pages = Pages
pdf-locked = This document is password-protected. Enter its password.
pdf-wrong-password = The password is not correct. Enter it again.
pdf-drawing = Drawing the page…
pdf-print = Print…

## The tray icon's menu

tray-open-window = Open Window
# The home folder in the system's own file manager.
tray-system-files = { $os ->
        [macos] Open Finder
       *[other] Open File Explorer
    }
tray-resume-all = Resume All
tray-pause-all = Pause All
tray-quit = { $os ->
        [windows] Exit
       *[other] Quit
    }

## The language, in View ▸ Theme (it changes as soon as it is chosen). The names of the languages
## are in their own language, whatever the window's.

view-language-system = Language: Use System Setting
view-language-ko = Language: 한국어
view-language-en = Language: English

## Buttons the dialogs share

common-cancel = Cancel
common-ok = OK
common-continue = Continue

## What to do about a name that is taken: the conflict window's choices, the picker's policies

policy-overwrite = Overwrite
policy-skip = Skip
policy-if-newer = Overwrite If Newer
policy-if-size-differs = Overwrite If Size Differs

## The name conflict window (check boxes and hints in sentence case, as both systems write them)

conflict-newer-badge = Newer
conflict-size-label = Size
conflict-modified-label = Modified
conflict-question = What do you want to do?
conflict-choice-keep-both = Keep Both
conflict-apply-all = Do this for the rest
conflict-cancel-job = Cancel Job

## The picker

# The name of the choice between moving and copying.
pick-mode = Action
pick-mode-move = Move
pick-mode-copy = Copy
pick-target = Destination
pick-target-hint = Type a folder path
pick-filter = Filter by folder name
pick-tree = Destination Folders
pick-quick = Quick Destinations
pick-on-conflict = If a Name Is Taken
pick-choice-ask = Ask
pick-choice-rename = Keep Both
# The heading before them and the line below say the rest (policy-if-newer).
pick-choice-if-newer = If Newer
pick-choice-if-size-differs = If Size Differs
pick-follow-links = Copy what links point to

## The properties window

properties-window = Properties
properties-stop = Stop
properties-checksum = Checksum
# The name of the list of checksums (for screen readers).
properties-checksums = Checksums
properties-algorithm = Algorithm
properties-copy = Copy
properties-copied = Copied
properties-stop-hashing = Stop Calculating
properties-compare = Compare
properties-compare-hint = Paste a hash to compare

## The job panel and its window

job-panel-title = Jobs
job-panel-speed = Speed Graph
job-panel-pause = Pause
job-panel-resume = Resume
job-panel-cancel = Cancel
# A waiting job a place forward in the queue. Screen readers hear -spoken (the toolbar has an Up too).
job-panel-move-up = Up
job-panel-move-up-spoken = Move Job Up
job-panel-move-down = Down
job-panel-move-down-spoken = Move Job Down
job-panel-waiting = Waiting Jobs
job-panel-expand = Show
job-panel-collapse = Hide
job-panel-clear = Clear
job-panel-recent = Recently Finished
job-panel-details = Details
job-panel-save-log = Save Log…
job-panel-history = Undo History
# The row of the undo history the button acts on next.
job-panel-next = Next
job-window-empty = No jobs in progress

## The dialogs

pattern-title = Select by Pattern
pattern-example-wildcards = e.g. *.jpg;*.png
pattern-example-regex = e.g. ^IMG_\d+\.jpe?g$
pattern-field = Pattern
pattern-syntax = Pattern Type
pattern-wildcards = Wildcards
pattern-regex = Regex
pattern-ignore-case = Ignore case
# The name of the choice of how the matching items join the selection.
pattern-mode = Matching Items
pattern-replace = Replace Selection
pattern-add = Add to Selection
pattern-select = Select
# The window with the tags (META-02): those the items have are chips, and a field below takes more.
tags-window = Edit Tags
tags-field = Tag
tags-hint = Type a tag and press Enter
tags-none = No tags yet
# On the chip of a tag that only some of the items have.
tags-some = Some
# The list of tags in use, below the field.
tags-used = Tags in use
# The window with the names of the seven labels (META-01).
label-names-window = Rename Labels
label-names-note = A label without a name is called by its color
# The window that asks for the password of an archive.
password-title = Enter Password
password-field = Password
password-show = Show password
password-keep = Remember until the app quits
password-trying = Checking the password…
# The window that makes an archive (ARC-03). Show password is password-show.
# The window that takes pages out of a PDF, or locks one (CONV). The words of its password fields are pack-password, pack-password-again and password-show.
convert-pages-window = Extract Pages
convert-pages-field = Pages
convert-pages-hint = 1-3, 5
convert-pages-start = Extract
convert-lock-window = Lock PDF with Password
convert-lock-start = Lock
pack-window = Pack
pack-name = Name
pack-folder = Location
pack-elsewhere = Change…
pack-format = Format
pack-strength = Level
pack-store = Store
pack-fast = Fast
pack-normal = Normal
pack-best = Best
pack-password = Password
pack-password-hint = None if empty
pack-password-again = Confirm password
pack-password-again-hint = Once more
pack-no-password = This format can't have a password
pack-hide-names = Encrypt file names too
pack-split = Split
pack-whole = No
pack-own-piece = Custom
pack-piece = Size of a part
pack-piece-hint = 50
pack-start = Pack
# The search window (FIND-02). The ways to write the name are pattern-wildcards, filter-text and
# pattern-regex.
search-window = Find
search-name = Name
search-name-hint = e.g. report, *.docx;*.pdf
search-name-by = How the name is written
search-content = Content
search-content-hint = Text inside the file
search-content-regex = Content is a regex
search-match-case = Match case in name and content
search-kind = Kind
search-kind-all = All
search-kind-files = Files
search-kind-folders = Folders
search-kind-documents = Documents
search-kind-pictures = Pictures
search-kind-videos = Videos
search-kind-audio = Music
search-kind-archives = Archives
search-tags-hint = e.g. travel, work
search-size = Size
search-size-min = Smallest size
search-size-min-hint = Smallest, e.g. 10 MB
search-size-max = Largest size
search-size-max-hint = Largest
search-date = Date
search-by-modified = Modified
search-by-created = Created
search-from = First date
search-from-hint = From, e.g. 7 days ago
search-until = Last date
search-until-hint = To, e.g. today
search-attributes = Attributes
search-readonly = Read-only
search-hidden = Hidden
search-system = System
search-depth = Depth
search-depth-hint = All
# What follows the depth field: 2 levels down.
search-depth-levels = levels down
search-excluded = Skip folders
search-excluded-hint = e.g. node_modules;.git
search-clear = Clear
search-start = Find
# The window that gives many items new names (REN). The words of rules and reasons are in batch.ftl.
batch-window = Rename
batch-rules = Rules
batch-add = Add Rule
batch-up = Move Rule Up
batch-down = Move Rule Down
batch-remove = Remove Rule
batch-variable = Insert a Variable
batch-names = Names
batch-from = Now
batch-to = New
batch-next = Next Problem
batch-presets = Presets
batch-apply = Apply
batch-drop = Discard the Proposal

# The window that compares two folders (SYNC-01 to 04). The kinds of rows, the progress and what is asked
# are in compare.ftl.
compare-swap = Swap Left and Right
compare-basis = Compare By
compare-by-time = Size and Date
compare-by-content = Contents Too
compare-mode = Sync Method
compare-mode-update = Update
compare-mode-mirror = Mirror
compare-mode-both = Two-Way
compare-kinds = Kinds to Show
compare-table = Comparison
compare-left = Left
compare-right = Right
compare-act = Action
compare-keep = { $os ->
        [windows] Keep Deleted and Replaced Files in the Recycle Bin
       *[other] Keep Deleted and Replaced Files in the Trash
    }
compare-again = Compare Again
compare-stop = Stop
compare-sync = Sync
# The window that finds duplicate files (DUP-01 to 03). Its progress, its menus and what is asked are in
# dups.ftl.
dups-folders = Look In
dups-add = Add Folder
dups-remove = Remove from the List
dups-by = Compare By
dups-by-content = Contents
dups-by-name-and-size = Name and Size
dups-by-name = Name Only
dups-least = File Size
dups-everything = Look in System Folders and Programs Too
dups-find = Find
dups-stop = Stop
dups-outdated = The terms have changed. Search again to apply them.
dups-table = Duplicate Files
dups-place = Folder
dups-pick = Auto-Select
dups-move = Move…
dups-link = Hard Links…
dups-trash = { $os ->
        [windows] To Recycle Bin
       *[other] To Trash
    }
# The window that shows what takes the room of a disk. Its progress and its menu are in usage.ftl.
# What a screen reader calls them: the folders that lead to the one that shows, and the list of what is in it.
usage-way = Folder Path
usage-list = Items, Largest First
usage-again = Count Again
usage-stop = Stop
# The window of the items that failed: only those are done again (XFER-09).
failures-retry = Retry
# The window that asks about each failure (XFER-09).
error-ask-apply-all = Do the same for later errors
error-ask-stop = Stop
error-ask-skip = Skip
error-ask-retry = Retry
# The jobs the last run left unfinished.
recovery-discard = Discard
recovery-run-again = Run Again
preflight-skip-blocked = Skip Blocked Items
# The AI settings window (AI-01 to AI-04, View ▸ Settings ▸ AI…). What changes with its state is in ai.ftl.
ai-window = AI settings
ai-on = Use AI features
ai-intro-cost = Uses your own API key. You pay that company for what you use. This is separate from a monthly plan such as ChatGPT Plus.
ai-intro-send = Nothing is sent until you press a button. Before a file is sent, you see what goes out.
ai-what-is-key = An API key is like a password that lets this app use AI with your account.
# What a screen reader says: the three lines that choose the company.
ai-company = Company
ai-step-join = 1. Sign up
ai-step-key = 3. Make a key, copy it and paste it below (it is shown only once)
ai-open-page = Open page
ai-limit-tip = Setting a small monthly limit on the company's page keeps costs safe.
ai-key = API key
ai-key-stays = Save on this computer (if off, kept only until you quit the app)
ai-key-again = Enter the key again
ai-key-save = Save
ai-key-check = Check key
ai-key-checking = Checking…
ai-key-check-note = Checking sends one very short question (about 0.1 cent).
ai-key-forget = Delete key
ai-gemini-paid = This key has billing set up
ai-gemini-adults = The Gemini API is for people aged 18 or over.
ai-stop = Stop
ai-grade = Answer quality
ai-never = Folders never sent
ai-never-note = Names and contents of files below these folders are never sent.
ai-never-add = Add the current folder
ai-never-remove = Remove
ai-network = When this app uses the internet
ai-network-update = Checking for and downloading updates (can be turned off in settings)
ai-network-ai = AI: only when you press a button, to the company you chose
# What goes out, shown before it does (renaming, asking).
ai-send-shown = Exactly the text below is sent.
ai-send-open = Show
ai-send-fold = Hide
