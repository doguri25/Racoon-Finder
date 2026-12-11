# Windows installer

`racoon-finder.iss` is an [Inno Setup 6](https://jrsoftware.org/isinfo.php) script. CI builds it
twice per run (job `installer` in `.github/workflows/demo.yml`), once per CPU architecture, from the
`racoon-finder.exe` and `rf-open.exe` of the portable zip. The installer is **per user** (no
administrator prompt) and installs to `%LOCALAPPDATA%\Programs\RacoonFinder`.

## Build locally

```bat
ISCC.exe /DAppVersion=0.6.0 /DArch=x64 /DSource=C:\path\to\folder installer\windows\racoon-finder.iss
```

| Define | Meaning |
| --- | --- |
| `AppVersion` | plain `x.y.z`, the workspace version (CI reads it from the root `Cargo.toml`) |
| `Arch` | `x64` (accepts x64 and Windows on ARM through emulation) or `arm64` (ARM only) |
| `Source` | folder that holds `racoon-finder.exe` and `rf-open.exe`, the launcher of the File Explorer replacement (no `portable` file is installed even if one is there) |

The output is `RacoonFinder-setup-<AppVersion>-windows-<Arch>.exe` in `installer\windows\Output`
(`/O<dir>` changes it). Inno Setup **6.3 or newer** is needed: 6.3 added the `x64compatible`
identifier and the official Korean translation, which ships as `Languages\Korean.isl` and is used
as it is. The script stops with an error on an older compiler or when that file is missing. CI uses
the Inno Setup on the runner image if it is 6.3 or newer, else installs a pinned 6.x with Chocolatey
(never the latest: a 7.x installs to a different folder).

## The icon

The installer and the uninstaller carry `installer/icons/app.ico` (`SetupIconFile=..\icons\app.ico`,
relative to the script's folder, so build from a checkout of the repository). `racoon-finder.exe`
carries the same icon as a resource, with its version information (file description
"Racoon Finder", the workspace version): `apps/racoon-finder/build.rs` compiles both in with the
Windows SDK's `rc.exe` when Windows builds the app for Windows (`winresource`; a build on another
system leaves them out). The Start menu and desktop shortcuts and the Apps list entry
(`UninstallDisplayIcon`) show the exe's icon, and the app's windows show `crates/rf-ui/ui/app-icon.png`.
`scripts/make-icons.py` draws them all: run it again after a change to the drawing and commit what it
writes.

## Languages

The installer and the uninstaller speak English (`compiler:Default.isl`) and Korean
(`compiler:Languages\Korean.isl`). Which one is Windows' user interface language
(`LanguageDetectionMethod=uilanguage`): Korean on a Korean Windows, English on an English one,
without asking; on any other Windows the list of languages shows with English chosen
(`ShowLanguageDialog=auto`, English is the first entry), as the app itself speaks English on any
system that is not Korean. An upgrade keeps the language of the install before it
(`UsePreviousLanguage`, on by default: an upgrade of 0.4.0, which spoke only Korean, stays Korean),
and the uninstaller speaks the language the install chose. The script's own
words (the desktop shortcut task, the launch box, the uninstaller's question and messages) are in
`[CustomMessages]`, one line per language (`english.RfBackupAsk=…`, `korean.RfBackupAsk=…`): a new
language needs its `[Languages]` entry and a line of each. The app's own language is a setting of the
app (View ▸ Theme, `docs/i18n.md`), not the installer's.

## The File Explorer replacement (task `winx`)

The page of additional tasks has two boxes, both unticked: the desktop shortcut (`desktopicon`) and
"Replace File Explorer (Experimental): open folders in Racoon Finder" / "탐색기 대체 (실험적): 폴더를
탐색기 대신 Racoon Finder에서 열기" (`winx`), named after the app's own setting, View ▸ Settings ▸
Replace File Explorer (Experimental) ▸ On (보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기).

- The installer installs `rf-open.exe`, the launcher the replacement registers, beside
  `racoon-finder.exe` in every install, ticked or not: the app's setting needs it too.
- With `winx` ticked, or named in `/TASKS`, `[Code]` runs `{app}\racoon-finder.exe --winx on` hidden
  and waits for it, at `ssPostInstall`: after the files are in place and before the last page's
  "Launch Racoon Finder", whose instance lock would make it end with 3. It makes the registration
  through the app's ledger, as the setting does (`apps/racoon-finder/src/winx.rs`).
- Its exit code: 0 done (the log says `--winx on done`); 1 failed, what it had changed put back;
  2 not here (a portable copy, or not Windows); 3 the app runs. Anything but 0 is logged
  (`--winx on failed: exit code <n>`, or `--winx on failed: could not start …`) and, unless the install
  is silent, said in a message of its own per code, in English or Korean, that names the way to the
  setting. The install goes on and ends as installed either way.
- The uninstaller's `--cleanup` puts the registration back with everything else the ledger holds,
  before any file is deleted (`usUninstall` comes before the uninstall log is processed), so
  `rf-open.exe` and `racoon-finder.exe` are still there while it runs.

**`UsePreviousTasks=no`.** By default (`yes`) Setup reads the tasks the last install chose from the
registry (`Inno Setup: Selected Tasks`) and ticks them again before the wizard and `/TASKS` apply,
whatever the flags say: `unchecked` is only the state before that, and `dontinheritcheck` concerns a
child task under its parent (it has no effect on a top-level task). So an upgrade, or a silent update
that passes no `/TASKS`, would run `--winx on` again after the person had turned the replacement off
in the app. With `UsePreviousTasks=no` every run starts from `[Tasks]` as written, and the rule holds:
**the replacement is turned on only when the person ticks it in this run, or passes it in
`/TASKS` (or `/MERGETASKS`) in this run.** A run that leaves it unticked changes nothing: the
replacement stays on or off as the app left it. The desktop shortcut box starts unticked on an upgrade
too; a shortcut made before stays (Setup never deletes what an unticked task made), and the uninstaller
still removes it, since the uninstall log keeps every install's entries. (Inno's own source,
`Setup.WizardForm.pas`, restores a task the last install chose as "not `checkedonce`", so
`Flags: unchecked checkedonce` would also keep `winx` off on an upgrade while remembering the
shortcut; the help describes `checkedonce` only as "unchecked when a previous version is installed",
not with `unchecked`, so the script uses the directive the help documents.)

## The AppId rule

`AppId` in the script is a GUID generated once. **It must never change**: Windows and later
installers use it to find the installed copy, so a changed id installs a second copy next to the old
one instead of upgrading, and leaves two entries in the Apps list.

## What the uninstaller does

1. Asks "삭제하기 전에 설정을 백업할까요?" ("Back up the settings before uninstalling?", default: No). Yes copies `settings.toml` to
   `Documents\RacoonFinder-settings-backup.toml`. A silent uninstall does not ask: no backup.
2. Runs `racoon-finder.exe --cleanup [--backup-settings <file>]` (from `[Code]`, before the files are
   deleted): it asks a running app to quit (waits up to 30 s), puts back what the app changed (the
   File Explorer replacement too), and deletes the settings, cache (thumbnails too), logs and
   temporary files. Exit codes: 0 done,
   3 app still running, 4 backup failed (nothing deleted), 5 partly done. A nonzero code does not stop
   the uninstall; a message names the code (none in a silent uninstall; the code goes to the log).
3. Removes what Inno installed: the exe, `rf-open.exe`, the Start menu and desktop shortcuts, the
   install folder, the Apps list entry.

It touches nothing else. A portable install (a `portable` file next to the exe) is not affected, and
`--cleanup` run from a portable folder does nothing.

## Test

```bat
RacoonFinder-setup-0.6.0-windows-x64.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CURRENTUSER /TASKS="winx" /DIR=C:\Temp\rfinst /LOG=install.log
C:\Temp\rfinst\unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /LOG=uninstall.log
```

The silent uninstall runs `--cleanup` without the backup question. The uninstaller returns before it
has finished (it re-launches itself from a temp folder), so wait until the folder is gone. CI does this
for the x64 installer, with `/TASKS="winx"`, and checks the replacement both ways on the runner's own
profile:

- before the install it reads the default value of
  `HKCU\Software\Classes\Directory\shell\open\command` (or notes that the key is absent);
- after the install `rf-open.exe` is in the folder, the log has `--winx on done` and no
  `--winx on failed`, and that default value runs `<install folder>\rf-open.exe` (compared without
  case);
- after the uninstall the key is as it was: absent if it was absent, else the same value.

On a failure it prints the keys under `HKCU\Software\Classes\Directory\shell` and both logs. The manual list is in the root `README.md`, "실제 PC에서 손으로 확인할 것".

## Known limits

- Not code-signed: SmartScreen warns ("Windows의 PC 보호").
- No option yet to start resident at sign-in (M1-12).
- The script could not be compiled by the author's tooling; CI is its first compile. That holds for
  the languages too: the English pages and messages have not been seen on a real Windows yet, nor
  have the task `winx` and its messages (CI runs it silently).
