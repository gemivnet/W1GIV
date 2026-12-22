# CI: installs the Rust preview silently, checks what it installed and that it did NOT register itself anywhere the
# live station app uses, runs its self-test, then uninstalls silently and checks it is all gone. No radio, no server.
param([Parameter(Mandatory)] [string] $Installer)
$ErrorActionPreference = 'Stop'
$app = Join-Path $env:LOCALAPPDATA 'Programs\W1GIV Station Rust preview'
$live = Join-Path $env:LOCALAPPDATA 'Programs\W1GIV Station'
$startup = [Environment]::GetFolderPath('Startup')

$p = Start-Process $Installer -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/LOG=install-rust.log' -Wait -PassThru
if ($p.ExitCode) { Get-Content install-rust.log -Tail 40; throw "install exit $($p.ExitCode)" }
foreach ($f in 'w1giv-station.exe', 'licenses\LICENSE.txt', 'licenses\LICENSE-EXCEPTION.txt', 'unins000.exe') {
  if (-not (Test-Path (Join-Path $app $f))) { throw "missing after install: $f" }
}
if (Test-Path $live) { throw 'the preview touched the live install folder' }
if (Get-ChildItem $startup -Filter 'W1GIV*' -ErrorAction SilentlyContinue) { throw 'the preview registered itself at startup' }
if (Test-Path (Join-Path $app 'host.ps1')) { throw 'host.ps1 is not needed by the Rust app' }
$exe = Join-Path $app 'w1giv-station.exe'
& $exe version
$env:W1GIV_STATION_HOME = Join-Path $env:ProgramData 'W1GIV Station Rust preview'
& $exe self-test
if ($LASTEXITCODE) { throw "self-test exit $LASTEXITCODE" }

$p = Start-Process (Join-Path $app 'unins000.exe') -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
if ($p.ExitCode) { throw "uninstall exit $($p.ExitCode)" }
Start-Sleep 3
if (Test-Path $exe) { throw 'w1giv-station.exe still there after uninstall' }
'rust preview: install, self-test and uninstall ok'
