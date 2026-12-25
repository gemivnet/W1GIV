// The two small panels in the page's header: which events make a sound, and the keyboard shortcuts.
import { useEffect, useRef, type ReactNode } from 'react';
import { ALERT_KINDS, ALERT_LABEL, ALERT_SOUND, playTone, unlockAudio, type AlertSettings, type AudioReady } from '../../alerts';
import { useNotifyPermission } from '../../api/reminders';
import type { Said } from './useAlerts';

function Pop({ label, text, title, children, open, setOpen }: { label: string; text: ReactNode; title?: string; children: ReactNode; open: boolean; setOpen: (v: boolean) => void }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const out = (e: PointerEvent) => { if (!ref.current?.contains(e.target as Node)) setOpen(false); };
    addEventListener('pointerdown', out);
    return () => removeEventListener('pointerdown', out);
  }, [open, setOpen]);
  return (
    <div ref={ref} style={{ position: 'relative' }}>
      <button type="button" className="ss-btn" aria-expanded={open} aria-label={label} title={title} onClick={() => setOpen(!open)} style={{ padding: '0 10px', fontSize: 12, height: 30 }}>{text}</button>
      {open && <div className="dg-pop" role="dialog" aria-label={label}>{children}</div>}
    </div>
  );
}

export function SoundsButton({ said, settings, set, audio, open, setOpen }: { said: Said[]; settings: AlertSettings; set: (s: AlertSettings) => void; audio: AudioReady; open: boolean; setOpen: (v: boolean) => void }) {
  const [perm, ask] = useNotifyPermission();
  const any = ALERT_KINDS.some((k) => settings.on[k]) && settings.volume > 0;
  return (
    <Pop label="Sounds and notifications" open={open} setOpen={setOpen} title="Sounds and notifications"
      text={!any ? 'Sounds off' : audio === 'locked' ? <span style={{ color: 'var(--warn-ink)' }}>Sounds: click to start</span> : 'Sounds on'}>
      <b style={{ fontSize: 14 }}>Sounds</b>
      {audio === 'locked' && <div style={{ fontSize: 12, color: 'var(--warn-ink)' }}>The browser holds sound back until you click once anywhere on this page.</div>}
      {audio === 'none' && <div style={{ fontSize: 12, color: 'var(--warn-ink)' }}>This browser cannot play sounds.</div>}
      {ALERT_KINDS.map((k) => (
        <div key={k} style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <label className="ss-check" style={{ display: 'flex', alignItems: 'center', gap: 8, flex: 1 }}><input type="checkbox" checked={settings.on[k]} onChange={(e) => set({ ...settings, on: { ...settings.on, [k]: e.target.checked } })} /><span>{ALERT_LABEL[k]}<span className="ss-muted" style={{ display: 'block', fontSize: 12 }}>{ALERT_SOUND[k]}</span></span></label>
          <button type="button" className="ss-btn" style={{ height: 26, fontSize: 12, padding: '0 8px' }} aria-label={`Hear the sound for: ${ALERT_LABEL[k]}`} onClick={() => { unlockAudio(); if (!playTone(k, settings.volume)) setTimeout(() => playTone(k, settings.volume), 250); }}>Hear it</button>
        </div>
      ))}
      <label style={{ display: 'flex', alignItems: 'center', gap: 10 }}>Volume<input type="range" min={0} max={100} step={5} aria-label="Volume" value={Math.round(settings.volume * 100)} onChange={(e) => set({ ...settings, volume: Number(e.target.value) / 100 })} style={{ flex: 1 }} /><span className="m ss-muted" style={{ fontSize: 12, width: 36, textAlign: 'right' }}>{Math.round(settings.volume * 100)}%</span></label>
      {said.length > 0 && <div style={{ borderTop: '1px solid var(--line)', paddingTop: 10, fontSize: 12, display: 'flex', flexDirection: 'column', gap: 4 }}>
        <b>The last sounds</b>
        {said.map((x) => <div key={`${x.at}|${x.text}`} style={{ display: 'flex', gap: 8 }}><span className="m ss-muted">{new Date(x.at).toISOString().slice(11, 19)}</span><span title={ALERT_SOUND[x.kind]}>{x.text}</span></div>)}
      </div>}
      <div style={{ borderTop: '1px solid var(--line)', paddingTop: 10, fontSize: 12, color: 'var(--ink-2)', display: 'flex', flexDirection: 'column', gap: 8 }}>
        <span>Sounds play while the Digital page is open. New stations sound once you can call them, and follow the filters above the list; with Looking for set to Anyone, only a new DXCC, CQ zone or state that can probably hear you. Each is announced once in half an hour.</span>
        {perm === 'granted' ? 'The same events also show as a browser notification while you are on another tab.'
          : perm === 'denied' ? 'Browser notifications are blocked for this site; its settings in the browser can allow them.'
          : perm === 'unsupported' ? 'Browser notifications need a secure (https) address.'
          : <><span>A browser notification can show these while you are on another tab.</span><button type="button" className="ss-btn" onClick={ask} style={{ alignSelf: 'flex-start' }}>Allow notifications</button></>}
      </div>
    </Pop>
  );
}

const KEYS: [string, string][] = [['Up, Down', 'Move through the stations you can answer'], ['Enter', 'Call the marked station'], ['Esc', 'Halt TX'], ['?', 'Show or hide this']];
export function HelpButton({ open, setOpen }: { open: boolean; setOpen: (v: boolean) => void }) {
  return (
    <Pop label="Keyboard shortcuts" open={open} setOpen={setOpen} text="?" title="Keyboard shortcuts (?)">
      <b style={{ fontSize: 14 }}>Keyboard</b>
      <div style={{ display: 'grid', gridTemplateColumns: '84px 1fr', gap: '7px 12px' }}>{KEYS.flatMap(([k, v]) => [<span key={k} className="m" style={{ fontWeight: 600 }}>{k}</span>, <span key={`${k}=`}>{v}</span>])}</div>
      <div className="ss-muted" style={{ fontSize: 12 }}>They rest while you type in a field. During a contact, calling someone else or CQ needs the key a second time.</div>
    </Pop>
  );
}
