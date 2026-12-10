// Small shared pieces: segmented control, mock-data marker, loading and error states, notes and confirmations.
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { settle } from '../callpanel';

const PHONE = '(max-width: 820px)';
/** True below 820 px (the phone layout in styles.css), kept current as the window resizes. */
export function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => typeof window !== 'undefined' && window.matchMedia(PHONE).matches);
  useEffect(() => {
    const m = window.matchMedia(PHONE);
    const on = () => setNarrow(m.matches);
    on();
    m.addEventListener('change', on);
    return () => m.removeEventListener('change', on);
  }, []);
  return narrow;
}

export function Seg<T extends string>({ value, options, onChange, label, large }: { value: T; options: readonly T[] | { value: T; label: string }[]; onChange: (v: T) => void; label: string; large?: boolean }) {
  const opts = (options as (T | { value: T; label: string })[]).map((o) => (typeof o === 'string' ? { value: o, label: o } : o));
  return (
    <div className={large ? 'seg lg' : 'seg'} role="group" aria-label={label}>
      {opts.map((o) => (
        <button key={o.value} type="button" className={o.value === value ? 'on' : ''} aria-pressed={o.value === value} onClick={() => onChange(o.value)}>{o.label}</button>
      ))}
    </div>
  );
}

/**
 * MOCK MARKER. Every screen or panel that renders data from web/src/mock/ must show this chip in its header, so
 * nobody mistakes invented data for the real log. When the panel switches to a real API, remove the chip and the
 * mock import together (and update web/src/sources.ts).
 */
export function Mock({ what }: { what?: string }) {
  return <span className="mock" title={what ? `${what} is not connected yet: this is mock data` : 'Not connected yet: this is mock data'}>Mock data</span>;
}

export function Loading({ what = 'Loading' }: { what?: string }) {
  return <div className="empty">{what}…</div>;
}

export function Failed({ error, retry }: { error: string; retry?: () => void }) {
  return (
    <div className="empty" role="alert">
      Could not load: {error} {retry && <button className="btn" style={{ marginLeft: 8 }} onClick={retry}>Try again</button>}
    </div>
  );
}

export function PageHeader({ title, sub, children }: { title: string; sub?: ReactNode; children?: ReactNode }) {
  return (
    <header style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
      <h1>{title}</h1>
      {sub && <span style={{ fontSize: 14, color: 'var(--muted)' }}>{sub}</span>}
      <div style={{ flex: 1 }} />
      {children}
    </header>
  );
}

// ── Notes: what just happened, at the bottom of the screen, on whatever page you are by then ──

export type NoteTone = 'ok' | 'info' | 'tx' | 'warn' | 'bad';
export interface NoteOpts {
  tone?: NoteTone;
  /** Shows an Undo button; what it returns or throws is said in the next note. */
  undo?: () => unknown;
}
interface NoteItem extends NoteOpts { id: number; text: string }
const NOTE_COLORS: Record<NoteTone, string> = { ok: '#0B7A3B', info: '#2B2F36', tx: '#B0001A', warn: '#9A4B00', bad: '#9B0013' };

/** A value components can subscribe to (the notes and the open question live outside any one page). */
function store<T>(value: T) {
  const subs = new Set<() => void>();
  return {
    get: () => value,
    set: (v: T) => { value = v; for (const f of subs) f(); },
    subscribe: (f: () => void) => { subs.add(f); return () => { subs.delete(f); }; },
  };
}
const notes = store<NoteItem[]>([]);
let noteId = 0;
const dropNote = (id: number) => notes.set(notes.get().filter((x) => x.id !== id));

/** Say what happened. It goes by itself after a few seconds (longer for a problem, or with an Undo). */
export function say(text: string, opts: NoteOpts = {}): void {
  if (!text) return;
  const id = ++noteId;
  notes.set([...notes.get().filter((x) => x.text !== text), { ...opts, id, text }].slice(-4));
  const ms = opts.undo ? 12_000 : opts.tone === 'bad' ? 15_000 : opts.tone === 'warn' ? 9_000 : 5_000;
  setTimeout(() => dropNote(id), ms + Math.max(0, text.length - 80) * 40);
}
/** `const say = useNotes()`, then say('Saved.') or say('Deleted.', { undo: () => putBack() }). */
export const useNotes = () => say;

// ── Confirmations: one question, two buttons ──

export interface Ask { title: string; body?: ReactNode; /** The button that goes ahead, as a verb: "Delete". */ action?: string; danger?: boolean }
const asking = store<{ ask: Ask; done: (yes: boolean) => void } | null>(null);
/** `const confirm = useConfirm()`, then if (!(await confirm({ title: 'Delete the antenna?', action: 'Delete', danger: true }))) return; */
export const useConfirm = () => confirmAsk;
export function confirmAsk(ask: Ask): Promise<boolean> {
  asking.get()?.done(false);
  return new Promise((ok) => {
    const mine = { ask, done: (yes: boolean) => { if (asking.get() === mine) { settle(); asking.set(null); } ok(yes); } };
    asking.set(mine);
  });
}

function Question({ ask, done }: { ask: Ask; done: (yes: boolean) => void }) {
  const dlg = useRef<HTMLDialogElement>(null);
  useEffect(() => { dlg.current?.showModal(); }, []);
  return (
    <dialog ref={dlg} className="ask" aria-labelledby="ask-title" onClose={() => done(false)} onKeyDown={(e) => e.stopPropagation()}>
      <div id="ask-title" style={{ fontSize: 17, fontWeight: 700 }}>{ask.title}</div>
      {ask.body && <div style={{ fontSize: 14, color: 'var(--ink2)', lineHeight: 1.45 }}>{ask.body}</div>}
      <div style={{ display: 'flex', gap: 8, justifyContent: 'flex-end' }}>
        <button type="button" className="btn" autoFocus onClick={() => dlg.current?.close()}>Cancel</button>
        <button type="button" className={ask.danger ? 'btn br' : 'btn bp'} onClick={() => { const d = dlg.current; done(true); d?.close(); }}>{ask.action ?? 'OK'}</button>
      </div>
    </dialog>
  );
}

/** Mounted once, in the shell. */
export function Notes() {
  const list = useSyncExternalStore(notes.subscribe, notes.get);
  const q = useSyncExternalStore(asking.subscribe, asking.get);
  const undo = async (x: NoteItem) => {
    settle();
    dropNote(x.id);
    try { const r = await x.undo!(); say(typeof r === 'string' ? r : 'Undone.', { tone: 'ok' }); } catch (e) { say(`Undo failed: ${(e as Error).message}`, { tone: 'bad' }); }
  };
  return (
    <>
      <div className="notes" aria-live="polite">
        {list.map((x) => (
          <div key={x.id} className="note" role={x.tone === 'bad' ? 'alert' : undefined} style={{ background: NOTE_COLORS[x.tone ?? 'info'] }}>
            <span>{x.text}</span>
            {x.undo && <button type="button" onClick={() => void undo(x)}>Undo</button>}
          </div>
        ))}
      </div>
      {q && <Question key={q.ask.title} ask={q.ask} done={q.done} />}
    </>
  );
}
