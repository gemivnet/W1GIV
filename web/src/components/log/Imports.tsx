// The latest file import in the Logbook, with a way back: Undo takes out what it added, except what LoTW has or
// something else has touched since, and says what it left.
import { useState } from 'react';
import { api, useLoad, type ImportRecord, type KeptReason } from '../../api';
import { Link } from '../../router';
import { confirmAsk } from '../ui';
import { date, n, utc } from '../../format';

const WHY: Record<KeptReason, [one: string, many: string]> = {
  lotw: ['is in LoTW, which keeps it', 'are in LoTW, which keeps them'],
  source: ['also came from another log', 'also came from another log'],
  changed: ['was changed since', 'were changed since'],
  card: ['has a paper card', 'have a paper card'],
  contest: ['is in a contest log', 'are in a contest log'],
};
const qsos = (x: number) => `${n(x)} QSO${x === 1 ? '' : 's'}`;
/** "2 stay: 1 is in LoTW, which keeps it, and 1 was changed since." */
export function keptWords(kept: ImportRecord['undo']['kept']): string {
  if (!kept.length) return '';
  const by = new Map<KeptReason, number>();
  for (const k of kept) by.set(k.reason, (by.get(k.reason) ?? 0) + 1);
  return `${qsos(kept.length)} from it stay${kept.length === 1 ? 's' : ''} in the log: ${[...by].map(([r, c]) => `${n(c)} ${WHY[r][c === 1 ? 0 : 1]}`).join('; ')}.`;
}
const kept = (x: number) => `${qsos(x)} already in the log keep${x === 1 ? 's' : ''} the details it filled in.`;
/** "120 added, 4 already in the log (2 got missing details), 1 unusable" */
export const importWords = (r: ImportRecord) => [`${n(r.added)} added`,
  r.merged ? `${n(r.merged)} already in the log${r.filled ? ` (${n(r.filled)} got missing details)` : ''}` : '', r.skipped ? `${n(r.skipped)} unusable` : ''].filter(Boolean).join(', ');

const RECENT_MS = 7 * 86400_000;

/** `stamp` changes after an import, to load the list again. */
export function Imports({ stamp, onUndone }: { stamp: number; onUndone: () => void }) {
  const list = useLoad(() => api.imports(), [stamp]);
  const [all, setAll] = useState(false);
  const [busy, setBusy] = useState(0);
  const [msg, setMsg] = useState<{ id: number; ok: boolean; text: string }>();
  const rows = list.data ?? [];
  const last = rows[0];
  const recent = last && !last.undoneAt && Date.now() - Date.parse(last.at) < RECENT_MS;
  if (!rows.length) return null;
  const shown = all ? rows : recent ? [last] : [];

  async function undo(r: ImportRecord) {
    const stays = [keptWords(r.undo.kept), r.filled ? kept(r.filled) : ''].filter(Boolean).join(' ');
    if (!(await confirmAsk({ title: `Take ${qsos(r.undo.remove)} out of the log?`, body: `Everything ${r.file} added. ${stays}`, action: 'Undo the import', danger: true }))) return;
    setBusy(r.id); setMsg(undefined);
    try {
      const d = await api.undoImport(r.id);
      setMsg({ id: r.id, ok: true, text: [`${qsos(d.undo.remove)} from ${d.file} taken out.`, keptWords(d.undo.kept), d.filled ? kept(d.filled) : ''].filter(Boolean).join(' ') });
      list.reload(); onUndone();
    } catch (e) { setMsg({ id: r.id, ok: false, text: `Nothing was undone: ${(e as Error).message}` }); }
    finally { setBusy(0); }
  }
  return (
    <section aria-label="Imports" className={shown.length || msg ? 'soft' : undefined} style={{ padding: shown.length || msg ? '8px 12px' : 0, fontSize: 13, display: 'flex', flexDirection: 'column', gap: 8 }}>
      {msg && <div role="status" style={{ color: msg.ok ? undefined : 'var(--warn-ink)' }}>{msg.text}</div>}
      {shown.map((r, i) => (
        <div key={r.id} style={{ display: 'flex', gap: 10, alignItems: 'center', flexWrap: 'wrap' }}>
          <span style={{ minWidth: 0, flex: '1 1 260px', overflowWrap: 'anywhere', color: r.undoneAt ? 'var(--muted)' : undefined }}>
            <b style={{ fontWeight: 600 }}>{i === 0 ? 'Last import' : 'Import'}</b> {r.file}, {date(r.at)} {utc(r.at)} UTC: {importWords(r)}.
            {r.byStation.unassigned ? <> {n(r.byStation.unassigned)} match{r.byStation.unassigned === 1 ? 'es' : ''} no station and never upload{r.byStation.unassigned === 1 ? 's' : ''}. <Link to="/logbook?station=unassigned">Show them</Link>.</> : null}
            {r.undoneAt ? ` Undone ${date(r.undoneAt)}.` : r.undo.remove === 0 ? ` Nothing to undo.${r.undo.kept.length ? ` ${keptWords(r.undo.kept)}` : ''}` : ''}
          </span>
          {!r.undoneAt && r.undo.remove > 0 && <button type="button" className="ss-btn" disabled={!!busy} onClick={() => void undo(r)}>{busy === r.id ? 'Undoing…' : 'Undo this import'}</button>}
        </div>
      ))}
      {(rows.length > 1 || !recent) && <button type="button" className="ss-btn" style={{ alignSelf: 'flex-start', height: 28, fontSize: 12 }} aria-expanded={all} onClick={() => setAll(!all)}>{all ? 'Hide earlier imports' : recent ? `Earlier imports (${n(rows.length - 1)})` : 'Past imports'}</button>}
    </section>
  );
}
