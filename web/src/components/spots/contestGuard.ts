// A contest log that is running in a "not assisted" category: spots are spotting help, which that category does not allow.
import { contestApi, type Session } from '../../api/contest';

const RECENT = 3 * 86_400_000;
export const unassisted = (list: Session[], now: number): Session | undefined =>
  list.find((s) => {
    if (s.endedAt || s.category.assisted === 'ASSISTED') return false;
    // the contest's own hours, where the calendar gave them: a log is often set up days before
    const start = Date.parse(s.from ?? s.startedAt), end = s.to ? Date.parse(s.to) : start + RECENT;
    return start <= now && now < end;
  });

/** `unknown`: the check itself failed, so nobody can say there is none. */
export interface NoHelp { title: string; unknown?: boolean }
/** The running contest log that hides spotting help, or null. A failed check hides it too: help taken by mistake cannot be given back. */
export const noSpottingHelp = (): Promise<NoHelp | null> => contestApi.sessions().then((l) => unassisted(l, Date.now()) ?? null, () => ({ title: 'a contest', unknown: true }));
export const NOT_CHECKED = 'Could not check whether a contest log is running as not assisted, so spots are hidden.';
