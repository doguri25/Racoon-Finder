# Words of the window with a name or a key in them: Rust makes them (words.rs) and gives them to
# the window as a property or a field of a model. The window's words without arguments are in
# ui.ftl (`Tr`).

# The › after a piece of the path: it opens the list of that folder's subfolders. $name: the
# piece's name.
crumb-subfolders = Subfolders of “{ $name }”
# The name of a row's checkbox (for screen readers). $name: the row's name.
row-select = Select { $name }
# The tags that Finder gave an item (for screen readers). $names: their names (Red, Travel).
row-tags = Tags: { $names }
# The hint under Quick Look. $key: the key that closes it (Space).
quick-look-hint = ← → previous or next file · { $key } to close
# Of a sound or a video. $play: the key that plays it and pauses it, $back and $ahead: those that go
# back and ahead, $seconds: how many seconds at once.
quick-look-player-hint = { $play } play or pause · { $back } { $ahead } { $seconds } seconds · ← → previous or next file · { $key } to close
# The head of the job panel's Recently Finished. $count: how many jobs it lists.
job-panel-recent-head = Recently Finished ({ $count })
