#!/bin/sh
# Removes Raccoon Finder that install.sh installed for the current user. install.sh puts this
# script in the program folder:
#
#   ~/.local/lib/<DATA_DIR_NAME>/uninstall.sh [--keep-data] [--backup-settings <file>]
#
# 1. Unless --keep-data, the app's clean removal: `<program folder>/<EXE_NAME> --cleanup
#    [--backup-settings <file>]` (apps/raccoon-finder/src/cleanup.rs). It asks a running app to
#    quit and waits up to 30 s for it, copies the settings to <file> when asked to, puts back what
#    the app changed, and deletes its data folder ~/.local/share/<DATA_DIR_NAME>/ (settings,
#    history, cache, logs). Its exit code 3 (the app still runs) or 4 (the backup failed) ends
#    this script with the same code before anything is removed; any other failure is said, and
#    the program is removed all the same.
#    --keep-data leaves the data folder for a later install. A running app then stops this script
#    (exit code 3), as install.sh does: the lock is tried with flock, when flock is there.
# 2. Removes the link ~/.local/bin/<EXE_NAME> (only a symbolic link to the program, or one to
#    where the program was that now leads nowhere), the menu entry and the icon (where the file
#    `paths` in the program folder says install.sh put them; without it, under $XDG_DATA_HOME,
#    default ~/.local/share), and the program folder (only with the marker `installed` in it,
#    which install.sh puts there).
#
# It works on that layout wherever it is run from: the copy in the unpacked tar.gz removes the
# installed app too. Each step is printed. Exit codes: 0 removed, or nothing was installed;
# 1 failed; 2 arguments not understood; 3 the app runs, 4 the backup failed: nothing was removed;
# 5 something was left (the lines above it say what). It speaks Korean when the locale is Korean,
# English otherwise, as the app does: the first of LANGUAGE (its first entry), LC_ALL,
# LC_MESSAGES and LANG that is set decides.
set -eu

# The app's identity, as crates/rf-core/src/identity.rs has it (DATA_DIR_NAME, BUNDLE_ID,
# DISPLAY_NAME), and the executable's name. A test of the app holds these to it.
DATA_DIR_NAME=RaccoonFinder
BUNDLE_ID=io.github.doguri25.RaccoonFinder
DISPLAY_NAME='Raccoon Finder'
EXE_NAME=raccoon-finder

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

usage() {
	say "Usage: uninstall.sh [--keep-data] [--backup-settings <file>]" \
		"사용법: uninstall.sh [--keep-data] [--backup-settings <파일>]" >&2
	exit 2
}

keep_data=no
backup=
while [ $# -gt 0 ]; do
	case $1 in
	--keep-data) keep_data=yes ;;
	--backup-settings)
		if [ $# -lt 2 ] || [ -z "$2" ] || [ -n "$backup" ]; then
			usage
		fi
		backup=$2
		shift
		;;
	*) usage ;;
	esac
	shift
done
# The backup is a step of the clean removal, which --keep-data leaves out.
if [ "$keep_data" = yes ] && [ -n "$backup" ]; then
	usage
fi

case ${HOME:-} in
/*) ;;
*) fail "HOME is not an absolute folder: nothing was removed." \
	"HOME이 절대 경로의 폴더가 아니라 아무것도 지우지 않았습니다." ;;
esac

# Where everything is. install.sh has the same lines.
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

# The same refresh as install.sh's: only caches already there.
refresh_caches() {
	if [ -f "$apps_dir/mimeinfo.cache" ] && command -v update-desktop-database >/dev/null 2>&1; then
		update-desktop-database -q "$apps_dir" >/dev/null 2>&1 || true
	fi
	if [ -f "$hicolor_dir/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
		gtk-update-icon-cache -q -t -f "$hicolor_dir" >/dev/null 2>&1 || true
	fi
}

# left: something stays that the lines above it name; removed_any: something was removed.
left=no
removed_any=no

# 1. The app's data.
if [ "$keep_data" = yes ]; then
	if [ -e "$lock" ]; then
		if command -v flock >/dev/null 2>&1; then
			if ! flock -n "$lock" true; then
				say "Quit $DISPLAY_NAME first, then run uninstall.sh again. Nothing was removed." \
					"$DISPLAY_NAME를 먼저 끝낸 뒤 uninstall.sh를 다시 실행하세요. 아무것도 지우지 않았습니다." >&2
				exit 3
			fi
		else
			say "flock is not installed, so whether $DISPLAY_NAME runs can't be checked: removing anyway." \
				"flock이 없어 $DISPLAY_NAME가 실행 중인지 확인하지 못했습니다. 그대로 지웁니다."
		fi
	fi
	say "Kept the app's data: $data_root" "앱의 데이터는 남겨 둡니다: $data_root"
elif [ -x "$exe" ]; then
	say "Cleaning up the app's data: $exe --cleanup" "앱의 데이터를 정리합니다: $exe --cleanup"
	if [ -n "$backup" ]; then
		set -- --cleanup --backup-settings "$backup"
	else
		set -- --cleanup
	fi
	code=0
	"$exe" "$@" || code=$?
	case $code in
	0) ;;
	3)
		say "$DISPLAY_NAME is still running: quit it and run uninstall.sh again. Nothing was removed." \
			"$DISPLAY_NAME가 아직 실행 중입니다. 앱을 끝낸 뒤 uninstall.sh를 다시 실행하세요. 아무것도 지우지 않았습니다." >&2
		exit 3
		;;
	4)
		say "The settings couldn't be backed up, so nothing was removed (exit code 4)." \
			"설정을 백업하지 못해 아무것도 지우지 않았습니다 (종료 코드 4)." >&2
		exit 4
		;;
	*)
		say "Not all of the app's data could be cleaned up (exit code $code). Removing the program goes on; if $data_root is still there, delete it yourself." \
			"앱의 데이터를 모두 정리하지 못했습니다 (종료 코드 $code). 프로그램은 계속 지웁니다. $data_root 폴더가 남아 있으면 직접 지워 주세요." >&2
		left=yes
		;;
	esac
	removed_any=yes
elif [ -e "$data_root" ]; then
	say "The program $exe is missing, so the app's data was not cleaned up. Delete $data_root yourself if you don't need it any more." \
		"프로그램($exe)이 없어 앱의 데이터를 정리하지 못했습니다. 필요 없으면 $data_root 폴더를 직접 지워 주세요." >&2
	left=yes
fi

# 2. What install.sh put in place.
# removed <path>, absent <path>: says that it is gone, or that it was not there.
removed() {
	say "Removed: $1" "지움: $1"
	removed_any=yes
}
absent() {
	say "Not there: $1" "없음: $1"
}

# The link is the program's when it leads to it, under any spelling of the path (checked before
# the program goes), or when it leads nowhere but names a program folder of this layout.
if [ -L "$link" ]; then
	target=$(readlink "$link")
	ours=no
	if [ "$link" -ef "$exe" ] || [ "$target" = "$exe" ]; then
		ours=yes
	elif [ ! -e "$link" ]; then
		case $target in
		*/.local/lib/"$DATA_DIR_NAME"/"$EXE_NAME") ours=yes ;;
		esac
	fi
	if [ "$ours" = yes ]; then
		rm -f "$link"
		removed "$link"
	else
		say "Left: $link (a link to something else: $target)" "남김: $link (다른 것을 가리키는 링크: $target)"
		left=yes
	fi
elif [ -e "$link" ]; then
	say "Left: $link (not a link install.sh made)" "남김: $link (install.sh가 만든 링크가 아님)"
	left=yes
else
	absent "$link"
fi

for file in "$entry" "$icon"; do
	if [ -e "$file" ] || [ -L "$file" ]; then
		rm -f "$file"
		removed "$file"
	else
		absent "$file"
	fi
done

# This script is in that folder: the shell goes on reading it from the file it has open.
if [ -f "$prog_dir/installed" ]; then
	rm -rf "$prog_dir"
	removed "$prog_dir"
elif [ -e "$prog_dir" ]; then
	say "Left: $prog_dir (it has no 'installed' marker, so install.sh didn't make it)" \
		"남김: $prog_dir ('installed' 표시 파일이 없어 install.sh가 만든 폴더가 아님)"
	left=yes
else
	absent "$prog_dir"
fi

refresh_caches

if [ "$removed_any" = no ]; then
	say "$DISPLAY_NAME isn't installed for this user: nothing was removed." \
		"이 사용자에게 $DISPLAY_NAME가 설치되어 있지 않습니다. 아무것도 지우지 않았습니다."
	if [ "$left" = yes ]; then
		exit 5
	fi
	exit 0
fi
if [ "$left" = yes ]; then
	say "$DISPLAY_NAME is removed, but something was left: see the lines above." \
		"$DISPLAY_NAME를 지웠지만 남은 것이 있습니다. 위의 줄을 보세요."
	exit 5
fi
say "$DISPLAY_NAME is removed." "$DISPLAY_NAME를 지웠습니다."
