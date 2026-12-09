# Restart WSJT-X (the "w1giv wsjtx restart" task, run by the tx-audio helper when the rig comes back). Asks the main
# window to close (WSJT-X saves its settings), and kills it after 20 s if a modal rig-error dialog keeps it open.
$p = Get-Process wsjtx -ErrorAction SilentlyContinue
if ($p) {
  foreach ($x in $p) { [void]$x.CloseMainWindow() }
  foreach ($x in $p) { [void]$x.WaitForExit(20000) }
  Get-Process wsjtx -ErrorAction SilentlyContinue | Stop-Process -Force
  Start-Sleep 2
}
Start-ScheduledTask 'w1giv wsjtx'
"restarted $(Get-Date -Format s)" | Set-Content (Join-Path $PSScriptRoot 'w1giv-restart.txt')
