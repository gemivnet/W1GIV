// One group of settings (src/settings.ts): a value from the server's environment is shown and locked, a secret is
// never shown (only that it is set, and its last four characters), and every change is saved at once with its checks.
import { useState, type FormEvent } from 'react';
import { setupApi, type Setting } from '../api/setup';
import { useNotes } from './ui';

export function SettingsForm({ settings, keys, onSaved, submitLabel = 'Save' }: { settings: Setting[]; keys: string[]; onSaved: (s: Setting[], restart: string[]) => void; submitLabel?: string }) {
  const say = useNotes();
  const rows = keys.map((k) => settings.find((s) => s.key === k)).filter((s): s is Setting => !!s);
  const [draft, setDraft] = useState<Record<string, string>>({});
  const [clear, setClear] = useState<Set<string>>(new Set());
  const [err, setErr] = useState('');
  const [busy, setBusy] = useState(false);
  async function submit(e: FormEvent) {
    e.preventDefault();
    const changes: Record<string, string | null> = {};
    for (const [k, v] of Object.entries(draft)) {
      const secret = rows.find((x) => x.key === k)?.secret;
      if (secret && !v.trim()) continue; // an empty secret box keeps the stored one
      changes[k] = v;
    }
    for (const k of clear) changes[k] = null;
    if (!Object.keys(changes).length) { onSaved(settings, []); return; }
    setBusy(true); setErr('');
    try {
      const r = await setupApi.save(changes);
      setDraft({}); setClear(new Set());
      say(r.changed.length ? `Saved: ${r.changed.length === 1 ? rows.find((x) => x.key === r.changed[0])?.label ?? r.changed[0] : `${r.changed.length} settings`}.` : 'Nothing changed.', { tone: 'ok' });
      onSaved(r.settings, r.restart);
    } catch (x) { setErr((x as Error).message); } finally { setBusy(false); }
  }
  return (
    <form onSubmit={submit} style={{ display: 'flex', flexDirection: 'column', gap: 12 }}>
      {rows.map((s) => {
        const locked = s.source === 'environment';
        const val = draft[s.key] ?? (s.secret ? '' : s.value ?? '');
        const status = locked ? 'Set by the server\'s environment' : s.source === 'unreadable' ? 'Stored, but cannot be read (the key file changed): enter it again' : s.secret && s.source === 'app' ? `Set (${s.hint})` : s.secret ? 'Not set' : '';
        return (
          <label key={s.key} style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
            <span className="ss-label">{s.label}{s.restart ? ' · applies after a restart' : ''}</span>
            {s.choices
              ? <select className="ss-input" disabled={locked} value={locked ? s.value ?? '' : val} onChange={(e) => setDraft({ ...draft, [s.key]: e.target.value })}>
                  <option value="">Not set</option>
                  {s.choices.map((c) => <option key={c.value} value={c.value}>{c.label}</option>)}
                </select>
              : <input className={s.secret ? 'ss-input m' : 'ss-input'} type={s.secret ? 'password' : 'text'} autoComplete={s.secret ? 'new-password' : 'off'} disabled={locked}
                  placeholder={locked ? (s.secret ? s.hint ?? 'set' : s.value ?? '') : s.secret && s.source === 'app' ? 'Leave empty to keep it' : ''}
                  value={locked ? (s.secret ? '' : s.value ?? '') : val} onChange={(e) => setDraft({ ...draft, [s.key]: e.target.value })} />}
            <span style={{ fontSize: 12, color: 'var(--muted)' }}>{s.help}{status ? ` ${status}.` : ''}
              {s.secret && s.source === 'app' && !locked && (clear.has(s.key)
                ? <> Cleared when you save. <button type="button" className="linkbtn" onClick={() => { const n = new Set(clear); n.delete(s.key); setClear(n); }}>Keep it</button></>
                : <> <button type="button" className="linkbtn" onClick={() => setClear(new Set(clear).add(s.key))}>Clear it</button></>)}
            </span>
          </label>
        );
      })}
      {err && <div role="alert" style={{ color: 'var(--bad-ink)', fontSize: 13 }}>{err}</div>}
      <div><button className="ss-btn ss-btn-primary" type="submit" disabled={busy}>{busy ? 'Saving…' : submitLabel}</button></div>
    </form>
  );
}
