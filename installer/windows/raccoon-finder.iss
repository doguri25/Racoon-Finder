; Raccoon Finder, per-user Windows installer (Inno Setup 6). Saved as UTF-8 with a BOM: Inno reads
; a script without one as ANSI and would garble the Korean text below.
;
; In English and Korean: the one of Windows' user interface, without asking; on a Windows in
; another language the list of the two, English chosen, as the app speaks English there. An upgrade
; keeps the language of the install before it (UsePreviousLanguage, on by default), and the
; uninstaller speaks the language the install chose. The script's own words are in
; [CustomMessages], one of each per language.
;
; Build (see installer/windows/README.md):
;   ISCC.exe /DAppVersion=0.14.1 /DArch=x64 /DSource=C:\path\to\folder\with\exe raccoon-finder.iss
;   AppVersion  plain x.y.z, the workspace version
;   Arch        x64 or arm64, which Windows the installer accepts
;   Source      folder that holds raccoon-finder.exe and rf-open.exe (the portable zip's files)

; Inno Setup 6.3 added the x64compatible architecture identifier and the official Korean translation
; (Languages\Korean.isl) that this script uses.
#if Ver < EncodeVer(6, 3, 0)
  #error Inno Setup 6.3 or newer is needed
#endif
#ifndef AppVersion
  #error Pass /DAppVersion=x.y.z
#endif
#ifndef Arch
  #error Pass /DArch=x64 or /DArch=arm64
#endif
#ifndef Source
  #error Pass /DSource=<folder holding raccoon-finder.exe and rf-open.exe>
#endif
#if (Arch != "x64") && (Arch != "arm64")
  #error Arch must be x64 or arm64
#endif

; The named mutex the installed app holds while it runs: rf_core::identity::RUNNING_MUTEX, the same
; text (a test in apps/raccoon-finder checks the two match). EarlierRunningMutex is the one an
; install under the app's earlier names (0.7.1 and before) holds, identity::EARLIER_RUNNING_MUTEX.
#define RunningMutex "io.github.doguri25.RaccoonFinder.running"
#define EarlierRunningMutex "io.github.doguri25.RacoonFinder.running"
; The name of the install's record in the Apps list, under ...\CurrentVersion\Uninstall: the AppId
; below, braces and all, with Inno's suffix.
#define UninstallKey "{54915450-7901-40BC-8D23-4F3D018ABAEE}_is1"

[Setup]
; AppId identifies this program to Windows and to later installers (upgrade in place, one entry
; in the Apps list). It was generated once and MUST NEVER CHANGE, or an upgrade installs a second copy.
AppId={{54915450-7901-40BC-8D23-4F3D018ABAEE}
AppName=Raccoon Finder
AppVersion={#AppVersion}
AppVerName=Raccoon Finder {#AppVersion}
AppPublisher=doguri25
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Raccoon Finder
UninstallDisplayName=Raccoon Finder
; The Apps list shows the icon of the installed exe (apps/raccoon-finder/build.rs puts
; installer/icons/app.ico in it); the installer and the uninstaller carry the same icon.
UninstallDisplayIcon={app}\raccoon-finder.exe
; Relative to this script's folder, the default source directory.
SetupIconFile=..\icons\app.ico
; Per user: no administrator prompt, nothing outside the user's profile.
PrivilegesRequired=lowest
; A new install's folder. An upgrade keeps the folder of the install before it, that of an install
; under the app's earlier names too: [InstallDelete] below removes what such an install left that
; this one does not replace. Only while that folder is there (PreviousAppDirThere in [Code]): one
; deleted by hand, its record left in the Apps list, would come back under its old name, so Setup
; then takes DefaultDirName as for a new install.
DefaultDirName={localappdata}\Programs\RaccoonFinder
UsePreviousAppDir=PreviousAppDirThere
DefaultGroupName=Raccoon Finder
DisableProgramGroupPage=yes
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
; A log of every run in the user's %TEMP% ("Setup Log <date> #<n>.txt"): an update runs Setup
; silently, so the log is the only trace of one that did not finish ([Code] logs its own steps).
SetupLogging=yes
; An upgrade closes the running app first and does not start it again by itself. An installed copy
; is asked to end before ([Code], EndRunningApp): one that waits in the tray (the resident mode) has
; no window the Restart Manager could close. This closes every program that has one of the files open,
; if only to read it: an interactive run lists them and asks, a silent one closes them at once. So the
; app's updater, and CI, whose runner looks at each new program, pass /NOCLOSEAPPLICATIONS.
CloseApplications=yes
RestartApplications=no
; The tasks start as [Tasks] says on every run, never as the install before chose them. With the
; default (yes) Setup restores the last install's choices before the wizard and /TASKS, whatever
; the flags say, so an upgrade or a silent update would run `--winx on` again after the person had
; turned the replacement off in the app. The replacement is turned on only when this run asks for
; it: the box ticked, or /TASKS (/MERGETASKS) naming winx; and so is the resident mode. A desktop shortcut made before stays
; when its box is left unticked: Setup does not delete it, and the uninstaller still does. The one
; of an install under the app's earlier names is made again under this name: see [InstallDelete].
UsePreviousTasks=no
OutputBaseFilename=RaccoonFinder-setup-{#AppVersion}-windows-{#Arch}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
; The language of Windows' user interface, without asking where it is English or Korean; else the
; list of languages, English first (the first entry of [Languages] is the default).
LanguageDetectionMethod=uilanguage
ShowLanguageDialog=auto

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
#if FileExists(CompilerPath + "Languages\Korean.isl")
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"
#else
  #error Languages\Korean.isl is missing from the Inno Setup install (it ships with 6.3 and newer)
#endif

; The script's own words. %n is a line break; [code] is the exit code (put in by [Code]); a %
; followed by anything but n is kept as it is (%APPDATA%). The names start with Rf, apart from the
; standard messages of Default.isl.
[CustomMessages]
english.RfDesktopIcon=Create a desktop shortcut
korean.RfDesktopIcon=바탕 화면에 바로 가기 만들기
english.RfLaunch=Launch Raccoon Finder
korean.RfLaunch=Raccoon Finder 실행
; The task winx, and what is said when `raccoon-finder.exe --winx on` fails (the exit codes of
; apps/raccoon-finder/src/winx.rs). Both use the name of the app's own setting and the way to it,
; View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On (view-winx in crates/rf-ui/i18n).
english.RfWinx=Replace File Explorer (Experimental): open folders in Raccoon Finder
korean.RfWinx=탐색기 대체 (실험적): 폴더를 탐색기 대신 Raccoon Finder에서 열기
english.RfWinxNotStarted=File Explorer was not replaced: the app couldn't be started to do it. Raccoon Finder is installed.%nTurn it on later in the app: View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On.
korean.RfWinxNotStarted=탐색기 대체를 켜려고 앱을 실행하지 못해 켜지 않았습니다. Raccoon Finder는 설치했습니다.%n나중에 앱에서 켜 주세요: 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기
english.RfWinxFailed=File Explorer couldn't be replaced (exit code [code]). Raccoon Finder is installed, and folders still open in File Explorer.%nTurn it on later in the app: View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On.
korean.RfWinxFailed=탐색기 대체를 켜지 못했습니다 (종료 코드 [code]). Raccoon Finder는 설치했고, 폴더는 그대로 탐색기에서 열립니다.%n나중에 앱에서 켜 주세요: 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기
english.RfWinxNotHere=This copy of Raccoon Finder can't replace File Explorer (exit code 2). Raccoon Finder is installed, and folders still open in File Explorer.
korean.RfWinxNotHere=이 Raccoon Finder로는 탐색기를 대체할 수 없습니다 (종료 코드 2). Raccoon Finder는 설치했고, 폴더는 그대로 탐색기에서 열립니다.
english.RfWinxRunning=File Explorer was not replaced because Raccoon Finder is running (exit code 3). Raccoon Finder is installed.%nTurn it on in the app: View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On.
korean.RfWinxRunning=Raccoon Finder가 실행 중이라 탐색기 대체를 켜지 않았습니다 (종료 코드 3). Raccoon Finder는 설치했습니다.%n앱에서 켜 주세요: 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기
; The task resident, and what is said when `raccoon-finder.exe --resident-setting on` fails: the
; same, for View ▸ Settings ▸ Start at Sign-In and Stay in Tray (view-resident).
english.RfResident=Start at sign-in and stay in the tray, so that folders open right away
korean.RfResident=로그인할 때 시작하고 트레이에 남기: 폴더가 바로 열립니다
english.RfResidentNotStarted=Raccoon Finder was not set to start at sign-in: the app couldn't be started to do it. Raccoon Finder is installed.%nTurn it on later in the app: View ▸ Settings ▸ Start at Sign-In and Stay in Tray.
korean.RfResidentNotStarted=로그인할 때 시작하도록 앱을 실행하지 못해 켜지 않았습니다. Raccoon Finder는 설치했습니다.%n나중에 앱에서 켜 주세요: 보기 ▸ 설정 ▸ 로그인할 때 시작하고 트레이에 남기
english.RfResidentFailed=Raccoon Finder couldn't be set to start at sign-in (exit code [code]). Raccoon Finder is installed.%nTurn it on later in the app: View ▸ Settings ▸ Start at Sign-In and Stay in Tray.
korean.RfResidentFailed=로그인할 때 시작하도록 하지 못했습니다 (종료 코드 [code]). Raccoon Finder는 설치했습니다.%n나중에 앱에서 켜 주세요: 보기 ▸ 설정 ▸ 로그인할 때 시작하고 트레이에 남기
english.RfResidentNotHere=This copy of Raccoon Finder can't start at sign-in (exit code 2). Raccoon Finder is installed.
korean.RfResidentNotHere=이 Raccoon Finder는 로그인할 때 시작할 수 없습니다 (종료 코드 2). Raccoon Finder는 설치했습니다.
english.RfResidentRunning=Raccoon Finder was not set to start at sign-in because it is running (exit code 3). Raccoon Finder is installed.%nTurn it on in the app: View ▸ Settings ▸ Start at Sign-In and Stay in Tray.
korean.RfResidentRunning=Raccoon Finder가 실행 중이라 로그인할 때 시작하도록 하지 않았습니다 (종료 코드 3). Raccoon Finder는 설치했습니다.%n앱에서 켜 주세요: 보기 ▸ 설정 ▸ 로그인할 때 시작하고 트레이에 남기
; Exit code 3 of --quit, before anything is installed: the Preparing page shows it, and Install can
; be tried again from there.
english.RfQuitRunning=Raccoon Finder is still running, so nothing was installed. If it asks about unfinished jobs, answer it; then quit Raccoon Finder (also from its tray icon) and install again.
korean.RfQuitRunning=Raccoon Finder가 아직 실행 중이라 아무것도 설치하지 않았습니다. 끝나지 않은 작업을 묻고 있으면 답한 뒤, Raccoon Finder를 끝내고(트레이 아이콘에서도 끝낼 수 있습니다) 다시 설치하세요.
english.RfBackupAsk=Back up the settings before uninstalling?%n%nYes copies the settings file to RaccoonFinder-settings-backup.toml in your Documents folder.
korean.RfBackupAsk=삭제하기 전에 설정을 백업할까요?%n%n"예"를 누르면 설정 파일을 문서 폴더의 RaccoonFinder-settings-backup.toml로 복사합니다.
english.RfCleanupNotStarted=The program that cleans up the app's data couldn't be started. Uninstalling goes on.%nIf the folders %APPDATA%\RaccoonFinder and %LOCALAPPDATA%\RaccoonFinder are still there, delete them yourself. If you saved AI keys, look in Windows Credential Manager too, and delete the entries whose names begin with io.github.doguri25.RaccoonFinder.
korean.RfCleanupNotStarted=앱의 데이터를 정리하는 프로그램을 실행하지 못했습니다. 프로그램은 계속 삭제합니다.%n%APPDATA%\RaccoonFinder 와 %LOCALAPPDATA%\RaccoonFinder 폴더가 남아 있으면 직접 지워 주세요. AI 키를 저장해 두었다면 Windows 자격 증명 관리자도 열어 이름이 io.github.doguri25.RaccoonFinder. 로 시작하는 항목을 지워 주세요.
; Exit codes 3 and 4 of --cleanup, and the replacement still in place: the uninstall stops before
; any file is removed, and running the uninstaller again does the whole removal. In the last case
; the saved AI keys can be gone by then: --cleanup forgets them first. RfWinxNoRecord is
; the same stop once --cleanup has finished (exit code 0) with the replacement still in place: the
; app had no record of the keys, so its data is gone and only the program is kept.
english.RfCleanupRunning=Raccoon Finder is still running, so nothing was removed. Quit it and run the uninstaller again.
korean.RfCleanupRunning=Raccoon Finder가 아직 실행 중이라 아무것도 지우지 않았습니다. 앱을 끝낸 뒤 제거 프로그램을 다시 실행하세요.
english.RfBackupFailed=The settings couldn't be backed up, so nothing was removed (exit code 4).%nRun the uninstaller again and answer No to the backup question.
korean.RfBackupFailed=설정을 백업하지 못해 아무것도 지우지 않았습니다 (종료 코드 4).%n제거 프로그램을 다시 실행하고 백업 질문에 "아니요"를 누르세요.
english.RfWinxStillOn=Folders are still set to open in Raccoon Finder, so the program was kept: without it, folders would no longer open. Saved AI keys may already have been deleted.%nStart Raccoon Finder, untick View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On, quit it, and run the uninstaller again. If Raccoon Finder doesn't start, install it again first.
korean.RfWinxStillOn=폴더가 아직 Raccoon Finder에서 열리도록 되어 있어 프로그램을 지우지 않았습니다. 지금 프로그램을 지우면 폴더가 열리지 않습니다. 저장해 둔 AI 키는 이미 지워졌을 수 있습니다.%nRaccoon Finder를 실행한 뒤 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기의 체크를 풀고, 앱을 끝낸 뒤 제거 프로그램을 다시 실행하세요. Raccoon Finder가 실행되지 않으면 먼저 다시 설치하세요.
english.RfWinxNoRecord=Folders are still set to open in Raccoon Finder, but the app has no record of the values to put back. Its settings and cache were removed; the program was kept, because without it folders would no longer open.%nOpen the Registry Editor, go to HKEY_CURRENT_USER\Software\Classes, delete each command key of the File Explorer replacement whose value names rf-open.exe (the list of keys is in installer/windows/README.md in the project's repository), and run the uninstaller again.
korean.RfWinxNoRecord=폴더가 아직 Raccoon Finder에서 열리도록 되어 있지만, 앱에 되돌릴 값의 기록이 없습니다. 설정과 캐시는 지웠고, 프로그램은 남겨 두었습니다. 지금 프로그램을 지우면 폴더가 열리지 않습니다.%n레지스트리 편집기에서 HKEY_CURRENT_USER\Software\Classes 아래 탐색기 대체 키 가운데 값에 rf-open.exe가 들어 있는 command 키만 지운 뒤(키 목록은 저장소의 installer/windows/README.md에 있습니다) 제거 프로그램을 다시 실행하세요.
english.RfCleanupPartly=Not all of the app's data could be cleaned up (exit code [code]).%nUninstalling goes on. If the folders %APPDATA%\RaccoonFinder and %LOCALAPPDATA%\RaccoonFinder are still there, delete them yourself. If you saved AI keys, look in Windows Credential Manager too, and delete the entries whose names begin with io.github.doguri25.RaccoonFinder.
korean.RfCleanupPartly=앱의 데이터를 모두 정리하지 못했습니다 (종료 코드 [code]).%n프로그램은 계속 삭제합니다. %APPDATA%\RaccoonFinder 와 %LOCALAPPDATA%\RaccoonFinder 폴더가 남아 있으면 직접 지워 주세요. AI 키를 저장해 두었다면 Windows 자격 증명 관리자도 열어 이름이 io.github.doguri25.RaccoonFinder. 로 시작하는 항목을 지워 주세요.

; What an install under the app's earlier names (0.7.1 and before, identity::EARLIER_DISPLAY_NAME)
; put in place under those names and no entry below replaces: its program and its shortcuts,
; removed first thing in the install. The AppId is the same, so this install is that one's upgrade,
; in its folder; CloseApplications closes a running copy of that program first, as it covers these
; entries. The rest it registered is taken over as it is: the Apps list's entry (rewritten with
; this install's names and icon), the uninstaller and its log, and the File Explorer replacement's
; keys, which run {app}\rf-open.exe (the app moves its ledger, their record, to its new folder on its
; first start). Its desktop shortcut, when it had one, is made again under this install's name, as
; its Start menu one is: the box of desktopicon starts ticked (CurPageChanged in [Code]), and a
; silent run (an update by the app, say) makes it whatever its tasks are (DesktopIconWanted);
; InitializeWizard looks for it before it is removed. Unticking the box leaves it out. A test in apps/raccoon-finder holds these lines, and the one in [Code], to identity.rs.
[InstallDelete]
Type: files; Name: "{app}\racoon-finder.exe"
Type: files; Name: "{autoprograms}\Racoon Finder.lnk"
Type: files; Name: "{autodesktop}\Racoon Finder.lnk"

[Tasks]
; Unticked, but ticked at first over an install under the earlier names that had a desktop
; shortcut: see [InstallDelete].
Name: "desktopicon"; Description: "{cm:RfDesktopIcon}"; Flags: unchecked
; Off unless ticked in this run or named in /TASKS: see UsePreviousTasks above. [Code] runs
; `--winx on` for it once the files are in place.
Name: "winx"; Description: "{cm:RfWinx}"; Flags: unchecked
; The same, by `--resident-setting on`.
Name: "resident"; Description: "{cm:RfResident}"; Flags: unchecked

[Files]
; The program and the launcher the File Explorer replacement registers (apps/rf-open), which must
; sit beside it. No `portable` marker file: its absence is what makes the app keep its data in
; %APPDATA%\RaccoonFinder and %LOCALAPPDATA%\RaccoonFinder.
Source: "{#Source}\raccoon-finder.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\rf-open.exe"; DestDir: "{app}"; Flags: ignoreversion
; The licence of the app and those of all that is built into it (scripts/licenses.py).
Source: "{#Source}\LICENSES.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; The AppUserModelID is the same as identity::AUMID, so notifications show the app's name and icon.
; The desktop shortcut is made when DesktopIconWanted says so: the task desktopicon ticked, or a
; silent run over an install under the earlier names that had one (see [InstallDelete]).
Name: "{autoprograms}\Raccoon Finder"; Filename: "{app}\raccoon-finder.exe"; AppUserModelID: "io.github.doguri25.RaccoonFinder"
Name: "{autodesktop}\Raccoon Finder"; Filename: "{app}\raccoon-finder.exe"; AppUserModelID: "io.github.doguri25.RaccoonFinder"; Check: DesktopIconWanted

[Run]
Filename: "{app}\raccoon-finder.exe"; Description: "{cm:RfLaunch}"; Flags: nowait postinstall skipifsilent
; The restart after an update: the app's updater runs this installer with /SILENT ... /RFRESTART=1
; and quits, and the app starts again once it is installed. Only in a silent run (skipifnotsilent;
; an interactive run has the box above), and postinstall so that it comes after ssPostInstall,
; where [Code] runs `--winx on` and `--resident-setting on`: an entry without postinstall runs before
; it, and the running app would make them end with 3. As postinstall, it runs as the user who started Setup.
Filename: "{app}\raccoon-finder.exe"; Flags: nowait postinstall skipifnotsilent; Check: RestartAsked

; No [UninstallRun]: `raccoon-finder.exe --cleanup` is run from [Code] below, because its
; arguments depend on the question asked at the start of the uninstall and its exit code is reported.

[Code]
var
  BackupSettings: Boolean;
  // Whether an install under the app's earlier names left a desktop shortcut, looked for before
  // [InstallDelete] removes it, and whether the box of desktopicon was ticked for it already.
  EarlierDesktopIcon: Boolean;
  DesktopIconOffered: Boolean;

// UsePreviousAppDir: whether the folder of the install before this one, as its record in the Apps
// list has it, is offered again. Setup asks as it makes the wizard (a silent run's too), before
// InitializeWizard. A record without a folder, or none, is left to Setup (True: no folder, a new
// install's default); a folder that is gone is not taken again.
function PreviousAppDirThere(): Boolean;
var
  Dir: String;
begin
  Result := True;
  if RegQueryStringValue(HKA, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#UninstallKey}',
    'Inno Setup: App Path', Dir) and (Dir <> '') and not DirExists(Dir) then
  begin
    Log('the folder of the install before this one is gone, so it is not used again: ' + Dir);
    Result := False;
  end;
end;

// The wizard is made in a silent run too, unseen, so this runs on every install, before anything
// is removed.
procedure InitializeWizard();
begin
  EarlierDesktopIcon := FileExists(ExpandConstant('{autodesktop}\Racoon Finder.lnk'));
  if EarlierDesktopIcon then
    Log('the install under the earlier names has a desktop shortcut: it is made again under this name');
end;

// Over such an install the box of desktopicon starts ticked, once: with UsePreviousTasks=no and
// the task's unchecked flag it would start unticked, and the shortcut would be gone. The list of
// tasks is filled only as its page is shown, so the box is ticked here: WizardSelectTasks in
// InitializeWizard would find no box to tick. Unticked by the person, it stays so when the page is
// shown again.
procedure CurPageChanged(CurPageID: Integer);
begin
  if (CurPageID = wpSelectTasks) and EarlierDesktopIcon and not DesktopIconOffered then
  begin
    DesktopIconOffered := True;
    WizardSelectTasks('desktopicon');
  end;
end;

// The desktop shortcut of [Icons]: the box ticked (or /TASKS naming desktopicon); and in a silent
// run over an install under the earlier names that had one, always, whatever the unseen page of
// tasks was left with.
function DesktopIconWanted(): Boolean;
begin
  Result := WizardIsTaskSelected('desktopicon') or (WizardSilent and EarlierDesktopIcon);
end;

// The [Run] entry that starts the app again after an update: only when the command line has
// /RFRESTART=1 (the app's updater passes it; the name is matched in any case).
function RestartAsked(): Boolean;
begin
  Result := ExpandConstant('{param:RFRESTART|0}') = '1';
end;

// After an update the app starts this installer and then ends, which can take some seconds while
// it stops running jobs. Setup must not look for running copies before that: in a silent run, a
// copy the Restart Manager can't close makes Setup abort without a word. So with /RFRESTART=1 it
// waits, up to 30 s, while the app's mutex (rf_core::identity::RUNNING_MUTEX, held by the
// installed copy for its whole life) exists, or the one of a copy under the app's earlier names.
// PrepareToInstall runs before that look. A copy still running after the wait is asked to end
// (EndRunningApp).
procedure WaitForRunningApp(Longest: Integer);
var
  Waited: Integer;
begin
  Waited := 0;
  while CheckForMutexes('{#RunningMutex},{#EarlierRunningMutex}') and (Waited < Longest) do
  begin
    Sleep(250);
    Waited := Waited + 250;
  end;
  if Waited > 0 then
    Log(Format('waited %d ms for the running app to end', [Waited]));
end;

// Asks an installed copy that runs to end, and waits for it (`raccoon-finder.exe --quit`, up to
// 30 s): a resident app waits in the tray, where CloseApplications finds no window to close. Exit
// code 3, the app still runs (it asks about its jobs, say), stops the install before anything is
// removed: the message is this function's result, and a silent run ends with Inno's exit code 7.
// After any other failure, which is only logged, the copy is left to CloseApplications (closed,
// never forced): a version that does not know --quit yet (0.7.3 and before: exit code 2) is never
// resident.
function EndRunningApp(): String;
var
  Exe: String;
  Code: Integer;
begin
  Result := '';
  Exe := ExpandConstant('{app}\raccoon-finder.exe');
  if not CheckForMutexes('{#RunningMutex}') or not FileExists(Exe) then Exit;
  if not Exec(Exe, '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code) then
    Log('--quit failed: could not start ' + Exe + ': ' + SysErrorMessage(Code))
  else if Code = 3 then
  begin
    Log('--quit exit code 3: the app still runs, so nothing is installed');
    Result := CustomMessage('RfQuitRunning');
  end
  else if Code <> 0 then
    Log('--quit failed: exit code ' + IntToStr(Code))
  else
  begin
    Log('--quit done');
    // The app lets its lock go a moment before its process, which holds the mutex, ends.
    WaitForRunningApp(10000);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  if RestartAsked() then
    WaitForRunningApp(30000);
  Result := EndRunningApp();
end;

// A task the app itself carries out: `raccoon-finder.exe <Params>`, hidden, waited for. A failure is
// logged (CI looks for '<Params> failed') and said unless silent, in the messages whose names start
// with Prefix, and never stops the install: the app is installed either way.
procedure TurnOn(const Params, Prefix: String);
var
  Exe, Note: String;
  Code: Integer;
begin
  Exe := ExpandConstant('{app}\raccoon-finder.exe');
  if not Exec(Exe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code) then
  begin
    Log(Params + ' failed: could not start ' + Exe + ': ' + SysErrorMessage(Code));
    Note := CustomMessage(Prefix + 'NotStarted');
  end
  else
  begin
    if Code = 0 then
    begin
      Log(Params + ' done');
      Exit;
    end;
    Log(Params + ' failed: exit code ' + IntToStr(Code));
    // 1 failed (what it had changed is put back), 2 not here, 3 the app runs; any other code is
    // said as a failure with its number.
    if Code = 2 then
      Note := CustomMessage(Prefix + 'NotHere')
    else if Code = 3 then
      Note := CustomMessage(Prefix + 'Running')
    else
      Note := CustomMessage(Prefix + 'Failed');
    StringChangeEx(Note, '[code]', IntToStr(Code), True);
  end;
  if not WizardSilent then
    SuppressibleMsgBox(Note, mbError, MB_OK, IDOK);
end;

// The tasks winx and resident. ssPostInstall comes after the files are in place and before the
// postinstall [Run] entries that start the app (the last page's box, or the restart an update asks
// for), whose instance lock would make them end with 3.
procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep <> ssPostInstall then Exit;
  if WizardIsTaskSelected('winx') then
    TurnOn('--winx on', 'RfWinx');
  if WizardIsTaskSelected('resident') then
    TurnOn('--resident-setting on', 'RfResident');
end;

// Asked once, before anything is removed. No answer (silent uninstall) means no backup.
function InitializeUninstall(): Boolean;
begin
  Result := True;
  BackupSettings := False;
  if not UninstallSilent then
    BackupSettings := SuppressibleMsgBox(CustomMessage('RfBackupAsk'),
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) = IDYES;
end;

// Ends the uninstall with a message (none when silent): Abort in usUninstall stops it before the
// uninstall log is processed, so no file is removed and the uninstaller can be run again.
procedure StopUninstall(const Why, MessageName: String);
begin
  Log('stopping the uninstall, no file removed: ' + Why);
  if not UninstallSilent then
    SuppressibleMsgBox(CustomMessage(MessageName), mbError, MB_OK, IDOK);
  Abort;
end;

// The same stop once --cleanup has deleted the app's data: only the program is kept.
procedure KeepProgram(const Why, MessageName: String);
begin
  Log('stopping the uninstall, the program kept (the app''s data was already removed): ' + Why);
  if not UninstallSilent then
    SuppressibleMsgBox(CustomMessage(MessageName), mbError, MB_OK, IDOK);
  Abort;
end;

// Whether the default value of HKCU\Software\Classes\<Key> runs this install's rf-open.exe (the
// case of a path does not matter to Windows). A value someone else wrote never names it.
function KeyRunsLauncher(const Key: String): Boolean;
var
  Command: String;
begin
  Result := RegQueryStringValue(HKEY_CURRENT_USER, 'Software\Classes\' + Key, '', Command)
    and (Pos(AnsiLowerCase(ExpandConstant('{app}\rf-open.exe')), AnsiLowerCase(Command)) > 0);
end;

// Whether any key of the File Explorer replacement still runs this install's rf-open.exe: the
// keys of `changes` in crates/rf-ui/src/winx.rs, Win+E's included (a test in apps/raccoon-finder
// holds this list to it). --cleanup reverts them one by one and goes on past one that fails, so
// one key put back says nothing of the others.
function ReplacementStillOn(): Boolean;
begin
  Result := KeyRunsLauncher('Directory\shell\open\command')
    or KeyRunsLauncher('Directory\shell\explore\command')
    or KeyRunsLauncher('Drive\shell\open\command')
    or KeyRunsLauncher('Drive\shell\explore\command')
    or KeyRunsLauncher('CLSID\{20D04FE0-3AEA-1069-A2D8-08002B30309D}\shell\open\command')
    or KeyRunsLauncher('CLSID\{645FF040-5081-101B-9F08-00AA002F954E}\shell\open\command')
    or KeyRunsLauncher('CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\shell\opennewwindow\command');
end;

// Runs before the files are deleted (usUninstall comes before the uninstall log is processed),
// while raccoon-finder.exe and rf-open.exe are still there. --cleanup asks a running app to quit,
// deletes the saved AI keys, puts back what the app changed (the File Explorer replacement and the
// start at sign-in too), and deletes its settings, cache and logs. The uninstall stops, removing no
// file, when the user can fix the cause and run the uninstaller again: the app still runs (3) or the
// backup failed (4), which both leave the replacement in place; or the replacement still runs this
// rf-open.exe once --cleanup is over, however it ended, and deleting the launcher would leave folders
// that no longer open. In that
// last case after a --cleanup that finished (0), the app's data is already gone and only the
// program is kept (RfWinxNoRecord). Any other failure is reported (unless silent) and the
// uninstall goes on.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Exe, Params, Backup, Note: String;
  Code: Integer;
  Started: Boolean;
begin
  if CurUninstallStep <> usUninstall then Exit;
  Exe := ExpandConstant('{app}\raccoon-finder.exe');
  Started := False;
  Code := 0;
  if FileExists(Exe) then
  begin
    Params := '--cleanup';
    if BackupSettings then
    begin
      Backup := ExpandConstant('{userdocs}\RaccoonFinder-settings-backup.toml');
      Params := Params + ' --backup-settings "' + Backup + '"';
    end;
    Started := Exec(Exe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code);
    if not Started then
      Log('--cleanup failed: could not start ' + Exe + ': ' + SysErrorMessage(Code))
    else if Code = 0 then
      Log('--cleanup done')
    else
      Log('--cleanup exit code ' + IntToStr(Code));
    if Started and (Code = 3) then
      StopUninstall('the app is still running', 'RfCleanupRunning');
    if Started and (Code = 4) then
      StopUninstall('the settings could not be backed up', 'RfBackupFailed');
  end
  else
    Log('--cleanup not run: ' + Exe + ' is missing');
  // Exit code 0 means --cleanup reverted all it had a record of and deleted the app's data: with
  // no record of these keys, turning the replacement off in the app can't put them back either.
  if ReplacementStillOn() then
  begin
    if Started and (Code = 0) then
      KeepProgram('folders still open through ' + ExpandConstant('{app}\rf-open.exe') + ', with no record to put back', 'RfWinxNoRecord')
    else
      StopUninstall('folders still open through ' + ExpandConstant('{app}\rf-open.exe'), 'RfWinxStillOn');
  end;
  if UninstallSilent or not FileExists(Exe) then Exit;
  if not Started then
    SuppressibleMsgBox(CustomMessage('RfCleanupNotStarted'), mbError, MB_OK, IDOK)
  else if Code <> 0 then
  begin
    Note := CustomMessage('RfCleanupPartly');
    StringChangeEx(Note, '[code]', IntToStr(Code), True);
    SuppressibleMsgBox(Note, mbError, MB_OK, IDOK);
  end;
end;
