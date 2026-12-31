#!/bin/sh
# Installs Raccoon Finder for the current user, from the unpacked tar.gz it comes in.
#
#   ./install.sh
#
# It takes the files that sit beside it, wherever it is run from. Running it again is an upgrade:
# each file is copied to a .new name beside its place and then moved over the old one, so a
# half-copied file never replaces a good one. Nothing needs root, and nothing else is touched:
#
#   ~/.local/lib/<DATA_DIR_NAME>/   the program: the executable, uninstall.sh, the icon, LICENSES.txt,
#                                   and the empty marker `installed` by which the app's updater
#                                   knows an installed copy
#   ~/.local/bin/<EXE_NAME>         a symbolic link to the executable; made where nothing is, and
#                                   replaced only when it is a link to this program or leads nowhere
#   $XDG_DATA_HOME/applications/<BUNDLE_ID>.desktop            the menu entry (XDG_DATA_HOME
#   $XDG_DATA_HOME/icons/hicolor/256x256/apps/<BUNDLE_ID>.png  defaults to ~/.local/share)
#
# The first install writes the paths of the menu entry and the icon to the file `paths` in the
# program folder. A later install and uninstall.sh use them from there, so an XDG_DATA_HOME that
# differs then (an update the app starts, say) still finds them.
#
# The program is not put in the app's data folder, ~/.local/share/<DATA_DIR_NAME>/, which the
# app's clean removal (--cleanup, run by uninstall.sh) deletes whole.
#
# A running app holds an flock(2) lock on state/instance.lock in its data folder: when the lock
# is taken, nothing is changed and the exit code is 3. Without the flock tool that is not checked.
#
# An install under the app's earlier names (0.7.1 and before), whose program folder is
# ~/.local/lib/<EARLIER_DATA_DIR_NAME>/, is removed before anything is installed, by its own
# uninstall.sh with --keep-data: its program, link, menu entry and icon go, its data stays, and
# the app moves the data to its new folder when it first starts. Only a real one is run: a file,
# not a link, in a folder its install.sh finished (the marker `installed` in it); else nothing of
# that install is touched. While the app runs on that install's data (the lock in its data
# folder, ~/.local/share/<EARLIER_DATA_DIR_NAME>/state/instance.lock, taken), nothing is changed
# and the exit code is 3: checked here as for the current app, before that uninstall.sh runs,
# which refuses then too (exit code 3, passed on). When it fails, nothing is installed, and the
# message sends the person back to install.sh, never to that uninstall.sh, which deletes the data
# without --keep-data. When it removed the app but left something it didn't make (exit code 5:
# another program's link, say), the install goes on, as nothing left then has this install's
# names.
#
# On a system with older libraries than the program was built with (Ubuntu before 26.04, say) nothing
# is changed and the exit code is 1.
#
# Exit codes: 0 installed; 1 failed (the message says why); 3 the app runs: nothing was changed.
# It speaks Korean when the locale is Korean, English otherwise, as the app does: the first of
# LANGUAGE (its first entry), LC_ALL, LC_MESSAGES and LANG that is set decides.
set -eu

# The app's identity, as crates/rf-core/src/identity.rs has it (DATA_DIR_NAME, BUNDLE_ID,
# DISPLAY_NAME), and the executable's name. A test of the app holds these to it.
DATA_DIR_NAME=RaccoonFinder
BUNDLE_ID=io.github.doguri25.RaccoonFinder
DISPLAY_NAME='Raccoon Finder'
EXE_NAME=raccoon-finder
# The data folder's name and the app's name up to 0.7.1 (EARLIER_DATA_DIR_NAME,
# EARLIER_DISPLAY_NAME), to find an earlier install and to name it.
EARLIER_DATA_DIR_NAME=RacoonFinder
EARLIER_DISPLAY_NAME='Racoon Finder'

locale=${LANGUAGE:-${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}}
case ${locale%%:*} in
[Kk][Oo] | [Kk][Oo][-_.@]*) korean=yes ;;
*) korean=no ;;
esac

# say <English> <Korean>: one line, in the language of the locale.
say() {
	if [ "$korean" = yes ]; then
		printf '%s\n' "$2"
	else
		printf '%s\n' "$1"
	fi
}

# fail <English> <Korean>: says it on standard error and ends with 1.
fail() {
	say "$1" "$2" >&2
	exit 1
}

case ${HOME:-} in
/*) ;;
*) fail "HOME is not an absolute folder: nothing was installed." \
	"HOME이 절대 경로의 폴더가 아니라 아무것도 설치하지 않았습니다." ;;
esac

# Where everything goes. uninstall.sh has the same lines.
prog_dir=$HOME/.local/lib/$DATA_DIR_NAME
bin_dir=$HOME/.local/bin
link=$bin_dir/$EXE_NAME
exe=$prog_dir/$EXE_NAME
data_root=$HOME/.local/share/$DATA_DIR_NAME
lock=$data_root/state/instance.lock
share_dir=${XDG_DATA_HOME:-}
# A relative XDG_DATA_HOME is to be ignored (XDG Base Directory specification).
case $share_dir in
/*) ;;
*) share_dir=$HOME/.local/share ;;
esac
entry=$share_dir/applications/$BUNDLE_ID.desktop
icon=$share_dir/icons/hicolor/256x256/apps/$BUNDLE_ID.png
# Where the first install put the menu entry and the icon, when it recorded it; a recorded path
# is taken only when it ends as the one above does.
paths=$prog_dir/paths
if [ -f "$paths" ]; then
	recorded=$(sed -n 's/^entry=//p' "$paths" | head -n 1)
	case $recorded in
	/*/applications/"$BUNDLE_ID".desktop) entry=$recorded ;;
	esac
	recorded=$(sed -n 's/^icon=//p' "$paths" | head -n 1)
	case $recorded in
	/*/icons/hicolor/256x256/apps/"$BUNDLE_ID".png) icon=$recorded ;;
	esac
fi
apps_dir=${entry%/*}
icon_dir=${icon%/*}
hicolor_dir=${icon_dir%/256x256/apps}
# The program folder of an install under the earlier names, the removal script it put there and
# the marker its install.sh put there last; and the lock its app holds while it runs, as $lock.
earlier_prog_dir=$HOME/.local/lib/$EARLIER_DATA_DIR_NAME
earlier_uninstall=$earlier_prog_dir/uninstall.sh
earlier_marker=$earlier_prog_dir/installed
earlier_root=$HOME/.local/share/$EARLIER_DATA_DIR_NAME
earlier_lock=$earlier_root/state/instance.lock

# The files beside this script, as the tar.gz has them. CDPATH would make cd print the folder.
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
icon_file=app-256.png
for file in "$EXE_NAME" uninstall.sh app.desktop "$icon_file" LICENSES.txt; do
	if [ ! -f "$here/$file" ]; then
		fail "$here/$file is missing: nothing was installed. Unpack the whole tar.gz and run install.sh from it." \
			"$here/$file 파일이 없어 아무것도 설치하지 않았습니다. tar.gz를 통째로 푼 뒤 그 안의 install.sh를 실행하세요."
	fi
done

# Would the program start here? The loader tells by name each version of a library that it needs and
# this system does not have. A system without ldd is not asked.
if command -v ldd >/dev/null 2>&1; then
	if LC_ALL=C ldd "$here/$EXE_NAME" 2>&1 | grep -q "version .*not found"; then
		fail "This system's libraries are older than $DISPLAY_NAME needs: nothing was installed. It is made for Ubuntu 26.04." \
			"이 시스템의 라이브러리가 $DISPLAY_NAME에 필요한 것보다 오래되어 아무것도 설치하지 않았습니다. Ubuntu 26.04용입니다."
	fi
fi

# Each placeholder of the menu entry's template is one this script fills in. The template is
# checked, before anything is installed, not the filled entry: its paths can hold anything.
if sed -e '/^#/d' -e 's/@NAME@//g' -e 's/@EXEC@//g' -e 's/@ICON@//g' -e 's/@APP_ID@//g' \
	"$here/app.desktop" | grep -q '@[A-Z_][A-Z_]*@'; then
	fail "app.desktop has a placeholder install.sh doesn't fill in: nothing was installed." \
		"app.desktop에 install.sh가 채우지 못하는 자리가 있어 아무것도 설치하지 않았습니다."
fi

# The Exec key holds the path as one argument, and neither the entry nor the file `paths` can
# hold control characters.
case $exe$entry$icon in
*[[:cntrl:]]*) fail "The install folder's path holds a control character: nothing was installed." \
	"설치할 폴더의 경로에 제어 문자가 있어 아무것도 설치하지 않았습니다." ;;
esac

# Is the app running? It holds the lock for as long as it runs (File::try_lock, flock(2)). A lock
# file that isn't there has no app behind it; flock would make one, so it is only tried on one.
if [ -e "$lock" ]; then
	if command -v flock >/dev/null 2>&1; then
		if ! flock -n "$lock" true; then
			say "Quit $DISPLAY_NAME first, then run install.sh again. Nothing was changed." \
				"$DISPLAY_NAME를 먼저 끝낸 뒤 install.sh를 다시 실행하세요. 아무것도 바꾸지 않았습니다." >&2
			exit 3
		fi
	else
		say "flock is not installed, so whether $DISPLAY_NAME runs can't be checked: installing anyway." \
			"flock이 없어 $DISPLAY_NAME가 실행 중인지 확인하지 못했습니다. 그대로 설치합니다."
	fi
fi

# Is the app running on the data under its earlier name: the earlier app, or this one on what a
# move left? The same look at the lock of that data folder, before the earlier install is removed.
if [ -e "$earlier_lock" ] && command -v flock >/dev/null 2>&1; then
	if ! flock -n "$earlier_lock" true; then
		say "Quit the app that runs on $earlier_root first ($EARLIER_DISPLAY_NAME, or $DISPLAY_NAME on the data a move left there), then run install.sh again. Nothing was changed." \
			"$earlier_root를 쓰는 앱($EARLIER_DISPLAY_NAME, 또는 옮기지 못한 데이터로 실행 중인 $DISPLAY_NAME)을 먼저 끝낸 뒤 install.sh를 다시 실행하세요. 아무것도 바꾸지 않았습니다." >&2
		exit 3
	fi
fi

# put <source> <target> <mode>: a copy beside the target, then moved over it.
put() {
	cp "$1" "$2.new"
	chmod "$3" "$2.new"
	mv -f "$2.new" "$2"
}

# The Exec value's argument for the path $1 (Desktop Entry specification, "The Exec key"): in
# double quotes, with ", `, $ and \ escaped by a backslash and % doubled; then every backslash
# doubled again, as a reader undoes the file's string escapes before the quoting.
exec_arg() {
	printf '%s\n' "$1" | sed -e 's/[\\"`$]/\\&/g' -e 's/%/%%/g' -e 's/\\/\\\\/g' -e 's/^/"/' -e 's/$/"/'
}

# $1 made safe for the replacement side of a sed s|…|…| command.
sed_text() {
	printf '%s\n' "$1" | sed -e 's/[\\&|]/\\&/g'
}

# The menus read the entries and icons by themselves. A cache already there is refreshed so that
# it doesn't hide them; none is made, as one nobody refreshes would hide other apps' icons later.
# Failures don't matter.
refresh_caches() {
	if [ -f "$apps_dir/mimeinfo.cache" ] && command -v update-desktop-database >/dev/null 2>&1; then
		update-desktop-database -q "$apps_dir" >/dev/null 2>&1 || true
	fi
	if [ -f "$hicolor_dir/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
		gtk-update-icon-cache -q -t -f "$hicolor_dir" >/dev/null 2>&1 || true
	fi
}

# An install under the earlier names goes first, its data kept (see the top). Its uninstall.sh
# says what it removes; the program folder it came from goes too. Only a real one runs: a file,
# not a link (to a script of anyone's), beside the marker of an install that finished.
if [ -f "$earlier_uninstall" ] && [ ! -L "$earlier_uninstall" ] && [ -f "$earlier_marker" ]; then
	say "Removing $EARLIER_DISPLAY_NAME, the app installed under its earlier name, keeping its data: $earlier_prog_dir" \
		"이전 이름으로 설치한 앱 $EARLIER_DISPLAY_NAME를 지웁니다(데이터는 남깁니다): $earlier_prog_dir"
	code=0
	sh "$earlier_uninstall" --keep-data || code=$?
	# Whatever the lines above say, the way on is this script, never that uninstall.sh by hand:
	# without --keep-data it deletes the data.
	case $code in
	0) ;;
	5) say "Something the earlier install didn't make was left (see the lines above): installing all the same." \
		"이전 설치가 만들지 않은 것이 남았습니다(위의 줄을 보세요). 그대로 설치합니다." ;;
	3)
		say "Quit $EARLIER_DISPLAY_NAME first, then run install.sh again, not the uninstall.sh the line above names. Nothing was changed." \
			"$EARLIER_DISPLAY_NAME를 먼저 끝낸 뒤, 위의 줄이 말하는 uninstall.sh가 아니라 install.sh를 다시 실행하세요. 아무것도 바꾸지 않았습니다." >&2
		exit 3
		;;
	*)
		say "$EARLIER_DISPLAY_NAME, the app installed under its earlier name, couldn't be removed (exit code $code): nothing was installed. Put right what the lines above say, then run install.sh again. Don't run that uninstall.sh yourself: without --keep-data it deletes the app's data." \
			"이전 이름으로 설치한 앱 $EARLIER_DISPLAY_NAME를 지우지 못해 (종료 코드 $code) 아무것도 설치하지 않았습니다. 위의 줄이 말하는 문제를 고친 뒤 install.sh를 다시 실행하세요. 그 uninstall.sh를 직접 실행하지 마세요. --keep-data 없이 실행하면 앱의 데이터를 지웁니다." >&2
		exit 1
		;;
	esac
fi

mkdir -p "$prog_dir" "$bin_dir" "$apps_dir" "$icon_dir"

# The places of the menu entry and the icon, before either is made.
printf '%s\n' "# Written by install.sh: where it put the menu entry and the icon, for uninstall.sh." \
	"entry=$entry" "icon=$icon" >"$paths.new"
mv -f "$paths.new" "$paths"

# The program folder; the marker last, once the program is whole.
put "$here/$EXE_NAME" "$exe" 755
put "$here/uninstall.sh" "$prog_dir/uninstall.sh" 755
put "$here/$icon_file" "$prog_dir/$icon_file" 644
put "$here/LICENSES.txt" "$prog_dir/LICENSES.txt" 644
: >"$prog_dir/installed"

# The link: a link to this program (however the path is spelled) or to nothing is replaced;
# another link or anything else of that name is left alone.
link_note=
if [ -L "$link" ]; then
	if [ "$link" -ef "$exe" ] || [ ! -e "$link" ] || [ "$(readlink "$link")" = "$exe" ]; then
		rm -f "$link"
		ln -s "$exe" "$link"
	else
		link_note=other
	fi
elif [ -e "$link" ]; then
	link_note=plain
else
	ln -s "$exe" "$link"
fi

put "$here/$icon_file" "$icon" 644

sed -e '/^#/d' \
	-e "s|@NAME@|$(sed_text "$DISPLAY_NAME")|g" \
	-e "s|@EXEC@|$(sed_text "$(exec_arg "$exe")")|g" \
	-e "s|@ICON@|$(sed_text "$BUNDLE_ID")|g" \
	-e "s|@APP_ID@|$(sed_text "$BUNDLE_ID")|g" \
	"$here/app.desktop" >"$entry.new"
chmod 644 "$entry.new"
mv -f "$entry.new" "$entry"

refresh_caches

say "$DISPLAY_NAME is installed:" "$DISPLAY_NAME를 설치했습니다."
say "  program     $exe" "  프로그램    $exe"
if [ "$link_note" = other ]; then
	say "  link        not made: $link is a link to something else ($(readlink "$link"))" \
		"  링크        만들지 않음: $link 가 다른 것을 가리키는 링크입니다 ($(readlink "$link"))"
elif [ "$link_note" = plain ]; then
	say "  link        not made: $link is there and isn't a link" \
		"  링크        만들지 않음: 같은 이름의 링크 아닌 파일이 있습니다 ($link)"
else
	say "  link        $link" "  링크        $link"
fi
say "  menu entry  $entry" "  메뉴 항목   $entry"
say "  icon        $icon" "  아이콘      $icon"
say "  removal     $prog_dir/uninstall.sh" "  제거        $prog_dir/uninstall.sh"
say "Its settings and history are kept in $data_root." \
	"설정과 작업 기록은 $data_root 에 둡니다."
case :${PATH:-}: in
*:"$bin_dir":* | *:"$bin_dir"/:*) ;;
*) say "Note: $bin_dir is not in PATH. Start the app from the menu or as $exe, or add $bin_dir to PATH." \
	"참고: $bin_dir 가 PATH에 없습니다. 메뉴에서 열거나 $exe 로 실행하세요. PATH에 $bin_dir 를 더해도 됩니다." ;;
esac
