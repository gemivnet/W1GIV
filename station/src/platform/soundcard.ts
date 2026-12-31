// Restarting the radio's USB sound card on Windows (see `audio` in agent.ts). The restart itself needs administrator
// rights, so allow-sound-card-restart.ps1 registers a task, once, that restarts the one device chosen then with
// pnputil. The app (unelevated) runs this fixed script: it starts that task and waits for the task's own result, since
// `schtasks /run` returns as soon as a task has started. (The Rust app's twin: platform/mod.rs CARD_SCRIPT.)

export const SOUND_CARD_TASK = '\\W1GIV\\Restart radio sound card';

export const CARD_SCRIPT = `$ErrorActionPreference = 'Stop'
$p = '\\W1GIV\\'; $n = 'Restart radio sound card'
try { $t = Get-ScheduledTask -TaskPath $p -TaskName $n } catch { 'missing'; exit }
$before = (Get-ScheduledTaskInfo -InputObject $t).LastRunTime
& "$env:SystemRoot\\System32\\schtasks.exe" /run /tn "$p$n" | Out-Null
if ($LASTEXITCODE -ne 0) { "notstarted $LASTEXITCODE"; exit }
$end = (Get-Date).AddSeconds(90)
do {
  Start-Sleep -Milliseconds 500
  $t = Get-ScheduledTask -TaskPath $p -TaskName $n
  $i = Get-ScheduledTaskInfo -InputObject $t
  $done = ($t.State -ne 'Running') -and ($i.LastRunTime -ne $before)
} until ($done -or ((Get-Date) -gt $end))
if ($done) { "result $($i.LastTaskResult)" } else { 'timeout' }
`;

/** What CARD_SCRIPT printed: '' when the sound card was restarted, else why not. */
export function cardResult(out: string): string {
  const s = out.trim();
  if (s === 'missing') return 'not set up: run allow-sound-card-restart.ps1 once as administrator';
  if (s === 'timeout') return 'the restart had not finished after 90 s';
  let m = /^notstarted (-?\d+)$/.exec(s);
  if (m) return `the task did not start (schtasks ended with ${m[1]})`;
  m = /^result (-?\d+)$/.exec(s);
  if (!m) return `the task could not be checked: ${s.replace(/\s+/g, ' ').slice(0, 200) || 'no answer'}`;
  const code = Number(m[1]);
  if (code === 0) return '';
  if (code === 3010) return 'Windows wants the computer restarted before the device can be (pnputil 3010)';
  return `pnputil ended with ${code}: if the radio is on another USB port now, run allow-sound-card-restart.ps1 again`;
}
