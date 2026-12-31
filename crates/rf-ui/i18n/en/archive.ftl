# Archives that open as folders (ARC). What cannot be done in one: shell-blocked in trash.ftl.

# The window that asks for a password. $name: the archive's name.
archive-password = Enter the password of the archive “{ $name }”.
# A locked PDF or document that Convert reads. $name: its file's name.
document-password = Enter the password of the document “{ $name }”.
# A file with an archive's name that the app cannot read. $name: the file's name.
archive-not-read = “{ $name }” can't be opened here, so it opens in its own app
# A file asked to open as an archive that cannot be read as one. $name: the file's name.
archive-not-one = “{ $name }” isn't an archive that can be opened here
# A command would change an archive whose list is still being read.
archive-still-read = The archive is still being read, so nothing in it can be changed yet
# Items of an archive were dragged out of the window. Shown once a drag.
archive-items-stay = Items in an archive can't be dragged out of the window. Copy them to a folder first.

## Unpacking (ARC-05)

# A menu item. $name: the new folder's name, from the archive's.
unpack-into = Unpack into “{ $name }” Folder
# For more than one archive.
unpack-into-each = Unpack Each into Its Own Folder
unpack-looking = Looking into the archives…
unpack-no-archive = Select only archives to unpack
unpack-nothing = There is nothing in the archive

## The question before a file of an archive that runs as it opens (words::open_program). $name: the
## file's name.

open-program-title = This File Runs a Program
open-program = Do you want to open “{ $name }”?
open-program-detail = Opening it runs a program. Open only what comes from someone you trust. If the program needs the other files of the archive, copy them all to a folder first.
open-program-button = Open
