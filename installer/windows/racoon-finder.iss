; Racoon Finder, per-user Windows installer (Inno Setup 6). Saved as UTF-8 with a BOM: Inno reads
; a script without one as ANSI and would garble the Korean text below.
;
; In English and Korean: the one of Windows' user interface, without asking; on a Windows in
; another language the list of the two, English chosen, as the app speaks English there. An upgrade
; keeps the language of the install before it (UsePreviousLanguage, on by default), and the
; uninstaller speaks the language the install chose. The script's own words are in
; [CustomMessages], one of each per language.
;
; Build (see installer/windows/README.md):
;   ISCC.exe /DAppVersion=0.6.0 /DArch=x64 /DSource=C:\path\to\folder\with\exe racoon-finder.iss
;   AppVersion  plain x.y.z, the workspace version
;   Arch        x64 or arm64, which Windows the installer accepts
;   Source      folder that holds racoon-finder.exe and rf-open.exe (the portable zip's files)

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
  #error Pass /DSource=<folder holding racoon-finder.exe and rf-open.exe>
#endif
#if (Arch != "x64") && (Arch != "arm64")
  #error Arch must be x64 or arm64
#endif

[Setup]
; AppId identifies this program to Windows and to later installers (upgrade in place, one entry
; in the Apps list). It was generated once and MUST NEVER CHANGE, or an upgrade installs a second copy.
AppId={{54915450-7901-40BC-8D23-4F3D018ABAEE}
AppName=Racoon Finder
AppVersion={#AppVersion}
AppVerName=Racoon Finder {#AppVersion}
AppPublisher=doguri25
VersionInfoVersion={#AppVersion}
VersionInfoProductName=Racoon Finder
UninstallDisplayName=Racoon Finder
; The Apps list shows the icon of the installed exe (apps/racoon-finder/build.rs puts
; installer/icons/app.ico in it); the installer and the uninstaller carry the same icon.
UninstallDisplayIcon={app}\racoon-finder.exe
; Relative to this script's folder, the default source directory.
SetupIconFile=..\icons\app.ico
; Per user: no administrator prompt, nothing outside the user's profile.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\RacoonFinder
DefaultGroupName=Racoon Finder
DisableProgramGroupPage=yes
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
; An upgrade closes the running app first and does not start it again by itself.
CloseApplications=yes
RestartApplications=no
; The tasks start as [Tasks] says on every run, never as the install before chose them. With the
; default (yes) Setup restores the last install's choices before the wizard and /TASKS, whatever
; the flags say, so an upgrade or a silent update would run `--winx on` again after the person had
; turned the replacement off in the app. The replacement is turned on only when this run asks for
; it: the box ticked, or /TASKS (/MERGETASKS) naming winx. A desktop shortcut made before stays
; when its box is left unticked: Setup does not delete it, and the uninstaller still does.
UsePreviousTasks=no
OutputBaseFilename=RacoonFinder-setup-{#AppVersion}-windows-{#Arch}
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
english.RfLaunch=Launch Racoon Finder
korean.RfLaunch=Racoon Finder 실행
; The task winx, and what is said when `racoon-finder.exe --winx on` fails (the exit codes of
; apps/racoon-finder/src/winx.rs). Both use the name of the app's own setting and the way to it,
; View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On (view-winx in crates/rf-ui/i18n).
english.RfWinx=Replace File Explorer (Experimental): open folders in Racoon Finder
korean.RfWinx=탐색기 대체 (실험적): 폴더를 탐색기 대신 Racoon Finder에서 열기
english.RfWinxNotStarted=File Explorer was not replaced: the app couldn't be started to do it. Racoon Finder is installed.%nTurn it on later in the app: View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On.
korean.RfWinxNotStarted=탐색기 대체를 켜려고 앱을 실행하지 못해 켜지 않았습니다. Racoon Finder는 설치했습니다.%n나중에 앱에서 켜 주세요: 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기
english.RfWinxFailed=File Explorer couldn't be replaced (exit code [code]). Racoon Finder is installed, and folders still open in File Explorer.%nTurn it on later in the app: View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On.
korean.RfWinxFailed=탐색기 대체를 켜지 못했습니다 (종료 코드 [code]). Racoon Finder는 설치했고, 폴더는 그대로 탐색기에서 열립니다.%n나중에 앱에서 켜 주세요: 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기
english.RfWinxNotHere=This copy of Racoon Finder can't replace File Explorer (exit code 2). Racoon Finder is installed, and folders still open in File Explorer.
korean.RfWinxNotHere=이 Racoon Finder로는 탐색기를 대체할 수 없습니다 (종료 코드 2). Racoon Finder는 설치했고, 폴더는 그대로 탐색기에서 열립니다.
english.RfWinxRunning=File Explorer was not replaced because Racoon Finder is running (exit code 3). Racoon Finder is installed.%nTurn it on in the app: View ▸ Settings ▸ Replace File Explorer (Experimental) ▸ On.
korean.RfWinxRunning=Racoon Finder가 실행 중이라 탐색기 대체를 켜지 않았습니다 (종료 코드 3). Racoon Finder는 설치했습니다.%n앱에서 켜 주세요: 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) ▸ 켜기
english.RfBackupAsk=Back up the settings before uninstalling?%n%nYes copies the settings file to RacoonFinder-settings-backup.toml in your Documents folder.
korean.RfBackupAsk=삭제하기 전에 설정을 백업할까요?%n%n"예"를 누르면 설정 파일을 문서 폴더의 RacoonFinder-settings-backup.toml로 복사합니다.
english.RfCleanupNotStarted=The program that cleans up the app's data couldn't be started. Uninstalling goes on.%nIf the folders %APPDATA%\RacoonFinder and %LOCALAPPDATA%\RacoonFinder are still there, delete them yourself.
korean.RfCleanupNotStarted=앱의 데이터를 정리하는 프로그램을 실행하지 못했습니다. 프로그램은 계속 삭제합니다.%n%APPDATA%\RacoonFinder 와 %LOCALAPPDATA%\RacoonFinder 폴더가 남아 있으면 직접 지워 주세요.
english.RfBackupFailed=The settings couldn't be backed up, so the app's settings and history were not deleted (exit code 4).%nUninstalling goes on. The settings are left as they were.
korean.RfBackupFailed=설정을 백업하지 못해 앱의 설정과 기록은 지우지 않았습니다 (종료 코드 4).%n프로그램은 계속 삭제합니다. 설정은 그대로 남아 있습니다.
english.RfCleanupPartly=Not all of the app's data could be cleaned up (exit code [code]).%nUninstalling goes on. If the folders %APPDATA%\RacoonFinder and %LOCALAPPDATA%\RacoonFinder are still there, delete them yourself.
korean.RfCleanupPartly=앱의 데이터를 모두 정리하지 못했습니다 (종료 코드 [code]).%n프로그램은 계속 삭제합니다. %APPDATA%\RacoonFinder 와 %LOCALAPPDATA%\RacoonFinder 폴더가 남아 있으면 직접 지워 주세요.

[Tasks]
Name: "desktopicon"; Description: "{cm:RfDesktopIcon}"; Flags: unchecked
; Off unless ticked in this run or named in /TASKS: see UsePreviousTasks above. [Code] runs
; `--winx on` for it once the files are in place.
Name: "winx"; Description: "{cm:RfWinx}"; Flags: unchecked

[Files]
; The program and the launcher the File Explorer replacement registers (apps/rf-open), which must
; sit beside it. No `portable` marker file: its absence is what makes the app keep its data in
; %APPDATA%\RacoonFinder and %LOCALAPPDATA%\RacoonFinder.
Source: "{#Source}\racoon-finder.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Source}\rf-open.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; The AppUserModelID is the same as identity::AUMID, so notifications show the app's name and icon.
Name: "{autoprograms}\Racoon Finder"; Filename: "{app}\racoon-finder.exe"; AppUserModelID: "io.github.doguri25.RacoonFinder"
Name: "{autodesktop}\Racoon Finder"; Filename: "{app}\racoon-finder.exe"; AppUserModelID: "io.github.doguri25.RacoonFinder"; Tasks: desktopicon

[Run]
Filename: "{app}\racoon-finder.exe"; Description: "{cm:RfLaunch}"; Flags: nowait postinstall skipifsilent

; No [UninstallRun]: `racoon-finder.exe --cleanup` is run from [Code] below, because its
; arguments depend on the question asked at the start of the uninstall and its exit code is reported.

[Code]
var
  BackupSettings: Boolean;

// The task winx: `racoon-finder.exe --winx on`, hidden, waited for. ssPostInstall comes after the
// files are in place and before the [Run] entry that starts the app from the last page, whose
// instance lock would make it end with 3. A failure is logged (CI looks for '--winx on failed')
// and said unless silent, and never stops the install: the app is installed either way.
procedure CurStepChanged(CurStep: TSetupStep);
var
  Exe, Note: String;
  Code: Integer;
begin
  if CurStep <> ssPostInstall then Exit;
  if not WizardIsTaskSelected('winx') then Exit;
  Exe := ExpandConstant('{app}\racoon-finder.exe');
  if not Exec(Exe, '--winx on', '', SW_HIDE, ewWaitUntilTerminated, Code) then
  begin
    Log('--winx on failed: could not start ' + Exe + ': ' + SysErrorMessage(Code));
    Note := CustomMessage('RfWinxNotStarted');
  end
  else
  begin
    if Code = 0 then
    begin
      Log('--winx on done');
      Exit;
    end;
    Log('--winx on failed: exit code ' + IntToStr(Code));
    // 1 failed (what it had changed is put back), 2 not here, 3 the app runs; any other code is
    // said as a failure with its number.
    if Code = 2 then
      Note := CustomMessage('RfWinxNotHere')
    else if Code = 3 then
      Note := CustomMessage('RfWinxRunning')
    else
      Note := CustomMessage('RfWinxFailed');
    StringChangeEx(Note, '[code]', IntToStr(Code), True);
  end;
  if not WizardSilent then
    SuppressibleMsgBox(Note, mbError, MB_OK, IDOK);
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

// Runs before the files are deleted (usUninstall comes before the uninstall log is processed),
// while racoon-finder.exe and rf-open.exe are still there. --cleanup asks a running app to quit,
// puts back what the app changed (the File Explorer replacement too), and deletes its settings,
// cache and logs. A failure is reported but never stops the uninstall.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Exe, Params, Backup, Note: String;
  Code: Integer;
begin
  if CurUninstallStep <> usUninstall then Exit;
  Exe := ExpandConstant('{app}\racoon-finder.exe');
  if not FileExists(Exe) then Exit;
  Params := '--cleanup';
  if BackupSettings then
  begin
    Backup := ExpandConstant('{userdocs}\RacoonFinder-settings-backup.toml');
    Params := Params + ' --backup-settings "' + Backup + '"';
  end;
  if not Exec(Exe, Params, '', SW_HIDE, ewWaitUntilTerminated, Code) then
  begin
    Log('could not start ' + Exe + ': ' + SysErrorMessage(Code));
    if not UninstallSilent then
      SuppressibleMsgBox(CustomMessage('RfCleanupNotStarted'), mbError, MB_OK, IDOK);
  end
  else if Code <> 0 then
  begin
    Log('--cleanup exit code ' + IntToStr(Code));
    if not UninstallSilent then
    begin
      if Code = 4 then
        SuppressibleMsgBox(CustomMessage('RfBackupFailed'), mbError, MB_OK, IDOK)
      else
      begin
        Note := CustomMessage('RfCleanupPartly');
        StringChangeEx(Note, '[code]', IntToStr(Code), True);
        SuppressibleMsgBox(Note, mbError, MB_OK, IDOK);
      end;
    end;
  end;
end;
