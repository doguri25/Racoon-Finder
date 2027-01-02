# Windows installer

`raccoon-finder.iss` is an [Inno Setup 6](https://jrsoftware.org/isinfo.php) script. CI builds it
twice per run (job `installer` in `.github/workflows/demo.yml`), once per CPU architecture, from the
`raccoon-finder.exe`, `rf-open.exe` and `LICENSES.txt` of the portable zip. The installer is **per user** (no
administrator prompt) and installs to `%LOCALAPPDATA%\Programs\RaccoonFinder`.

## Build locally

```bat
ISCC.exe /DAppVersion=0.14.1 /DArch=x64 /DSource=C:\path\to\folder installer\windows\raccoon-finder.iss
```

| Define | Meaning |
| --- | --- |
| `AppVersion` | plain `x.y.z`, the workspace version (CI reads it from the root `Cargo.toml`) |
| `Arch` | `x64` (accepts x64 and Windows on ARM through emulation) or `arm64` (ARM only) |
| `Source` | folder that holds `raccoon-finder.exe`, `rf-open.exe`, the launcher of the File Explorer replacement, and `LICENSES.txt`, which `scripts/licenses.py` writes (no `portable` file is installed even if one is there) |

The output is `RaccoonFinder-setup-<AppVersion>-windows-<Arch>.exe` in `installer\windows\Output`
(`/O<dir>` changes it). Inno Setup **6.3 or newer** is needed: 6.3 added the `x64compatible`
identifier and the official Korean translation, which ships as `Languages\Korean.isl` and is used
as it is. The script stops with an error on an older compiler or when that file is missing. CI uses
the Inno Setup on the runner image if it is 6.3 or newer, else installs a pinned 6.x with Chocolatey
(never the latest: a 7.x installs to a different folder).

## The icon

The installer and the uninstaller carry `installer/icons/app.ico` (`SetupIconFile=..\icons\app.ico`,
relative to the script's folder, so build from a checkout of the repository). `raccoon-finder.exe`
carries the same icon as a resource, with its version information (file description
"Raccoon Finder", the workspace version): `apps/raccoon-finder/build.rs` compiles both in with the
Windows SDK's `rc.exe` when Windows builds the app for a Windows MSVC target (`winresource`; any
other build, a GNU one included, leaves them out, and on a Windows host says so in a warning). The
demo build's Windows package step checks the exe's file description and version, so a package
without them fails. The Start menu and desktop shortcuts and the Apps list entry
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

The page of additional tasks has three boxes, all unticked: the desktop shortcut (`desktopicon`), the
resident mode (`resident`, below) and
"Replace File Explorer (Experimental): open folders in Raccoon Finder" / "탐색기 대체 (실험적): 폴더를
탐색기 대신 Raccoon Finder에서 열기" (`winx`), named after the app's own setting, View ▸ Settings ▸
Replace File Explorer (Experimental) ▸ On (보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기).

- The installer installs `rf-open.exe`, the launcher the replacement registers, beside
  `raccoon-finder.exe` in every install, ticked or not: the app's setting needs it too.
- With `winx` ticked, or named in `/TASKS`, `[Code]` runs `{app}\raccoon-finder.exe --winx on` hidden
  and waits for it, at `ssPostInstall`: after the files are in place and before the last page's
  "Launch Raccoon Finder", whose instance lock would make it end with 3. It makes the registration
  through the app's ledger, as the setting does (`apps/raccoon-finder/src/winx.rs`).
- Its exit code: 0 done (the log says `--winx on done`); 1 failed, what it had changed put back;
  2 not here (a portable copy, or not Windows); 3 the app runs. Anything but 0 is logged
  (`--winx on failed: exit code <n>`, or `--winx on failed: could not start …`) and, unless the install
  is silent, said in a message of its own per code, in English or Korean, that names the way to the
  setting. The install goes on and ends as installed either way.
- The uninstaller's `--cleanup` puts the registration back with everything else the ledger holds,
  before any file is deleted (`usUninstall` comes before the uninstall log is processed), so
  `rf-open.exe` and `raccoon-finder.exe` are still there while it runs. The uninstaller never deletes
  `rf-open.exe` while the replacement still runs it: it stops first (see below).

## The resident mode (task `resident`)

"Start at sign-in and stay in the tray, so that folders open right away" / "로그인할 때 시작하고 트레이에
남기: 폴더가 바로 열립니다", named after the app's own setting, View ▸ Settings ▸ Start at Sign-In and Stay in
Tray (보기 ▸ 설정 ▸ 로그인할 때 시작하고 트레이에 남기). It works as `winx` does: with it ticked, `[Code]` runs
`{app}\raccoon-finder.exe --resident-setting on` (`TurnOn`, shared by both tasks) at `ssPostInstall`. The
exit codes, the log lines (`--resident-setting on done`, `… failed: …`) and the messages follow the same
rules. The app writes the value `RaccoonFinder` = `"<install folder>\raccoon-finder.exe" --resident` of
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` through its ledger, and the uninstaller's `--cleanup`
puts it back (`crates/rf-ui/src/resident.rs`).

## Ending the app that runs (`--quit`)

`CloseApplications=yes` has the Restart Manager close the copies that use Setup's files. That works by
closing their windows, so a resident app, which waits in the tray without one, would stay (and one
whose last window it closed would only hide). So `PrepareToInstall` in `[Code]`, which runs before
Setup looks for such copies, first runs `{app}\raccoon-finder.exe --quit` hidden when the app's mutex
exists and the exe is there (`EndRunningApp`). `--quit` asks the app that runs to end, as `--cleanup`
does, waits up to 30 s, and changes nothing else (`apps/raccoon-finder/src/quit.rs`). Its exit code:

- 0: it ended (the log says `--quit done`). Setup waits up to 10 s more for the mutex, which the
  process holds until its very end.
- 3: it still runs, because it asks about its jobs, say. **Setup stops and installs nothing**; the page
  says so, in English or Korean, and Install can be tried again from there. A silent install ends with
  Inno's exit code for this, nonzero.
- Anything else is logged (`--quit failed: …`) and the copy is left to the Restart Manager as before.
  0.7.3 and older versions don't know `--quit` (they answer 2) and are never resident.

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
still removes it, since the uninstall log keeps every install's entries. The one exception is an
upgrade of an install under the earlier name, whose desktop shortcut `[InstallDelete]` removes: there
the box starts ticked (see below). (Inno's own source,
`Setup.WizardForm.pas`, restores a task the last install chose as "not `checkedonce`", so
`Flags: unchecked checkedonce` would also keep `winx` off on an upgrade while remembering the
shortcut; the help describes `checkedonce` only as "unchecked when a previous version is installed",
not with `unchecked`, so the script uses the directive the help documents.)

## The restart after an update (`/RFRESTART=1`)

The app's one-step update, on an installed copy (not a portable one), downloads the installer of the
new release, checks it against the release's signed list `update.json` (`crates/rf-update`), runs it as

```bat
RaccoonFinder-setup-<version>-windows-<arch>.exe /SILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /RFRESTART=1
```

and quits. `/RFRESTART=1` asks Setup to start the app again once the install is done: the `[Run]`
entry

```
Filename: "{app}\raccoon-finder.exe"; Flags: nowait postinstall skipifnotsilent; Check: RestartAsked
```

starts `{app}\raccoon-finder.exe` without waiting for it, as the user who started Setup (the installer is
per user, `PrivilegesRequired=lowest`, so that is the person who ran the app). `RestartAsked` in
`[Code]` is true when `{param:RFRESTART|0}` is `1`; Setup matches the parameter's name in any case.
Without the parameter (an ordinary install, silent or not, and CI's smoke test, which must not start
the app on the runner) the entry does nothing.

- **Why `postinstall`.** Inno runs the `[Run]` entries without `postinstall` right after the files are
  in place, *before* `CurStepChanged(ssPostInstall)`, and that is where `[Code]` runs `--winx on` for
  the task `winx`. An app started there would hold its instance lock, and `--winx on` would end with 3.
  The `postinstall` entries run after `ssPostInstall`, when Setup finishes. In a silent run there is no
  last page to tick them on: Setup runs each `postinstall` entry that its flags and `Check` let through
  and that is not `unchecked` (Inno's `Setup.WizardForm.pas`, `UpdateRunList`, adds them ticked in every
  mode, and `Setup.MainForm.pas`, `Finish`, runs the ticked ones).
- **Why `skipifnotsilent`.** In an interactive run the last page already has the box "Launch Raccoon
  Finder" (`skipifsilent`), so the restart is left out there and the app never starts twice. In a silent
  run that box is left out, and only the restart can run.
- **When it does not start.** If Windows has to restart to finish the install (a file in use that can
  only be replaced at the restart), Setup runs no `postinstall` entry (Inno's help, flag `postinstall`).
  With `/NORESTART` Setup does not restart Windows either; the app is installed and the person starts it.
- **Setup waits for the app to end.** The app starts Setup and only then ends, which can take some
  seconds while it stops running jobs. Setup does not wait for that by itself, and in a silent run a
  file that stays in use makes it abort without a word (`/SUPPRESSMSGBOXES` takes the box's default, Abort).
  So with `/RFRESTART=1`, `PrepareToInstall` in `[Code]` first waits, up to 30 s, while the named mutex
  `io.github.doguri25.RaccoonFinder.running` exists (`RunningMutex` at the top of the script, the same
  text as `rf_core::identity::RUNNING_MUTEX`; the installed app holds it for its whole life, a portable
  copy doesn't). The log says `waited … ms for the running app to end`. A copy still running after
  that is asked to end (`--quit`, above).
- **Why `/NOCLOSEAPPLICATIONS`.** Without it a silent run has the Restart Manager close, without asking,
  every program that has one of Setup's files open, even one that only reads it for a moment: a virus
  scanner, a backup, File Explorer after an icon. The app itself has ended by then. Setup tries to replace
  a file in use again for some seconds, which such a reader does not outlast. (0.7.3 and before run the
  installer without it.) An interactive run lists the programs and asks.
- An update passes no `/TASKS`, and `UsePreviousTasks=no` (above), so it never runs `--winx on` or
  `--resident-setting on`: both stay as the person left them in the app.

## The AppId rule

`AppId` in the script is a GUID generated once. **It must never change**: Windows and later
installers use it to find the installed copy, so a changed id installs a second copy next to the old
one instead of upgrading, and leaves two entries in the Apps list.

## An upgrade of an install under the earlier name

Up to 0.7.1 the app was spelled with one `c` (PRD Q1). The AppId is the same, so the new setup
upgrades such an install in place: it keeps its program folder (`UsePreviousAppDir`) while that folder
is there, waits for the
earlier app's mutex as for the current one (`EarlierRunningMutex`), and `[InstallDelete]` removes the
earlier executable and Start menu and desktop shortcuts before the new ones are made. The app moves
the earlier data folders to the new names when it first starts; if a move fails, it uses the earlier
folder for that run and tries again at the next start.

`UsePreviousAppDir=PreviousAppDirThere` (0.7.3): the folder in the record of the install before
(`Inno Setup: App Path` under `HKA\...\Uninstall\{#UninstallKey}`, the AppId with `_is1`) is used
again only while it exists. A folder deleted by hand, its record left in the Apps list, would
otherwise come back under its old name, the earlier spelling included; Setup then takes
`DefaultDirName`, `%LOCALAPPDATA%\Programs\RaccoonFinder`, as for a new install, and the folder page
shows in an interactive run.

The desktop shortcut comes back under the new name when the earlier install had one. With
`UsePreviousTasks=no` and `desktopicon` unticked at first it would otherwise be gone, so `[Code]`:

- looks for `{autodesktop}\Racoon Finder.lnk` in `InitializeWizard`, before anything is removed (the
  wizard is made in a silent run too, unseen);
- ticks the `desktopicon` box in `CurPageChanged` when the page of tasks is first shown. The list of
  tasks is filled only then (`CreateTaskButtons` in Inno's `Setup.WizardForm.pas`), so
  `WizardSelectTasks` in `InitializeWizard` would find no box to tick. Unticked by the person, the box
  stays unticked, and the shortcut is left out;
- makes the shortcut through `Check: DesktopIconWanted` on its `[Icons]` entry: the box ticked, or a
  silent run (the app's own update, `/SILENT`, or `/VERYSILENT`) over an install that had one,
  whatever its tasks are.

## What the uninstaller does

1. Asks "삭제하기 전에 설정을 백업할까요?" ("Back up the settings before uninstalling?", default: No). Yes copies `settings.toml` to
   `Documents\RaccoonFinder-settings-backup.toml`. A silent uninstall does not ask: no backup.
2. Runs `raccoon-finder.exe --cleanup [--backup-settings <file>]` (from `[Code]`, at `usUninstall`,
   before the files are deleted): it asks a running app to quit (waits up to 30 s), deletes the AI keys
   that Windows Credential Manager has for the app, puts back what the app changed (the File Explorer
   replacement too), and deletes the settings, cache (thumbnails too), logs and temporary files. Exit
   codes: 0 done (the log says `--cleanup done`), 1 failed, 3 app still running, 4 backup failed, 5
   partly done; anything else is logged as `--cleanup exit code <n>`.
3. **Stops, removing no file,** when going on would leave something the user can't put right
   afterwards, with a message (none in a silent uninstall, which then ends with exit code 1; the log
   says `stopping the uninstall, no file removed: …`):
   - 3, the app still runs: "Raccoon Finder is still running, so nothing was removed. Quit it and run
     the uninstaller again." (`RfCleanupRunning`);
   - 4, the backup failed: "…so nothing was removed (exit code 4). Run the uninstaller again and
     answer No to the backup question." (`RfBackupFailed`);
   - whatever `--cleanup` returned (or when it could not run), a key of the File Explorer replacement
     still runs this install's `rf-open.exe`: deleting the launcher would leave folders (or drives,
     This PC, the Recycle Bin, Win+E) that no longer open anywhere. `ReplacementStillOn` reads the
     default value of each of the seven keys under `HKCU\Software\Classes` that the replacement
     writes (`changes` in `crates/rf-ui/src/winx.rs`; a test in `apps/raccoon-finder` holds the two
     lists together): `Directory\shell\open\command`, `Directory\shell\explore\command`,
     `Drive\shell\open\command`, `Drive\shell\explore\command`,
     `CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}\shell\open\command` (This PC),
     `CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\shell\open\command` (Recycle Bin) and
     `CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command` (Win+E). The
     message says to turn the replacement off in the app (View ▸ Settings ▸ Replace File Explorer
     (Experimental) ▸ On, unticked), or to install again first if the app doesn't start, and to run
     the uninstaller again (`RfWinxStillOn`). It also says that saved AI keys may be gone: `--cleanup`
     deletes them before it puts anything back. When `--cleanup` had finished (0) and the registry keys
     still run the launcher, the app had no record of them: its data is already deleted, so the stop
     keeps only the program, and the message says so and points to the last resort below
     (`RfWinxNoRecord`; the log says `stopping the uninstall, the program kept (the app's data was
     already removed): …`).

   Both 3 and 4 end `--cleanup` before it puts anything back, so the replacement is still in place
   then too. The step runs in `CurUninstallStepChanged(usUninstall)`, where `Abort` ends the uninstall
   before the uninstall log is processed (Inno's `Setup.Uninstall.pas`: an exception there is fatal).
   Any other failure (1, 5, or `--cleanup` not started) is said in a message naming the code and the
   uninstall goes on. `--cleanup` runs without a window, so the message also says where AI keys can be
   left: in Windows Credential Manager, under names that begin with `io.github.doguri25.RaccoonFinder.`
   (`SECRET_PREFIX` in `crates/rf-core/src/identity.rs`; a test in `apps/raccoon-finder` holds the
   messages to it).
4. Removes what Inno installed: the exe, `rf-open.exe`, the Start menu and desktop shortcuts, the
   install folder, the Apps list entry.

**When turning it off doesn't help.** The app puts the keys back from its record of what it changed
(the ledger, `%LOCALAPPDATA%\RaccoonFinder\state\ledger.json`). If that folder was deleted while the
replacement was on, or the ledger can't be read, nothing can put the keys back, and the uninstaller
keeps refusing (after a lost ledger it has already deleted the settings and cache the first time).
Then, as a last resort, open the Registry Editor, go to `HKEY_CURRENT_USER\Software\Classes`, and of
the seven keys above delete each `command` key whose default value names `rf-open.exe` (only those:
a key whose value names something else is not this app's). Then run the uninstaller again.

It touches nothing else. A portable install (a `portable` file next to the exe) is not affected, and
`--cleanup` run from a portable folder does nothing.

## Test

```bat
RaccoonFinder-setup-0.14.1-windows-x64.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS /CURRENTUSER /TASKS="winx,resident" /DIR=C:\Temp\rfinst /LOG=install.log
C:\Temp\rfinst\unins000.exe /VERYSILENT /SUPPRESSMSGBOXES /LOG=uninstall.log
```

The silent uninstall runs `--cleanup` without the backup question. The uninstaller returns before it
has finished (it re-launches itself from a temp folder), so wait until the folder is gone. CI does this
for the x64 installer on the runner's own profile. It reads the default values of the six keys the
replacement sets under `HKCU\Software\Classes` (`Directory` and `Drive`, `shell\open` and
`shell\explore`; This PC and the Recycle Bin, `CLSID\{…}\shell\open`; each `\command`) before
the first install, then:

1. installs with `/TASKS="winx,resident"`: `rf-open.exe` is in the folder, the log has `--winx on done`
   and `--resident-setting on done`, all six run `<install folder>\rf-open.exe` (compared without case),
   and the `Run` value starts the app with `--resident`;
2. starts the app with `--resident`: 8 s later it still runs and has no window; `--quit` ends it (both
   exit with 0). Then it starts it again and installs over it without `/TASKS`: the log has `--quit done`,
   the app has ended, and the six keys and the `Run` value are as they were;
3. holds the app's instance lock (`%LOCALAPPDATA%\RaccoonFinder\state\instance.lock`) as a running
   app would and uninstalls: `--cleanup` ends with 3, the uninstaller stops with a nonzero exit code,
   and the files and the six keys are still there;
4. lets the lock go and uninstalls again: the log has `--cleanup done`, the folder goes, each key is as
   it was before the first install (absent if it was absent, else the same value), and the `Run` value
   is gone;
5. installs with both tasks again, turns them off with `raccoon-finder.exe --winx off` and
   `--resident-setting off`, and runs the installer again without `/TASKS`, as an update does: its log
   has neither `--winx on` nor `--resident-setting on`, and the keys and the `Run` value stay as they
   were before; then uninstalls.

Every install passes `/NOCLOSEAPPLICATIONS`: a program of GitHub's runner opens each new executable for a
moment, and an install that closed it took the whole runner down (a job that stops until its time limit,
with no log).

On a failure it prints the keys under `HKCU\Software\Classes\Directory\shell` and every log. The manual list is in the root `README.md`, "실제 PC에서 손으로 확인할 것".

## Known limits

- Not code-signed: SmartScreen warns ("Windows의 PC 보호").
- The script could not be compiled by the author's tooling; CI is its first compile. That holds for
  the languages too: the English pages and messages have not been seen on a real Windows yet, nor
  have the tasks `winx` and `resident`, their messages, the page that says the app still runs, and the
  uninstaller's messages (CI runs them silently), nor the restart
  with `/RFRESTART=1` (CI does not pass it).
