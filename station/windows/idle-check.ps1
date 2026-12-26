# Run by both installers before they stop a station app that is running: exit 0 when its files may be replaced, 3 when
# not. The rule is the one the app's own update keeps: the server says the station is idle (nothing transmitting, Enable
# Tx off, nothing sent in the last 30 minutes). What cannot be read counts as busy. No app running: nothing to protect.
param([Parameter(Mandatory)] [string] $HomeDir)
$ErrorActionPreference = 'Stop'
try {
  # by name, wherever it runs from: the installer's taskkill stops them all
  if (-not (Get-Process w1giv-station -ErrorAction SilentlyContinue)) { exit 0 }
  $pairing = Get-Content (Join-Path $HomeDir 'pairing.json') -Raw | ConvertFrom-Json
  $uri = $pairing.server.TrimEnd('/') + '/api/station/agents'
  $answer = Invoke-RestMethod -Uri $uri -TimeoutSec 15 -UseBasicParsing
  if ($answer.idle.idle -is [bool] -and $answer.idle.idle) { exit 0 }
} catch {
  Write-Output "the station cannot be checked: $($_.Exception.Message)"
}
exit 3
