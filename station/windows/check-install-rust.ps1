# CI: moving a station computer from the TypeScript station app to the Rust one and back, with both release installers,
# silently. Checks what each leaves installed, that pairing and WSJT-X's settings stay, that exactly one app runs and
# one starts at logon, that neither installer replaces a running app unless the server says the station is idle, that
# a run that cannot replace the program leaves the old app whole and running, and that the uninstall removes it all. No radio: a stand-in server (fake-server.mjs) pairs the app and refuses its hello.
param([Parameter(Mandatory)] [string] $Installer, [Parameter(Mandatory)] [string] $TsInstaller)
$ErrorActionPreference = 'Stop'
$app = Join-Path $env:LOCALAPPDATA 'Programs\W1GIV Station'
$exe = Join-Path $app 'w1giv-station.exe'
$startup = [Environment]::GetFolderPath('Startup')
$homeDir = Join-Path $env:ProgramData 'W1GIV Station'
$pairing = Join-Path $homeDir 'pairing.json'
$port = 18765
$state = Join-Path $env:TEMP 'w1giv-idle.txt'
$ini = Join-Path $env:LOCALAPPDATA 'WSJT-X\WSJT-X.ini'
if (Test-Path $exe) { throw 'a station app is installed here already: this test installs and uninstalls, run it on a throwaway computer' }

function Set-Idle([string] $v) { Set-Content -Path $state -Value $v }
function Get-Apps { @(Get-Process w1giv-station -ErrorAction SilentlyContinue) }
function Wait-For([string] $what, [scriptblock] $done) {
  foreach ($i in 1..120) { if (& $done) { return }; Start-Sleep -Milliseconds 500 }
  Get-Process w1giv* | Format-Table Id, Name, Path, StartTime | Out-String | Write-Host
  $l = Join-Path $homeDir 'station.log'
  if (Test-Path $l) { Get-Content $l -Tail 30 | Write-Host }
  if ($script:lastLog) { Get-Content $script:lastLog -Tail 40 | Write-Host }
  throw "never: $what"
}
# not -Wait: that would also wait for the station app the installer starts, which runs on
# (/ALLOWSESSION0: the runner may be session 0, which the installers otherwise refuse)
function Invoke-Setup([string] $file, [string] $log, [string[]] $more = @(), [string[]] $session = @('/ALLOWSESSION0=1')) {
  $script:lastLog = $log
  $p = Start-Process $file -ArgumentList (@('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=$log") + $session + $more) -PassThru
  $null = $p.Handle
  if (-not $p.WaitForExit(600000)) { throw "$file did not end" }
  $p.ExitCode
}
function Assert-Installed([string] $file, [string] $log, [bool] $rust, [string[]] $more = @()) {
  $code = Invoke-Setup $file $log $more
  if ($code) { Get-Content $log -Tail 40; throw "install exit $code" }
  foreach ($f in 'w1giv-station.exe', 'licenses\LICENSE.txt', 'licenses\LICENSE-EXCEPTION.txt', 'licenses\THIRD_PARTY_NOTICES.txt', 'unins000.exe') {
    if (-not (Test-Path (Join-Path $app $f))) { throw "missing after install: $f" }
  }
  if ((Test-Path (Join-Path $app 'host.ps1')) -eq $rust) { throw "host.ps1 is $(if ($rust) { 'left behind' } else { 'missing' })" }
  $links = @(Get-ChildItem $startup -Filter 'W1GIV*')
  if ($links.Count -ne 1) { throw "$($links.Count) Startup shortcuts, not one" }
  $names = @(Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object { $_.DisplayName -like 'W1GIV Station*' })
  if ($names.Count -ne 1 -or ($names[0].DisplayName -like '*(Rust)*') -ne $rust) { throw "installed apps listed: $($names.DisplayName -join ', ')" }
  Wait-For 'one station app running from the install folder' { $a = Get-Apps; $a.Count -eq 1 -and $a[0].Path -eq $exe }
  $who = (Get-Acl $homeDir).Access | ForEach-Object { "$($_.IdentityReference)" }
  if ($who -match '\\Users$|Everyone|Authenticated Users') { throw "the station folder is open to other users: $($who -join ', ')" }
  if (-not ($who -match [regex]::Escape($env:USERNAME))) { throw "the installing user has no access to the station folder: $($who -join ', ')" }
  # a crashed app is started again
  $first = (Get-Apps)[0].Id
  Stop-Process -Id $first -Force
  Wait-For 'the crashed station app started again' { $a = Get-Apps; $a.Count -eq 1 -and $a[0].Id -ne $first -and $a[0].Path -eq $exe }
  & $exe self-test
  if ($LASTEXITCODE) { throw "self-test exit $LASTEXITCODE" }
}
function Assert-Refused([string] $file, [string] $log, [string[]] $more = @()) {
  $before = (Get-FileHash $exe).Hash
  $was = (Get-Apps)[0].Id
  $code = Invoke-Setup $file $log $more
  if (-not $code) { throw "$file replaced a station it had to leave alone" }
  if ((Get-FileHash $exe).Hash -ne $before) { throw 'the refused install changed the program' }
  $a = Get-Apps
  if ($a.Count -ne 1 -or $a[0].Id -ne $was) { throw 'the refused install stopped the running app' }
}
# a run that cannot replace a file fails, leaves the installed app as it was and starts it again
function Assert-Undone([string] $file, [string] $log, [string] $holding = 'w1giv-station.exe') {
  $list = { @(Get-ChildItem $app -Recurse -File | Where-Object { $_.Name -notlike 'unins*' } | Sort-Object FullName | ForEach-Object { "$($_.FullName) $((Get-FileHash $_.FullName).Hash)" }) -join "`n" }
  $path = Join-Path $app $holding
  $made = -not (Test-Path $path)
  if ($made) { Set-Content -Path $path -Value '# held by the test' }
  $before = & $list
  $was = (Get-Apps)[0].Id
  $held = [IO.File]::Open($path, 'Open', 'Read', 'Read')   # reading and running stay possible, replacing does not
  try {
    $code = Invoke-Setup $file $log
    if (-not $code) { throw "$file says it installed over $holding, which was held open" }
    Wait-For 'the installed app running again' { $a = Get-Apps; $a.Count -eq 1 -and $a[0].Id -ne $was -and $a[0].Path -eq $exe }
  } finally { $held.Close() }
  if ((& $list) -ne $before) { Get-Content $log -Tail 40; throw 'the failed install left a mix of old and new files' }
  if ($made) { Remove-Item $path }
}
function Assert-Kept {
  if ((Get-FileHash $pairing).Hash -ne $script:paired) { throw 'the pairing changed' }
  if ((Get-Content $ini -Raw) -ne $script:iniText) { throw "WSJT-X's settings changed" }
}

New-Item -ItemType Directory -Force (Split-Path $ini) | Out-Null
Set-Content -Path $ini -Value "[Configuration]`r`nMyCall=N0CALL`r`nMyGrid=DM79wa"
$script:iniText = Get-Content $ini -Raw
Set-Idle 'true'
$server = Start-Process node -ArgumentList "`"$PSScriptRoot\fake-server.mjs`" $port `"$state`"" -PassThru -WindowStyle Hidden
try {
  # the TypeScript app, installed and paired, running
  Assert-Installed $TsInstaller 'install-ts.log' $false @("/SERVER=http://127.0.0.1:$port", '/CODE=ABCD-EFGH')
  $script:paired = (Get-FileHash $pairing).Hash

  # over to Rust: not while busy, not while the answer cannot be read
  Set-Idle 'false'; Assert-Refused $Installer 'rust-busy.log'
  Set-Idle 'garbage'; Assert-Refused $Installer 'rust-unreadable.log'
  Set-Idle 'true'; Assert-Undone $Installer 'rust-held.log'
  Assert-Installed $Installer 'install-rust.log' $true
  Assert-Kept

  # and back, under the same rule; /UPDATE is what an app's self-update passes
  Set-Idle 'false'; Assert-Refused $TsInstaller 'ts-busy.log'
  Set-Idle 'true'; Assert-Undone $TsInstaller 'back-held-exe.log'
  Assert-Undone $TsInstaller 'back-held-host.log' 'host.ps1'
  # without the flag, session 0 is refused before anything is stopped
  if ((Get-Process -Id $PID).SessionId -eq 0) {
    $was = (Get-Apps)[0].Id
    if (-not (Invoke-Setup $TsInstaller 'session0.log' @() @())) { throw 'installed from session 0' }
    if ((Get-Apps)[0].Id -ne $was) { throw 'the refused install stopped the running app' }
  }
  # an update to the version that was put back here before is refused, once and for all; another version's note is not in the way
  $failed = Join-Path $homeDir 'failed-version'
  $version = [regex]::Match($TsInstaller, 'Setup-(.+)\.exe$').Groups[1].Value
  Set-Content -Path $failed -Value $version
  Set-Idle 'true'; Assert-Refused $TsInstaller 'failed-before.log' @('/UPDATE')
  if (-not (Select-String -Path 'failed-before.log' -Pattern 'did not stay up on this computer before' -Quiet)) { throw 'refused for another reason' }
  Set-Content -Path $failed -Value '0.0.1'
  Set-Idle 'true'; Assert-Installed $TsInstaller 'back-ts.log' $false @('/UPDATE')
  Assert-Kept

  # over to Rust once more, then the server is gone: nothing is replaced
  Assert-Installed $Installer 'again-rust.log' $true @('/UPDATE')
  Stop-Process -Id $server.Id -Force
  $server.WaitForExit()
  Assert-Refused $TsInstaller 'no-server.log'
  Assert-Refused $Installer 'no-server-rust.log'
  Assert-Kept

  $code = Invoke-Setup (Join-Path $app 'unins000.exe') 'uninstall.log'
  if ($code) { throw "uninstall exit $code" }
  Wait-For 'the program is gone' { -not (Test-Path $exe) }
  if (Get-ChildItem $startup -Filter 'W1GIV*') { throw 'Startup shortcut still there after uninstall' }
  if (Get-Apps) { throw 'the station app is still running after uninstall' }
  if (Get-Process w1giv-watch -ErrorAction SilentlyContinue) { throw 'the supervisor is still running after uninstall' }
} finally {
  if (-not $server.HasExited) { Stop-Process -Id $server.Id -Force }
}
'moving to the Rust station app and back: ok'
