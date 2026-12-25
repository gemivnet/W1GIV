// One amber line at the top of Operate and Logbook while the last LoTW sync failed: when, why, how many QSOs wait,
// and a Retry that runs the sync (upload included) right away. It goes away by itself once a sync succeeds.
import { useState } from 'react';
import { api } from '../api';
import { useApp } from '../app';
import { syncLine, type SyncResult as Sync } from '../status';
import { useNotes } from './ui';
import { ago, n } from '../format';

interface SyncResult { uploads?: { ok: boolean; count?: number; meaning?: string }[]; pull?: unknown; error?: string }

export function SyncBanner() {
  const { status, refresh } = useApp();
  const [busy, setBusy] = useState(false);
  const say = useNotes();
  const sync = status?.lastSync as (NonNullable<NonNullable<typeof status>['lastSync']> & { result?: SyncResult }) | null | undefined;
  if (!status || !sync || sync.ok) return null;
  const failedUpload = sync.result?.uploads?.find((u) => !u.ok);
  const reason = (sync.error ?? failedUpload?.meaning ?? sync.result?.error ?? 'no reason given').replace(/\.$/, '');
  const waiting = status.stations.reduce((a, s) => a + s.to_upload, 0);
  const what = failedUpload ? 'LoTW upload' : 'LoTW sync';

  async function retry() {
    setBusy(true);
    try {
      const r = await api.sync(true) as Sync;
      say(syncLine(r), { tone: r.ok ? 'ok' : 'warn' });
    } catch (e) {
      say(`The retry did not work: ${(e as Error).message}`, { tone: 'bad' });
    } finally {
      setBusy(false);
      refresh();
    }
  }

  return (
    <div role="alert" className="ss-warn" style={{ display: 'flex', alignItems: 'center', gap: 10, flexWrap: 'wrap', padding: '8px 12px', borderRadius: 10, fontSize: 13, border: '1px solid var(--warn-ink)' }}>
      <span style={{ flex: '1 1 260px' }}>
        {what} failed {ago(sync.finished)}: {reason}.{waiting > 0 && ` ${n(waiting)} QSO${waiting === 1 ? '' : 's'} waiting.`}
      </span>
      <button type="button" className="ss-btn" disabled={busy} onClick={() => void retry()}>{busy ? 'Retrying' : 'Retry'}</button>
    </div>
  );
}
