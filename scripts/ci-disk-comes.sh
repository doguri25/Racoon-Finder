#!/usr/bin/env bash
# Puts a disk into this computer while the example `comings` of rf-platform listens, and takes it out
# again: both have to be seen. It makes a disk of its own, for the machines of the CI.
#
#   scripts/ci-disk-comes.sh target/debug/examples/comings
set -euo pipefail

listens=$1
work=$(mktemp -d)
seen=$work/seen.txt

case $(uname -s) in
Linux)
    disk=/mnt/USB-test
    make() { sudo mkdir "$disk"; }
    comes() { sudo mount -t tmpfs -o size=16m tmpfs "$disk"; }
    goes() { sudo umount "$disk"; }
    unmake() { sudo rmdir "$disk"; }
    ;;
Darwin)
    disk=/Volumes/USB-test
    make() { hdiutil create -quiet -size 20m -fs HFS+ -volname USB-test "$work/disk.dmg"; }
    comes() { hdiutil attach -quiet "$work/disk.dmg"; }
    goes() { hdiutil detach -quiet "$disk"; }
    unmake() { :; }
    ;;
*)
    disk='T:'
    file=$(cygpath -w "$work/disk.vhd")
    # It answers with what it did, which helps when it did not.
    does() {
        printf '%s\r\n' "$@" >"$work/does.txt"
        MSYS_NO_PATHCONV=1 diskpart /s "$(cygpath -w "$work/does.txt")"
    }
    # A stick has its file system before it comes.
    make() {
        does "create vdisk file=\"$file\" maximum=64 type=fixed" 'attach vdisk' \
            'create partition primary' 'format fs=ntfs quick label=USB-test' 'assign letter=T' \
            'detach vdisk'
    }
    # diskpart calls a disk that it has just attached detached already, so Windows itself is asked from here on.
    image() {
        powershell.exe -NoProfile -NonInteractive -Command \
            "\$ErrorActionPreference = 'Stop'; $1 -ImagePath '$file' | Out-Null"
    }
    comes() { image Mount-DiskImage; }
    goes() { image Dismount-DiskImage; }
    unmake() { :; }
    ;;
esac

# The drives as they were printed last, and how often they were.
last() { awk '/^after /{text=""} {text=text $0 "\n"} END{printf "%s", text}' "$seen"; }
has() { last | grep -qF -- "$disk"; }

# Waits a minute at most.
until_it() {
    local what=$1
    shift
    for _ in $(seq 120); do
        if "$@"; then
            echo "$what"
            return
        fi
        sleep 0.5
    done
    echo "NOT: $what" >&2
    cat "$seen" >&2
    return 1
}
not() { ! "$@"; }

make
"$listens" >"$seen" 2>&1 &
program=$!
trap 'kill "$program" 2>/dev/null || true; if has; then goes || true; fi; unmake || true' EXIT

until_it "the drives are listed" test -s "$seen"
sleep 3
if has; then
    echo "the disk is there before it comes" >&2
    exit 1
fi
comes
until_it "the disk that came is seen" has
goes
until_it "the disk that went is not there any more" not has
cat "$seen"
