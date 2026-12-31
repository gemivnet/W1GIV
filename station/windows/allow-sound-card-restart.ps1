# Lets the W1GIV Station app restart the radio's USB sound card by itself when it stops sending receive audio
# (it can stay listed as working while it sends nothing; then WSJT-X decodes nothing until the radio is turned off and on).
#
# Run once in an administrator PowerShell, with the radio on:
#   powershell -ExecutionPolicy Bypass -File allow-sound-card-restart.ps1
# Several such sound cards: it lists them; choose one with -InstanceId 'USB\VID_08BB&PID_2901\...'.
# The radio moved to another USB port: run it again. Undo: the same with -Remove.
#
# It registers the task \W1GIV\Restart radio sound card, run with administrator rights for the user who runs the
# station app, which can only start it. The task runs pnputil.exe from System32 to restart that one USB device (the
# parent of the radio's sound card, USB vendor 08BB by default: the Texas Instruments codec in Icom and many other
# radios). Nothing in it comes from the app, the user's files or the user's environment, and only an administrator
# can change it (its security descriptor gives the user read and run).
param([switch]$Remove, [string]$User = $env:USERNAME, [ValidatePattern('^[0-9A-Fa-f]{4}$')][string]$Vid = '08BB',
  [string]$InstanceId = '')
$ErrorActionPreference = 'Stop'
$path = '\W1GIV\'; $name = 'Restart radio sound card'
$admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $admin) { Write-Error 'Run this from an administrator PowerShell.'; exit 1 }
if ($Remove) {
  Unregister-ScheduledTask -TaskPath $path -TaskName $name -Confirm:$false -ErrorAction SilentlyContinue
  "Removed $path$name"; exit 0
}
# a USB device instance: no quote, space or anything else that could leave the argument
$shape = '^USB\\VID_[0-9A-Fa-f]{4}&PID_[0-9A-Fa-f]{4}\\[A-Za-z0-9&_.]{1,64}$'
if (-not $InstanceId) {
  $cards = @(Get-PnpDevice -PresentOnly -Class MEDIA -ErrorAction SilentlyContinue |
    Where-Object { $_.InstanceId -match "^USB\\VID_$Vid&PID_[0-9A-Fa-f]{4}&MI_" })
  $parents = @($cards | ForEach-Object { (Get-PnpDeviceProperty -InstanceId $_.InstanceId -KeyName DEVPKEY_Device_Parent).Data } |
    Where-Object { $_ -match $shape } | Sort-Object -Unique)
  if ($parents.Count -eq 0) { Write-Error "No sound card of USB vendor $Vid is connected: turn the radio on, or give -Vid."; exit 3 }
  if ($parents.Count -gt 1) {
    "Several sound cards of USB vendor ${Vid}: run this again with -InstanceId and one of these:"
    foreach ($p in $parents) { "  $p  ($((Get-PnpDevice -InstanceId $p).FriendlyName))" }
    exit 2
  }
  $InstanceId = $parents[0]
}
if ($InstanceId -notmatch $shape) { Write-Error "Not a USB device instance: $InstanceId"; exit 1 }
$sid = (New-Object Security.Principal.NTAccount($User)).Translate([Security.Principal.SecurityIdentifier]).Value
$pnputil = Join-Path ([Environment]::GetFolderPath('System')) 'pnputil.exe'
if (-not (Test-Path -LiteralPath $pnputil)) { Write-Error "pnputil.exe is not in $pnputil"; exit 1 }

$action = New-ScheduledTaskAction -Execute $pnputil -Argument "/restart-device `"$InstanceId`""
$principal = New-ScheduledTaskPrincipal -UserId $User -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 1) -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskPath $path -TaskName $name -Action $action -Principal $principal -Settings $settings -Description "W1GIV Station: restart the radio's USB sound card ($InstanceId) when it stops sending receive audio. Started only by the station app." -Force | Out-Null
# owned by Administrators; full control for SYSTEM and elevated administrators, read and run for the user (whose
# unelevated token has the Administrators group for deny only, so the app cannot change the task). 0x10: Task
# Scheduler adds no entry of its own for the task's user.
$svc = New-Object -ComObject Schedule.Service; $svc.Connect()
$reg = $svc.GetFolder($path.TrimEnd('\')).GetTask($name)
$reg.SetSecurityDescriptor("O:BAG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;GRGX;;;$sid)", 0x10)
"Security: $($reg.GetSecurityDescriptor(0xF))"
"Registered $path$name for ${User}: restarts $InstanceId"
