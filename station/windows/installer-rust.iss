; W1GIV Station, Rust preview (Inno Setup 6). Built by CI beside the released installer and never published with a release:
;   iscc /DVersion=1.2.3 /DSourceDir=..\..\rust\target\release station\windows\installer-rust.iss
;
; It cannot clash with the live W1GIV Station: another AppId, another folder, another data folder (pairing.json), and
; nothing starts by itself (no Startup shortcut, no start after install). Updates are off (W1GIV_STATION_NO_UPDATE), so
; it never replaces itself with a release. The Rust app needs no host.ps1: the Windows calls are native.
;
; Silent install with pairing: W1GIV-Station-Rust-Preview-Setup-X.Y.Z.exe /VERYSILENT /SERVER=http://host:8080 /CODE=ABCD-EFGH
; Run it from the Start menu entry "W1GIV Station (Rust preview)", with the live station app stopped (two station apps
; must never control the same radio).

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\..\rust\target\release"
#endif

[Setup]
AppId={{6C1F0B52-8E47-4C0D-B1D5-3A9E7D2F4B18}
AppName=W1GIV Station (Rust preview)
AppVersion={#Version}
AppVerName=W1GIV Station (Rust preview) {#Version}
AppPublisher=W1GIV project
AppPublisherURL=https://github.com/gemivnet/W1GIV
AppSupportURL=https://github.com/gemivnet/W1GIV/issues
VersionInfoVersion={#Version}
DefaultDirName={userpf}\W1GIV Station Rust preview
DisableDirPage=yes
DefaultGroupName=W1GIV Station (Rust preview)
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
LicenseFile=before-you-install.txt
OutputDir=..\dist
OutputBaseFilename=W1GIV-Station-Rust-Preview-Setup-{#Version}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName=W1GIV Station (Rust preview)
UninstallDisplayIcon={app}\w1giv-station.exe
CloseApplications=no

[Files]
Source: "{#SourceDir}\w1giv-station.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}\licenses"; DestName: "LICENSE.txt"
Source: "..\..\LICENSE-EXCEPTION.txt"; DestDir: "{app}\licenses"
Source: "before-you-install.txt"; DestDir: "{app}"

[Icons]
Name: "{userprograms}\W1GIV Station (Rust preview)"; Filename: "{sys}\cmd.exe"; Parameters: "/C ""set ""W1GIV_STATION_HOME={commonappdata}\W1GIV Station Rust preview"" && set W1GIV_STATION_NO_UPDATE=1 && ""{app}\w1giv-station.exe"" run"""; WorkingDir: "{app}"; Comment: "Runs the Rust preview of the station app (stop the live one first)"

[UninstallRun]
Filename: "{sys}\WindowsPowerShell\v1.0\powershell.exe"; Parameters: "-NoProfile -NonInteractive -Command ""Get-Process w1giv-station -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -eq '{app}\w1giv-station.exe' }} | Stop-Process -Force"""; Flags: runhidden; RunOnceId: "StopStationRust"

[UninstallDelete]
Type: filesandordirs; Name: "{commonappdata}\W1GIV Station Rust preview"

[Code]
var
  PairPage: TInputQueryWizardPage;

function HomeDir(): String;
begin
  Result := ExpandConstant('{commonappdata}\W1GIV Station Rust preview');
end;

procedure InitializeWizard();
begin
  PairPage := CreateInputQueryPage(wpLicense, 'Pair with your W1GIV server',
    'Open the server''s Setup page (Station computer) to get a pairing code.',
    'Leave both empty to pair later with "w1giv-station pair". This preview keeps its own pairing, apart from the live station app.');
  PairPage.Add('Server address (for example http://192.0.2.10:8080):', False);
  PairPage.Add('Pairing code:', False);
  PairPage.Values[0] := ExpandConstant('{param:SERVER|}');
  PairPage.Values[1] := ExpandConstant('{param:CODE|}');
end;

// only this folder's copy is stopped: the live station app has the same file name
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    ExpandConstant('-NoProfile -NonInteractive -Command "Get-Process w1giv-station -ErrorAction SilentlyContinue | Where-Object {{ $_.Path -eq ''{app}\w1giv-station.exe'' }} | Stop-Process -Force"'),
    '', SW_HIDE, ewWaitUntilTerminated, Code);
  Result := '';
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Code: Integer;
begin
  if CurStep = ssPostInstall then begin
    ForceDirectories(HomeDir());
    // the pairing token: only this user, SYSTEM and Administrators (inheritance dropped only if the grant worked)
    if Exec(ExpandConstant('{sys}\icacls.exe'), '"' + HomeDir() + '" /grant:r "' + ExpandConstant('{username}') +
         ':(OI)(CI)F" /grant:r *S-1-5-18:(OI)(CI)F /grant:r *S-1-5-32-544:(OI)(CI)F', '', SW_HIDE, ewWaitUntilTerminated, Code)
       and (Code = 0) then
      Exec(ExpandConstant('{sys}\icacls.exe'), '"' + HomeDir() + '" /inheritance:r', '', SW_HIDE, ewWaitUntilTerminated, Code);
    if (Trim(PairPage.Values[0]) <> '') and (Trim(PairPage.Values[1]) <> '') then begin
      if not Exec(ExpandConstant('{cmd}'), '/C ""set "W1GIV_STATION_HOME=' + HomeDir() + '" && "' + ExpandConstant('{app}\w1giv-station.exe') +
        '" pair --server "' + Trim(PairPage.Values[0]) + '" --code "' + Trim(PairPage.Values[1]) + '"""', '', SW_HIDE, ewWaitUntilTerminated, Code) or (Code <> 0) then
        SuppressibleMsgBox('Pairing did not work. Check the address and get a new code on the server''s Setup page, then pair again.', mbError, MB_OK, IDOK);
    end;
  end;
end;
