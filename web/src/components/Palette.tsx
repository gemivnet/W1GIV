// Search (Ctrl K, or / when not typing): jump to a page, or find a callsign: its panel, the log form, its contacts.
// Nothing here tunes or transmits. The one radio command is Halt TX.
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { api, type Qso } from '../api';
import { wsjtxApi } from '../api/wsjtx';
import { logbookUrl, looksLikeCall, openCall, recentCalls, rememberCall, settle, workUrl } from '../callpanel';
import { band, date, mode } from '../format';
import { useRouter } from '../router';
import { qrzUrl } from './CallLink';
import { Icon, type IconName } from './Icon';
import { NAV } from './Sidebar';
import { say } from './ui';

interface Item { key: string; label: string; sub?: string; icon: IconName; run: () => void }

/** The calls in some log rows, each once, those that start with what was typed first. */
function calls(rows: Qso[], typed: string): { call: string; sub: string }[] {
  const seen = new Map<string, Qso>();
  for (const q of rows) if (!seen.has(q.call)) seen.set(q.call, q);
  const t = typed.toUpperCase();
  return [...seen.values()].sort((a, b) => Number(b.call.startsWith(t)) - Number(a.call.startsWith(t)))
    .map((q) => ({ call: q.call, sub: [q.fields.NAME, `${band(q.band)} ${mode(q)} ${date(q.time)}`].filter(Boolean).join(' · ') }));
}

export function Palette({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { go } = useRouter();
  const dlg = useRef<HTMLDialogElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const [text, setText] = useState('');
  const [found, setFound] = useState<{ for: string; rows: Qso[] }>({ for: '', rows: [] });
  const [at, setAt] = useState(0);
  const id = useId();
  const t = text.trim();

  useEffect(() => {
    const d = dlg.current;
    if (!d) return;
    if (open && !d.open) { setText(''); setAt(0); d.showModal(); } else if (!open && d.open) d.close();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    let live = true;
    const wait = setTimeout(() => {
      api.qsos(t ? { q: t, limit: 60 } : { limit: 20 }).then((r) => { if (live) setFound({ for: t, rows: r.rows }); }, () => { if (live) setFound({ for: t, rows: [] }); });
    }, t ? 180 : 0);
    return () => { live = false; clearTimeout(wait); };
  }, [t, open]);

  const items = useMemo<Item[]>(() => {
    const out: Item[] = [];
    const call = (c: string, sub: string): Item => ({ key: `c${c}`, label: c, sub, icon: 'search', run: () => openCall({ call: c }) });
    const pages = NAV.flatMap((g) => g.items);
    if (looksLikeCall(t)) {
      const c = t.toUpperCase();
      out.push(call(c, 'History, lookup, what it is needed for'),
        { key: 'log', label: `Log ${c}`, sub: 'Fill in the log form', icon: 'operate', run: () => { rememberCall(c); go(workUrl({ call: c })); } },
        { key: 'book', label: `${c} in the logbook`, icon: 'logbook', run: () => go(logbookUrl(c)) },
        { key: 'qrz', label: `${c} on QRZ`, icon: 'external', run: () => { window.open(qrzUrl(c), '_blank', 'noopener'); } });
    }
    const low = t.toLowerCase();
    out.push(...pages.filter((p) => !t || p.label.toLowerCase().includes(low)).map((p) => ({ key: `p${p.to}`, label: p.label, sub: 'Page', icon: p.key, run: () => go(p.to) })));
    if (t && 'halt tx'.includes(low) && low.length > 1) out.push({ key: 'halt', label: 'Halt TX', sub: 'Stop transmitting now', icon: 'digital', run: () => {
      void wsjtxApi.get().then(async (r) => { const on = r.instances.filter((i) => i.online); if (!on.length) throw new Error('WSJT-X is not linked.'); for (const i of on) await wsjtxApi.halt(i.id); say('Halt TX sent to WSJT-X.', { tone: 'tx' }); }).catch((e: Error) => say(`Halt TX failed: ${e.message}`, { tone: 'bad' }));
    } });
    const have = new Set(out.map((x) => x.key));
    const add = (x: Item) => { if (!have.has(x.key)) { have.add(x.key); out.push(x); } };
    if (found.for === t) {
      const hits = calls(found.rows, t);
      // nothing typed: the calls looked at lately come first, then the last ones logged, above the pages
      if (!t) {
        const recent: Item[] = [];
        for (const c of recentCalls()) recent.push(call(c, hits.find((h) => h.call === c)?.sub ?? 'Looked at lately'));
        for (const h of hits) if (!recent.some((r) => r.label === h.call)) recent.push(call(h.call, h.sub));
        return [...recent.slice(0, 6), ...out];
      }
      for (const h of hits.slice(0, 12)) add(call(h.call, h.sub));
    }
    return out;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [t, found, go, open]);
  const cur = Math.min(at, Math.max(0, items.length - 1));
  useEffect(() => { list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: 'nearest' }); }, [cur, items]);

  const run = (x: Item | undefined) => { if (!x) return; dlg.current?.close(); x.run(); };
  return (
    <dialog ref={dlg} className="ss-dialog palette" aria-label="Search" onClose={() => { settle(); onClose(); }} onClick={(e) => { if (e.target === e.currentTarget) e.currentTarget.close(); }}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === 'ArrowDown' || e.key === 'ArrowUp') { e.preventDefault(); setAt((cur + (e.key === 'ArrowDown' ? 1 : items.length - 1)) % Math.max(1, items.length)); } else if (e.key === 'Enter' && !e.nativeEvent.isComposing) { e.preventDefault(); run(items[cur]); }
      }}>
      {open && <>
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '0 14px', borderBottom: '1px solid var(--line)' }}>
          <Icon name="search" color="var(--muted)" />
          <input autoFocus value={text} onChange={(e) => { setText(e.target.value); setAt(0); }} placeholder="Page, callsign or name" aria-label="Page, callsign or name"
            role="combobox" aria-expanded="true" aria-controls={`${id}l`} aria-activedescendant={items.length ? `${id}${cur}` : undefined} aria-autocomplete="list"
            autoCapitalize="characters" autoCorrect="off" spellCheck={false}
            style={{ flex: 1, minWidth: 0, height: 52, border: 0, outline: 'none', font: 'inherit', fontSize: 16, background: 'none', color: 'var(--ink)' }} />
          <button type="button" className="ss-btn" onClick={() => dlg.current?.close()}>Close</button>
        </div>
        <div ref={list} role="listbox" id={`${id}l`} aria-label="Results" style={{ overflowY: 'auto', padding: 6 }}>
          {items.length === 0 && <div className="ss-empty">{found.for === t ? 'No page, call or name matches.' : 'Searching…'}</div>}
          {items.map((x, i) => (
            <div key={x.key} id={`${id}${i}`} role="option" aria-selected={i === cur} className="pal-item" onMouseMove={() => { if (i !== cur) setAt(i); }} onClick={() => run(x)}>
              <Icon name={x.icon} color="var(--muted)" />
              <span style={{ fontWeight: 600, whiteSpace: 'nowrap' }} className={x.key.startsWith('c') ? 'm' : undefined}>{x.label}</span>
              {x.sub && <span className="ss-muted" style={{ fontSize: 12, marginLeft: 'auto', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', minWidth: 0 }}>{x.sub}</span>}
            </div>
          ))}
        </div>
        <div className="ss-muted pal-foot">Enter opens, arrows move, Esc closes</div>
      </>}
    </dialog>
  );
}

/** Ctrl K (Cmd K) anywhere, / when not typing. */
export function usePaletteKeys(show: () => void) {
  const fn = useRef(show);
  fn.current = show;
  useEffect(() => {
    const on = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'k') { e.preventDefault(); fn.current(); return; }
      if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey || e.defaultPrevented) return;
      const el = e.target as HTMLElement | null;
      if (el?.isContentEditable || el?.closest('input, textarea, select, dialog')) return;
      e.preventDefault(); fn.current();
    };
    addEventListener('keydown', on);
    return () => removeEventListener('keydown', on);
  }, []);
}
