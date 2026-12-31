; W1GIV Station for Windows (Inno Setup 6). Built by CI:
;   iscc /DVersion=1.2.3 /DSourceDir=..\dist\win /DNotices=..\..\THIRD_PARTY_NOTICES.txt station\windows\installer.iss
;
; Installs for the current user only, with no administrator rights, so that the station app can update itself
; silently (it downloads a release's installer, checks it against SHA256SUMS and runs it with /VERYSILENT). The app
; starts at logon from the user's Startup folder under "conhost.exe --headless" (no window to close by mistake):
; UI Automation has to run in the user's own session, so it is not a service.
;
; Silent install with pairing: W1GIV-Station-Setup-X.Y.Z.exe /VERYSILENT /SERVER=http://host:8080 /CODE=ABCD-EFGH
;
; installer-rust.iss builds the same installer around the Rust station app (W1GIV-Station-Rust-Setup-X.Y.Z.exe). It is
; deliberately the same product (AppId, folders, Startup shortcut, pairing), so either one installs over the other and
; exactly one station app is left. Each app updates itself only with its own installer's name.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef SourceDir
  #ifdef Rust
    #define SourceDir "..\..\rust\target\release"
  #else
    #define SourceDir "..\dist\win"
  #endif
#endif
#ifdef Rust
  #define Kind " (Rust)"
  #define Output "W1GIV-Station-Rust-Setup-"
#else
  #define Kind ""
  #define Output "W1GIV-Station-Setup-"
#endif
#ifndef Notices
  #define Notices "..\..\THIRD_PARTY_NOTICES.txt"
#endif

[Setup]
AppId={{F7341D6D-53B9-493D-95A9-0B9F4CF95A29}
AppName=W1GIV Station
AppVersion={#Version}
AppVerName=W1GIV Station{#Kind} {#Version}
AppPublisher=W1GIV project
AppPublisherURL=https://github.com/gemivnet/W1GIV
AppSupportURL=https://github.com/gemivnet/W1GIV/issues
AppUpdatesURL=https://github.com/gemivnet/W1GIV/releases
VersionInfoVersion={#Version}
DefaultDirName={userpf}\W1GIV Station
DisableDirPage=yes
DefaultGroupName=W1GIV Station
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=before-you-install.txt
OutputDir=..\dist
OutputBaseFilename={#Output}{#Version}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=W1GIV Station{#Kind}
UninstallDisplayIcon={app}\w1giv-station.exe
CloseApplications=no

[Files]
; host.ps1 before the program: a run that cannot write it has not touched the program yet
#ifndef Rust
Source: "{#SourceDir}\host.ps1"; DestDir: "{app}"; Flags: ignoreversion
#endif
Source: "{#SourceDir}\w1giv-station.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "idle-check.ps1"; Flags: dontcopy
Source: "..\..\LICENSE"; DestDir: "{app}\licenses"; DestName: "LICENSE.txt"
Source: "..\..\LICENSE-EXCEPTION.txt"; DestDir: "{app}\licenses"
Source: "{#Notices}"; DestDir: "{app}\licenses"; DestName: "THIRD_PARTY_NOTICES.txt"
Source: "before-you-install.txt"; DestDir: "{app}"
Source: "allow-sound-card-restart.ps1"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\W1GIV Station"; Filename: "{app}\w1giv-station.exe"; Parameters: "open"; Comment: "This station's page on your W1GIV server"
; w1giv-watch.exe starts the app, again if it crashes, and puts the version before back if a new one does not stay up
Name: "{userstartup}\W1GIV Station"; Filename: "{sys}\conhost.exe"; Parameters: "--headless ""{app}\w1giv-watch.exe"" supervise --app ""{app}\w1giv-station.exe"""; WorkingDir: "{app}"; Comment: "Runs the W1GIV station app"

[Tasks]
Name: "wsjtx"; Description: "Download and install WSJT-X 3.0.2 (from its official release on GitHub)"; Check: NeedsWsjtx

[Run]
Filename: "{app}\w1giv-station.exe"; Parameters: "open"; Description: "Open this station's page on the server"; Flags: postinstall nowait skipifsilent unchecked

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM w1giv-watch.exe"; Flags: runhidden; RunOnceId: "StopWatch"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM w1giv-station.exe"; Flags: runhidden; RunOnceId: "StopStation"
; the unkey watch runs from a copy of the program in the station's folder (watch\w1giv-watcher-*), or when that folder
; would not take it in {localappdata}\W1GIV Station Watch. It puts the radio on
; receive when the app above goes: a few seconds for that, then it is ended too, so that the folder can be removed
Filename: "{sys}\ping.exe"; Parameters: "-n 5 127.0.0.1"; Flags: runhidden; RunOnceId: "LetWatchUnkey"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /FI ""IMAGENAME eq w1giv-watcher*"""; Flags: runhidden; RunOnceId: "StopUnkeyWatch"

[UninstallDelete]
Type: filesandordirs; Name: "{commonappdata}\W1GIV Station"
Type: filesandordirs; Name: "{localappdata}\W1GIV Station Watch"
Type: filesandordirs; Name: "{app}\previous"
Type: files; Name: "{app}\w1giv-watch.exe"

[Code]
const
  WsjtxUrl = 'https://github.com/WSJTX/wsjtx/releases/download/v3.0.2/wsjtx-3.0.2-win64.exe';
  WsjtxSha256 = '4d3a5ee72652abe4dc4d74b1e15ea4d96cb4af5b519d8d93139cf9a5e0ebe414';

var
  PairPage: TInputQueryWizardPage;
  DownloadPage: TDownloadWizardPage;
  // whether this run stopped a running station app, and whether it started one
  Stopped, Started: Boolean;

function HomeDir(): String;
begin
  Result := ExpandConstant('{commonappdata}\W1GIV Station');
end;

function IsPaired(): Boolean;
begin
  Result := FileExists(HomeDir() + '\pairing.json');
end;

function NeedsWsjtx(): Boolean;
begin
  Result := not (FileExists('C:\WSJT\wsjtx\bin\wsjtx.exe')
    or FileExists(ExpandConstant('{commonpf64}\wsjtx\bin\wsjtx.exe'))
    or FileExists(ExpandConstant('{commonpf32}\wsjtx\bin\wsjtx.exe')));
end;

procedure InitializeWizard();
begin
  PairPage := CreateInputQueryPage(wpLicense, 'Pair with your W1GIV server',
    'Open the server''s Setup page (Station computer) to get a pairing code.',
    'The station app takes its settings from the server: which radio, which sound devices, your call sign and grid. ' +
    'Already paired: leave both empty to keep it, or enter a new code to pair again.');
  PairPage.Add('Server address (for example http://192.0.2.10:8080):', False);
  PairPage.Add('Pairing code:', False);
  PairPage.Values[0] := ExpandConstant('{param:SERVER|}');
  PairPage.Values[1] := ExpandConstant('{param:CODE|}');
  DownloadPage := CreateDownloadPage('Downloading WSJT-X', 'WSJT-X 3.0.2 from its official release', nil);
end;

// Inno calls this in silent installs too (it simulates the Next clicks), so nothing here may wait for a person then:
// a silent install without /SERVER and /CODE installs unpaired (pair later with "w1giv-station pair"), and a silent
// install or self-update never downloads or starts the WSJT-X installer.
function NextButtonClick(CurPageID: Integer): Boolean;
begin
  Result := True;
  // Pairing again (a new server, or the station was unpaired): a paired station may leave both empty to keep its pairing.
  if (CurPageID = PairPage.ID) and not WizardSilent() and
     ((not IsPaired() and ((Trim(PairPage.Values[0]) = '') or (Trim(PairPage.Values[1]) = ''))) or
      (IsPaired() and ((Trim(PairPage.Values[0]) = '') <> (Trim(PairPage.Values[1]) = '')))) then begin
    if IsPaired() then
      MsgBox('Enter both the server address and a new pairing code, or leave both empty to keep this station''s pairing.', mbError, MB_OK)
    else
      MsgBox('Enter the server address and the pairing code from its Setup page.', mbError, MB_OK);
    Result := False;
  end;
  if (CurPageID = wpReady) and not WizardSilent() and WizardIsTaskSelected('wsjtx') then begin
    DownloadPage.Clear;
    DownloadPage.Add(WsjtxUrl, 'wsjtx-3.0.2-win64.exe', WsjtxSha256);
    DownloadPage.Show;
    try
      try
        DownloadPage.Download;
      except
        MsgBox('WSJT-X could not be downloaded: ' + GetExceptionMessage + '. Install it yourself from https://wsjt.sourceforge.io and run this setup again.', mbError, MB_OK);
        Result := False;
      end;
    finally
      DownloadPage.Hide;
    end;
  end;
end;

function ProcessIdToSessionId(ProcessId: LongWord; var SessionId: LongWord): LongWord;
  external 'ProcessIdToSessionId@kernel32.dll stdcall';
function GetCurrentProcessId(): LongWord;
  external 'GetCurrentProcessId@kernel32.dll stdcall';

// Session 0 (a service, SSH, a task that runs without a logged-on user) has no desktop: an app started there cannot
// press WSJT-X's buttons. /ALLOWSESSION0=1 is for the build's own test, whose runner may be one.
function InSessionZero(): Boolean;
var
  Session: LongWord;
begin
  Result := (ProcessIdToSessionId(GetCurrentProcessId(), Session) <> 0) and (Session = 0)
    and (ExpandConstant('{param:ALLOWSESSION0|0}') <> '1');
end;

// Whether a file of the installed app can be replaced now: renamed away and back. A moment is allowed for a program
// that was just stopped to let go of it.
function Replaceable(Name: String): Boolean;
var
  Path: String;
  I: Integer;
begin
  Path := ExpandConstant('{app}\') + Name;
  Result := not FileExists(Path);
  I := 0;
  while not Result and (I < 20) do begin
    if RenameFile(Path, Path + '.probe') then
      Result := RenameFile(Path + '.probe', Path)
    else
      Sleep(250);
    I := I + 1;
  end;
end;

// the app's self-update passes /UPDATE
function IsUpdate(): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), '/UPDATE') = 0 then
      Result := True;
end;

// This version did not stay up here before and the one before was put back (failed-version, written by the supervisor).
// An app that old (1.15.4) knows nothing of the note and would install it again at once, without end.
function FailedBefore(): Boolean;
var
  Text: AnsiString;
begin
  Result := LoadStringFromFile(HomeDir() + '\failed-version', Text) and (Trim(String(Text)) = '{#Version}');
end;

// Replacing a running app is held to the rule its self-update keeps: only while the server says the station is idle
// (idle-check.ps1). What cannot be read counts as busy. Then:
// the running app holds its exe open: stop it (and its PowerShell hosts) before the files are replaced. WSJT-X and
// rigctld keep running; the new app takes them over (and starts WSJT-X again: its radio link went through the app).
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  if InSessionZero() then begin
    Log('refused: this is session 0, where the station app could not press any button. Run the installer as the user ' +
      'logged on at the computer (see STATION-SWITCH.md). Nothing was changed.');
    Result := 'This is session 0, where the station app cannot press any button. Run the installer as the user logged on ' +
      'at the computer. Nothing was changed.';
    exit;
  end;
  // only an app's own update: a person who runs this installer may try it again
  if IsUpdate() and FailedBefore() then begin
    Log('refused: this version did not stay up on this computer before');
    Result := 'Version {#Version} did not stay up on this computer before, so the update was not installed. Nothing was changed. ' +
      'Run the installer yourself to try it again.';
    exit;
  end;
  ExtractTemporaryFile('idle-check.ps1');
  if not Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
      '-NoProfile -NonInteractive -ExecutionPolicy Bypass -File "' + ExpandConstant('{tmp}\idle-check.ps1') + '" -HomeDir "' +
      HomeDir() + '"', '', SW_HIDE, ewWaitUntilTerminated, Code)
     or (Code <> 0) then begin
    Result := 'The station app is running and the server does not say the station is idle (transmitting, Enable Tx on, ' +
      'a transmission in the last 30 minutes, or the server cannot be asked). Nothing was changed. Try again later, ' +
      'or stop the station app first.';
    exit;
  end;
  // the supervisor first, or it starts the app again. taskkill answers 0 only when it ended something. The app can end
  // with its supervisor (Node keeps its children in a job that Windows closes with it), so either one counts
  Stopped := Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM w1giv-watch.exe', '', SW_HIDE, ewWaitUntilTerminated, Code)
    and (Code = 0);
  if Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM w1giv-station.exe', '', SW_HIDE, ewWaitUntilTerminated, Code)
     and (Code = 0) then
    Stopped := True;
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "Get-CimInstance Win32_Process | Where-Object { $_.Name -eq ''powershell.exe'' -and ' +
    '$_.CommandLine -like ''*W1GIV Station*host.ps1*'' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
  // no mix of two versions: a file that cannot be replaced ends the run before any is (the app is started again)
  if not Replaceable('host.ps1') or not Replaceable('w1giv-station.exe') then
    Result := 'A file of the installed station app is held open, so nothing was changed. Close what holds it and try again.';
end;

procedure StartApp();
var
  Code: Integer;
  Line: String;
begin
  Line := '--headless "' + ExpandConstant('{app}\w1giv-station.exe') + '" run';
  if FileExists(ExpandConstant('{app}\w1giv-watch.exe')) then
    Line := '--headless "' + ExpandConstant('{app}\w1giv-watch.exe') + '" supervise --app "' + ExpandConstant('{app}\w1giv-station.exe') + '"';
  Exec(ExpandConstant('{sys}\conhost.exe'), Line, ExpandConstant('{app}'), SW_HIDE, ewNoWait, Code);
  Started := True;
end;

// A run that failed or was cancelled after it stopped the app: the installed one runs again.
procedure DeinitializeSetup();
begin
  if Stopped and not Started and FileExists(ExpandConstant('{app}\w1giv-station.exe')) then
    StartApp();
end;

// Before the files are replaced: an update keeps the version before beside the new one. The supervisor is that older
// program where it can supervise, so that a new one that does not start at all is still replaced.
var
  SupervisorKept: Boolean;

procedure KeepPrevious();
var
  Code: Integer;
  Prev, Old: String;
begin
  Prev := ExpandConstant('{app}\previous');
  Old := ExpandConstant('{app}\w1giv-station.exe');
  DelTree(Prev, True, True, True);
  // w1giv-watch.exe is what Startup runs: it is only ever written over, never taken away first, so that a copy that
  // fails leaves the shortcut with a target
  SupervisorKept := False;
  if not IsUpdate() or not FileExists(Old) then
    exit;
  ForceDirectories(Prev);
  if not FileCopy(Old, Prev + '\w1giv-station.exe', False) then
    exit;
  if FileExists(ExpandConstant('{app}\host.ps1')) then
    FileCopy(ExpandConstant('{app}\host.ps1'), Prev + '\host.ps1', False);
  if Exec(Prev + '\w1giv-station.exe', 'supervise --probe', '', SW_HIDE, ewWaitUntilTerminated, Code) and (Code = 0) then
    SupervisorKept := FileCopy(Old, ExpandConstant('{app}\w1giv-watch.exe'), False);
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
  OutFile: String;
begin
  if CurStep = ssInstall then begin
    KeepPrevious();
    // WSJT-X's own installer, shown, so its licence and choices are the user's (only after an interactive download:
    // a silent install or update never fetches it)
    if not WizardSilent() and WizardIsTaskSelected('wsjtx') and FileExists(ExpandConstant('{tmp}\wsjtx-3.0.2-win64.exe')) then
      if not Exec(ExpandConstant('{tmp}\wsjtx-3.0.2-win64.exe'), '', '', SW_SHOW, ewWaitUntilTerminated, Code) or (Code <> 0) then
        SuppressibleMsgBox('The WSJT-X installer did not finish. W1GIV Station is installed anyway; install WSJT-X before you use it.', mbInformation, MB_OK, IDOK);
  end;
  // The pairing token lives in ProgramData, which other local users may read by default: only this user, SYSTEM and
  // Administrators keep access (granted first; inheritance is dropped only if that worked, so nobody is locked out).
  if CurStep = ssPostInstall then begin
    ForceDirectories(HomeDir());
    if Exec(ExpandConstant('{sys}\icacls.exe'), '"' + HomeDir() + '" /grant:r "' + ExpandConstant('{username}') +
         ':(OI)(CI)F" /grant:r *S-1-5-18:(OI)(CI)F /grant:r *S-1-5-32-544:(OI)(CI)F', '', SW_HIDE, ewWaitUntilTerminated, Code)
       and (Code = 0) then
      Exec(ExpandConstant('{sys}\icacls.exe'), '"' + HomeDir() + '" /inheritance:r', '', SW_HIDE, ewWaitUntilTerminated, Code);
  end;
  if (CurStep = ssPostInstall) and (Trim(PairPage.Values[0]) <> '') and (Trim(PairPage.Values[1]) <> '') then begin
    OutFile := ExpandConstant('{tmp}\pair.txt');
    Exec(ExpandConstant('{cmd}'), '/C ""' + ExpandConstant('{app}\w1giv-station.exe') + '" pair --server "' + Trim(PairPage.Values[0]) +
      '" --code "' + Trim(PairPage.Values[1]) + '" > "' + OutFile + '" 2>&1"', '', SW_HIDE, ewWaitUntilTerminated, Code);
    if Code <> 0 then
      SuppressibleMsgBox('Pairing did not work. Check the address and get a new code on the server''s Setup page, then run this setup again.', mbError, MB_OK, IDOK);
  end;
  // started here, after any pairing, so it reads the new pairing (PrepareToInstall stopped the old one)
  if CurStep = ssPostInstall then begin
#ifdef Rust
    // the TypeScript app's PowerShell host: the Rust app makes the Windows calls itself. Only now, when the new exe is
    // in place: a run that fails before leaves the old app whole
    DeleteFile(ExpandConstant('{app}\host.ps1'));
#endif
    if not SupervisorKept then
      FileCopy(ExpandConstant('{app}\w1giv-station.exe'), ExpandConstant('{app}\w1giv-watch.exe'), False);
    // an update is on trial until it has run for two minutes; a person's own install forgets what failed before
    if IsUpdate() and FileExists(ExpandConstant('{app}\previous\w1giv-station.exe')) then
      SaveStringToFile(HomeDir() + '\on-trial', '{#Version}', False)
    else begin
      DeleteFile(HomeDir() + '\on-trial');
      DeleteFile(HomeDir() + '\failed-version');
    end;
    StartApp();
  end;
end;
