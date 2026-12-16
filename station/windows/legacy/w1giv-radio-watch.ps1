# w1giv radio watch, for the Windows computer running WSJT-X. The radio's USB (its CAT serial port and its "USB Audio
# CODEC") comes and goes with the radio's power. This starts the station when the radio appears and stops it when the
# radio goes away:
#   radio connected:    rigctld, WSJT-X, the TX audio helper, the noise audio helper (each skipped if already running)
#   radio disconnected: the two helpers, WSJT-X (asked to close so it saves its settings, killed after 20 s), rigctld
# A change counts after two polls in a row (10 s), so USB settling does not flap it. Each start and stop is logged to
# w1giv-rigctld-exits.log. Run it at logon as a scheduled task under "conhost.exe --headless" (no window to close).
#   conhost.exe --headless powershell -NoProfile -ExecutionPolicy Bypass -File w1giv-radio-watch.ps1 [-Port COM6]
param([string]$Port = 'COM6', [string]$Codec = 'USB Audio CODEC', [int]$PollSec = 5,
  [string]$RigTask = 'w1giv rigctld', [string]$WsjtxTask = 'w1giv wsjtx',
  [string[]]$HelperTasks = @('w1giv tx audio', 'w1giv noise audio'),
  [string[]]$HelperScripts = @('w1giv-tx-audio.ps1', 'w1giv-noise-audio.ps1'))  # same order as HelperTasks
$ProgressPreference = 'SilentlyContinue'

function Write-RigLog([string]$m) { "$(Get-Date -Format s) $m" | Add-Content (Join-Path $PSScriptRoot 'w1giv-rigctld-exits.log') }

function Test-Radio {
  if ([IO.Ports.SerialPort]::GetPortNames() -notcontains $Port) { return $false }
  return [bool](Get-PnpDevice -PresentOnly -Class MEDIA -ErrorAction SilentlyContinue | ? { $_.FriendlyName -like "*$Codec*" -and $_.Status -eq 'OK' })
}

function Start-Station {
  if (-not (Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue)) {
    Stop-ScheduledTask -TaskName $RigTask -ErrorAction SilentlyContinue; Start-Sleep 1
    Start-ScheduledTask -TaskName $RigTask; Start-Sleep 3
  }
  if (-not (Get-Process wsjtx -ErrorAction SilentlyContinue)) { Start-ScheduledTask -TaskName $WsjtxTask }
  # by process, not task state: under conhost --headless a stopped task can leave its powershell running
  $running = @(Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | % CommandLine)
  for ($i = 0; $i -lt $HelperTasks.Count; $i++) {
    $s = $HelperScripts[$i]
    if (-not ($running | ? { $_ -like "*$s*" })) { Start-ScheduledTask -TaskName $HelperTasks[$i] }
  }
}

function Stop-Station {
  # the helpers first: the TX audio helper would otherwise start rigctld again
  foreach ($t in $HelperTasks) { Stop-ScheduledTask -TaskName $t -ErrorAction SilentlyContinue }
  Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | ? { $c = $_.CommandLine; [bool]($HelperScripts | ? { $c -like "*$_*" }) } |
    % { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  $p = Get-Process wsjtx -ErrorAction SilentlyContinue
  foreach ($x in $p) { [void]$x.CloseMainWindow() }
  foreach ($x in $p) { [void]$x.WaitForExit(20000) }
  Get-Process wsjtx -ErrorAction SilentlyContinue | Stop-Process -Force
  Stop-ScheduledTask -TaskName $RigTask -ErrorAction SilentlyContinue
  Get-CimInstance Win32_Process -Filter "Name='cmd.exe'" | ? CommandLine -like '*rigctld*' | % { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  Get-Process rigctld-wsjtx -ErrorAction SilentlyContinue | Stop-Process -Force
}

$state = $null; $seen = $null; $count = 0
while ($true) {
  try {
    $now = Test-Radio
    if ($now -eq $seen) { $count++ } else { $seen = $now; $count = 1 }
    if ($count -ge 2 -and $now -ne $state) {
      if ($now) { Write-RigLog "radio connected ($Port): starting rigctld, WSJT-X and the helpers"; Start-Station }
      else { Write-RigLog "radio disconnected ($Port gone): stopping the helpers, WSJT-X and rigctld"; Stop-Station }
      $state = $now
    }
  } catch { Write-RigLog "radio watch: $($_.Exception.Message)" }
  Start-Sleep -Seconds $PollSec
}
