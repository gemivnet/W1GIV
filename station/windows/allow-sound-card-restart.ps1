# Lets the W1GIV Station app restart the radio's USB sound card by itself when it stops sending receive audio
# (it can stay listed as working while it sends nothing; then WSJT-X decodes nothing until the radio is turned off and on).
#
# Run once in an administrator PowerShell:  powershell -ExecutionPolicy Bypass -File allow-sound-card-restart.ps1
# Undo:                                     powershell -ExecutionPolicy Bypass -File allow-sound-card-restart.ps1 -Remove
#
# It registers the task \W1GIV\Restart radio sound card, run as administrator for the user who runs the station app.
# The app can only start it; what it does is fixed here: restart the USB device that holds each sound card made with a
# chip of the vendor below (USB vendor 08BB, Texas Instruments: the codec in Icom and many other radios). It takes no
# input from the app. Windows needs administrator rights for a device restart, and the app runs without them.
param([switch]$Remove, [string]$User = $env:USERNAME, [ValidatePattern('^[0-9A-Fa-f]{4}$')][string]$Vid = '08BB')
$ErrorActionPreference = 'Stop'
$path = '\W1GIV\'; $name = 'Restart radio sound card'
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { Write-Error 'Run this from an administrator PowerShell.'; exit 1 }
if ($Remove) {
  Unregister-ScheduledTask -TaskPath $path -TaskName $name -Confirm:$false -ErrorAction SilentlyContinue
  "Removed $path$name"; exit 0
}
# exit codes: 0 restarted, 3 no such sound card, 4 none could be restarted
$body = @"
`$cards = Get-PnpDevice -PresentOnly -Class MEDIA -ErrorAction SilentlyContinue | Where-Object { `$_.InstanceId -match '^USB\\VID_$Vid&PID_[0-9A-F]{4}&MI_' }
if (-not `$cards) { exit 3 }
`$done = 0
foreach (`$c in `$cards) {
  `$parent = (Get-PnpDeviceProperty -InstanceId `$c.InstanceId -KeyName DEVPKEY_Device_Parent).Data
  if (`$parent -notmatch '^USB\\VID_$Vid&PID_[0-9A-F]{4}\\') { continue }
  & pnputil.exe /restart-device "`$parent" | Out-Null
  if (`$LASTEXITCODE -eq 0) { `$done++ }
}
if (`$done -eq 0) { exit 4 }
exit 0
"@
$enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($body))
$action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -Argument "-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -EncodedCommand $enc"
$principal = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 2) -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskPath $path -TaskName $name -Action $action -Principal $principal -Settings $settings -Description 'W1GIV Station: restart the radio''s USB sound card when it stops sending receive audio. Started only by the station app.' -Force | Out-Null
"Registered $path$name for $User (sound cards of USB vendor $Vid)"
