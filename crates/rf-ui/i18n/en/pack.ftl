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
