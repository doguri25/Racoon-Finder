# Making archives (ARC-03): the menu's item, and why the window cannot make one yet. The names of the
# window's fields and its buttons are in ui.ftl.

# The menu's item that makes one without a question. $name: the archive's name, $format: what that
# ends in (zip, 7z, tar, tar.gz…).
pack-into =
    { $format ->
       *[other] Pack into “{ $name }”
    }
# The archive's name when what several items are in has none (the top of a drive). Its ending follows.
pack-no-name = Archive
pack-nothing = Select the items to pack

## Why the window cannot make its archive yet, in one line above the buttons.

# Convert (CONV): with nothing to convert, and why the button of the window that asks for pages or a password is off.
convert-nothing = Select files that can be converted
# Convert in the toolbar: pressed with no file selected, and why what was dragged or selected can't be converted.
convert-how = Select files and press Convert, or drop them on it
convert-not-here = Items in the trash and drives can't be converted
convert-not-files = Only files can be converted: leave out folders and links
convert-in-archive = Unpack the archive before you convert its items
convert-not-kind = Only pictures, PDF, HWP, HWPX, DOCX, PPTX, XLSX, CSV, sound and video can be converted
convert-mixed = These files are of different kinds, with no format in common
convert-wrong-no-pages = Enter the pages to extract
convert-wrong-pages = Enter pages like ‘1-3, 5’
convert-wrong-no-password = Enter the password to lock with
# What a converted file's name has after the name of the original, before its ending: “Report_pages 1-3,5.pdf”,
# “Photo and 4 more.pdf”. $pages: the pages as they were typed, $count: how many files besides the first.
convert-name-smaller = _smaller
convert-name-table = _Excel
convert-name-pages = _pages { $pages }
convert-name-locked = _locked
convert-name-unlocked = _unlocked
convert-name-more = and { $count } more
pack-wrong-no-name = Enter a name for the archive
# When an archive that the last run didn't finish is made again. Its password is written nowhere.
pack-wrong-no-password = This archive was to have a password, so enter it again
pack-wrong-password-once = Enter the password once more to confirm it
pack-wrong-passwords-differ = The passwords don't match
pack-wrong-no-piece = Enter the size of a part
pack-wrong-piece = Enter 1 MB or more for a part, such as 50 or { $size }

## The formats without a choice of how small

pack-only-stores = TAR puts the items together without compressing them
pack-one-strength = TAR.ZST compresses in one way only
