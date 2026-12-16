# w1giv NanoVNA helper, for the Windows computer the NanoVNA plugs into. It asks the w1giv server for work (a long
# poll on /api/vna/agent), runs the shell commands it is given on the NanoVNA's USB serial port and posts the text
# back. Sweeps, calibration and analysis all happen on the server (src/features/vna); this only moves text.
#   powershell -WindowStyle Hidden -File w1giv-vna.ps1 -Server https://<w1giv host>
# Run it at logon (a scheduled task under "conhost.exe --headless", so no window can be closed). The port is opened only while there is work and closed 15 s after the last
# job, with the NanoVNA's own sweep put back, so NanoVNA-Saver or the old tool can still use it in between.
param([Parameter(Mandatory = $true)][string]$Server, [int]$IdleCloseSec = 15)

$headers = @{ 'X-W1GIV' = '1' }
$sp = $null; $buf = ''; $homeSweep = $null; $lastUse = [DateTime]::MinValue; $lastErr = $null

# The NanoVNA-H / H4 is an STM32 virtual COM port (VID 0483, PID 5740); it only shows while its screen is lit.
function Find-NanoVna {
  $d = Get-CimInstance Win32_PnPEntity -ErrorAction SilentlyContinue | Where-Object { $_.PNPDeviceID -match 'VID_0483&PID_5740' -and $_.Name -match '\((COM\d+)\)' } | Select-Object -First 1
  if ($d -and $d.Name -match '\((COM\d+)\)') { return $Matches[1] }
  return $null
}

function Read-Until([string]$term, [int]$ms) {
  $deadline = [DateTime]::Now.AddMilliseconds($ms)
  while (($i = $script:buf.IndexOf($term)) -lt 0) {
    if ([DateTime]::Now -gt $deadline) { throw "no answer within $([math]::Round($ms / 1000)) s" }
    if ($script:sp.BytesToRead -gt 0) { $script:buf += $script:sp.ReadExisting() } else { Start-Sleep -Milliseconds 5 }
  }
  $out = $script:buf.Substring(0, $i); $script:buf = $script:buf.Substring($i + $term.Length)
  return $out
}
function Clear-Input { $script:sp.DiscardInBuffer(); $script:buf = '' }
function Invoke-Vna([string]$cmd, [int]$ms) {
  Clear-Input
  $script:sp.Write("$cmd`r")
  return Read-Until 'ch>' $ms
}

function Open-Vna([string]$com) {
  $p = New-Object System.IO.Ports.SerialPort $com, 115200, 'None', 8, 'One'
  $p.Encoding = [System.Text.Encoding]::ASCII; $p.ReadTimeout = 50; $p.WriteTimeout = 3000; $p.DtrEnable = $true; $p.RtsEnable = $true
  # a 101-point scan answers with about 12 kB in one burst; .NET's default 4 kB buffer may be why a chunk came back a few
  # rows short now and then (2026-12-15, not proven): a bigger one costs nothing
  $p.ReadBufferSize = 1048576
  try { $p.Open() } catch {
    $why = if ($_.Exception.InnerException) { $_.Exception.InnerException.Message } else { $_.Exception.Message }
    throw "can't open $com ($why). Is NanoVNA-Saver or the old tool using it?"
  }
  $script:sp = $p; $script:buf = ''
  # get to a clean prompt, whatever state the shell was left in
  $ok = $false
  for ($k = 0; $k -lt 3 -and -not $ok; $k++) { Clear-Input; $p.Write("`r"); try { [void](Read-Until 'ch>' 1500); $ok = $true } catch { } }
  if (-not $ok) { Close-Vna; throw "$com opened, but the NanoVNA shell did not answer" }
  Start-Sleep -Milliseconds 150
  try { $s = (Invoke-Vna 'sweep' 5000) -split "`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^\d' } | Select-Object -First 1; $script:homeSweep = $s } catch { $script:homeSweep = $null }
}

function Close-Vna {
  if (-not $script:sp) { return }
  try {
    if ($script:sp.IsOpen) {
      if ($script:homeSweep) { [void](Invoke-Vna "sweep $($script:homeSweep)" 5000) }
      [void](Invoke-Vna 'resume' 5000)
    }
  } catch { }
  try { $script:sp.Close() } catch { }
  $script:sp = $null; $script:homeSweep = $null
}

while ($true) {
  $com = Find-NanoVna
  if (-not $com -and $sp) { Close-Vna }
  $report = @{ present = [bool]$com; port = $com; host = $env:COMPUTERNAME; error = $lastErr }
  try {
    $r = Invoke-RestMethod -Method Post -Uri "$Server/api/vna/agent" -Headers $headers -ContentType 'application/json' -Body (ConvertTo-Json -InputObject $report -Compress) -TimeoutSec 40
  } catch { Start-Sleep -Seconds 10; continue }
  if ($r.job) {
    $outs = New-Object System.Collections.Generic.List[string]; $err = $null
    try {
      if (-not $sp -or -not $sp.IsOpen) { if (-not $com) { throw 'the NanoVNA was unplugged' }; Open-Vna $com }
      foreach ($c in @($r.job.commands)) { $outs.Add((Invoke-Vna ([string]$c.cmd) ([int]$c.timeoutMs))) }
      $lastErr = $null
    } catch {
      $err = $_.Exception.Message; $lastErr = $err
      Close-Vna
    }
    $lastUse = [DateTime]::Now
    $body = @{ id = $r.job.id; outputs = $outs.ToArray(); error = $err }
    try { [void](Invoke-RestMethod -Method Post -Uri "$Server/api/vna/agent/result" -Headers $headers -ContentType 'application/json' -Body (ConvertTo-Json -InputObject $body -Compress -Depth 4) -TimeoutSec 30) } catch { }
  }
  if ($sp -and ([DateTime]::Now - $lastUse).TotalSeconds -gt $IdleCloseSec) { Close-Vna }
}
