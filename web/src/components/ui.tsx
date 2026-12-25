// Small shared pieces: segmented control, mock-data marker, loading and error states, notes and confirmations.
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { settle } from '../callpanel';
import { Icon, type IconName } from './Icon';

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
    <div className={large ? 'ss-seg lg' : 'ss-seg'} role="group" aria-label={label}>
      {opts.map((o) => (
        <button key={o.value} type="button" aria-pressed={o.value === value} onClick={() => onChange(o.value)}>{o.label}</button>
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
  return <span className="ss-tag" title={what ? `${what} is not connected yet: this is mock data` : 'Not connected yet: this is mock data'}>Mock data</span>;
}

export function Loading({ what = 'Loading' }: { what?: string }) {
  return <div className="ss-empty">{what}…</div>;
}

export function Failed({ error, retry }: { error: string; retry?: () => void }) {
  return (
    <div className="ss-banner ss-bad" role="alert">
      <p>Could not load: {error}</p>{retry && <button className="ss-btn" onClick={retry}>Try again</button>}
    </div>
  );
}

export function PageHeader({ title, sub, children }: { title: string; sub?: ReactNode; children?: ReactNode }) {
  return (
    <header className="ss-pagehead">
      <div><h1>{title}</h1>{sub && <p>{sub}</p>}</div>
      {children && <div className="ss-row">{children}</div>}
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
// a note is the same dark bar whatever happened; the drawing beside the words says which kind
const NOTE_ICONS: Partial<Record<NoteTone, IconName>> = { ok: 'check', tx: 'digital', warn: 'warning', bad: 'warning' };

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
    <dialog ref={dlg} className="ss-dialog" aria-labelledby="ask-title" onClose={() => done(false)} onKeyDown={(e) => e.stopPropagation()}>
      <h2 id="ask-title">{ask.title}</h2>
      {ask.body && <p style={{ fontSize: 14, lineHeight: 1.45 }}>{ask.body}</p>}
      <div className="ss-dialog-actions">
        <button type="button" className="ss-btn" autoFocus onClick={() => dlg.current?.close()}>Cancel</button>
        <button type="button" className={ask.danger ? 'ss-btn ss-btn-delete' : 'ss-btn ss-btn-primary'} onClick={() => { const d = dlg.current; done(true); d?.close(); }}>{ask.action ?? 'OK'}</button>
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
      <div className="ss-notes" aria-live="polite">
        {list.map((x) => (
          <div key={x.id} className="ss-note" role={x.tone === 'bad' ? 'alert' : undefined}>
            {NOTE_ICONS[x.tone ?? 'info'] && <Icon name={NOTE_ICONS[x.tone ?? 'info']!} />}
            <span>{x.text}</span>
            {x.undo && <button type="button" onClick={() => void undo(x)}>Undo</button>}
          </div>
        ))}
      </div>
      {q && <Question key={q.ask.title} ask={q.ask} done={q.done} />}
    </>
  );
}
