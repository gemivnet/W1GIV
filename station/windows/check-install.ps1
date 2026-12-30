# CI: installs the station silently, checks what it installed and that the app runs, then uninstalls silently and
# checks it is all gone. No radio, no server: the app is not paired, so its run exits at once.
param([Parameter(Mandatory)] [string] $Installer)
$ErrorActionPreference = 'Stop'
$app = Join-Path $env:LOCALAPPDATA 'Programs\W1GIV Station'
$startup = Join-Path ([Environment]::GetFolderPath('Startup')) 'W1GIV Station.lnk'

# (the runner may be session 0, which the installer otherwise refuses)
# (not -Wait: that also waits for the supervisor the installer starts, which tries an unpaired app for 23 minutes)
$p = Start-Process $Installer -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/ALLOWSESSION0=1', '/LOG=install.log' -PassThru
$null = $p.Handle
if (-not $p.WaitForExit(600000)) { throw 'the installer did not end' }
if ($p.ExitCode) { Get-Content install.log -Tail 40; throw "install exit $($p.ExitCode)" }
foreach ($f in 'w1giv-station.exe', 'host.ps1', 'licenses\LICENSE.txt', 'licenses\LICENSE-EXCEPTION.txt', 'licenses\THIRD_PARTY_NOTICES.txt', 'unins000.exe') {
  if (-not (Test-Path (Join-Path $app $f))) { throw "missing after install: $f" }
}
if (-not (Test-Path $startup)) { throw 'no Startup shortcut' }
$homeDir = Join-Path $env:ProgramData 'W1GIV Station'
$who = (Get-Acl $homeDir).Access | ForEach-Object { "$($_.IdentityReference)" }
if ($who -match '\\Users$|Everyone|Authenticated Users') { throw "the station folder is open to other users: $($who -join ', ')" }
if (-not ($who -match [regex]::Escape($env:USERNAME))) { throw "the installing user has no access to the station folder: $($who -join ', ')" }
$exe = Join-Path $app 'w1giv-station.exe'
& $exe version
& $exe self-test
if ($LASTEXITCODE) { throw "self-test exit $LASTEXITCODE" }
Start-Sleep 3   # the installer started the app; unpaired, it has ended, and its supervisor waits to try again

$p = Start-Process (Join-Path $app 'unins000.exe') -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
if ($p.ExitCode) { throw "uninstall exit $($p.ExitCode)" }
Start-Sleep 3   # the uninstaller finishes removing itself after it exits
if (Test-Path $exe) { throw 'w1giv-station.exe still there after uninstall' }
if (Test-Path $startup) { throw 'Startup shortcut still there after uninstall' }
if (Get-Process w1giv-watch, w1giv-station, w1giv-watcher* -ErrorAction SilentlyContinue) { throw 'the station app, its supervisor or its unkey watch still runs after uninstall' }
if (Test-Path (Join-Path $env:LOCALAPPDATA 'W1GIV Station Watch')) { throw 'the second folder of the unkey watch is left after uninstall' }
'install, self-test and uninstall ok'
