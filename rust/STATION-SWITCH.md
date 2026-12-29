# Moving a station computer to the Rust station app, and back

For the operator. A release holds both station apps. Nothing moves a computer by itself: an installed TypeScript app
updates only to TypeScript releases (`W1GIV-Station-Setup-X.Y.Z.exe`, image `w1giv-station:X.Y.Z`), a Rust one only to
Rust releases (`W1GIV-Station-Rust-Setup-X.Y.Z.exe`, image `w1giv-station:X.Y.Z-rust`). Both use the same pairing, the
same settings on the server and the same WSJT-X settings file, so there is nothing to set up again.

**The Rust app has never run a real radio.** Move only with the operator at the station, and see "Afterwards".

## Before

- The server's Station computer page shows the computer online. Write down its app version.
- The station is idle: nothing transmitting, Enable Tx off, nothing sent for 30 minutes. The installers check this
  themselves and change nothing otherwise. They also change nothing when the server cannot be asked.
- If a "W1GIV Station (Rust preview)" from a CI build is installed, uninstall it first.
- Windows: copy `%ProgramData%\W1GIV Station\pairing.json` and `%LOCALAPPDATA%\WSJT-X\WSJT-X.ini` somewhere safe.
  Linux: copy `/var/lib/w1giv-station/pairing.json` and `/opt/w1giv-station/.env`.

## Windows, at the computer

1. Download the Rust installer, `SHA256SUMS` from the same release, and compare:
   `Get-FileHash .\W1GIV-Station-Rust-Setup-X.Y.Z.exe` gives the hash on that file's line.
2. Run it, and leave the server address and pairing code empty.
3. It says the station is busy or cannot be checked: nothing was changed. Wait, or stop the app and run it again
   (`Stop-Process -Name w1giv-watch,w1giv-station -ErrorAction SilentlyContinue`; do this only when nothing is
   transmitting). `w1giv-watch` starts the app again if only the app is ended.

A run that fails after it has stopped the app starts the installed one again, with the old files.

Back: the same with `W1GIV-Station-Setup-X.Y.Z.exe` of any release that has these two installers. (An older TypeScript
installer also installs over the Rust app, but does not check that the station is idle. It does not know
`w1giv-watch` either: end both first, with the command above.)

## Windows, over SSH

The app has to start in the desktop session: it presses buttons in WSJT-X, which a process started by SSH cannot do. So
the installer is run by a one-time scheduled task in that session. Sign in over SSH as the same user that is logged on
at the computer (the app is installed per user). OpenSSH opens `cmd.exe`: type `powershell` first. Then paste the whole
block at once, so nothing goes on after a step that failed:

```powershell
& {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'   # the progress bar slows a download over SSH to a crawl
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
  $server = 'http://192.0.2.10:8080'          # your W1GIV server
  $v = (Invoke-RestMethod "$server/api/version").version
  $name = "W1GIV-Station-Rust-Setup-$v.exe"   # back: "W1GIV-Station-Setup-$v.exe"
  $exe = "$env:USERPROFILE\Downloads\$name"
  $base = "https://github.com/gemivnet/W1GIV/releases/download/v$v"
  Invoke-WebRequest "$base/$name" -OutFile $exe -UseBasicParsing
  Invoke-WebRequest "$base/SHA256SUMS" -OutFile "$env:TEMP\SHA256SUMS" -UseBasicParsing
  $line = Select-String "$env:TEMP\SHA256SUMS" -Pattern ([regex]::Escape($name) + '$')
  if (-not $line -or (Get-FileHash $exe).Hash -ne ($line.Line -split '\s+')[0]) { throw 'the download does not match SHA256SUMS' }

  $log = "$env:TEMP\w1giv-switch.log"
  $action = New-ScheduledTaskAction -Execute $exe -Argument "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$log`""
  $who = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive
  $set = New-ScheduledTaskSettingsSet -Priority 4 -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
  # going back to an installer that does not know the supervisor: end it first (only with nothing transmitting)
  # Stop-Process -Name w1giv-watch,w1giv-station -ErrorAction SilentlyContinue

  Register-ScheduledTask -TaskName 'W1GIV switch' -Action $action -Principal $who -Settings $set -Force | Out-Null
  try {
    Start-ScheduledTask -TaskName 'W1GIV switch'
    do { Start-Sleep 5 } while ((Get-ScheduledTask -TaskName 'W1GIV switch').State -ne 'Ready')
    "result (0: installed): $((Get-ScheduledTaskInfo -TaskName 'W1GIV switch').LastTaskResult)"
  } finally {
    Unregister-ScheduledTask -TaskName 'W1GIV switch' -Confirm:$false
  }
  Get-Process w1giv-station | Format-Table Id, SessionId, Path   # one line, SessionId not 0
}
```

Run in session 0 (straight from the SSH prompt, or by a task for a user who is not logged on), the installer changes
nothing and says so in its log.

A result other than 0 means the install did not finish; the end of `%TEMP%\w1giv-switch.log` says why. The
task only runs while that user is logged on at the computer. These commands have not been run on a real station
computer.

## Linux

```sh
curl -fsSLO https://github.com/gemivnet/W1GIV/releases/download/vX.Y.Z/install-station.sh
sudo sh install-station.sh --server http://192.0.2.10:8080 --version X.Y.Z --app rust
```

X.Y.Z is the server's own version (`curl http://192.0.2.10:8080/api/version`).

Use the `--server` address it has now (`grep W1GIV_SERVER /opt/w1giv-station/.env`). Without `--code` the pairing stays.
Back: the same with `--app typescript`. The script changes nothing when the station is not idle, when the server cannot
be asked, or when the image cannot be pulled. To move a station whose server is gone, stop it first
(`cd /opt/w1giv-station && sudo docker compose stop`).

## Afterwards

- Station computer page: online, the new version, no problems listed, and the jobs as they were before.
- Windows: installed apps shows "W1GIV Station (Rust)" (back: "W1GIV Station"). `Get-Process w1giv-station` shows one
  process, and Startup holds one "W1GIV Station" shortcut.
- Linux: `grep IMAGE_SUFFIX /opt/w1giv-station/.env` says `-rust` (back: empty), and
  `sudo docker compose -f /opt/w1giv-station/compose.yaml ps` shows the container up, not restarting.
- The log (`station.log` in the folder above) starts again with the new version and shows no repeating error.
- Switch the radio off and on: WSJT-X closes and starts again, and decodes.
- With the operator at the radio, on a dummy load or an antenna they may transmit on: Enable Tx from the Digital page,
  Halt, the Tx frequency, the transmit level (ALC), then an SSTV picture and Stop. On the first move, also pull the
  server's network for 90 seconds while WSJT-X has Enable Tx on: Halt Tx must be pressed.
