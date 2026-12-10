// A contest log that is running in a "not assisted" category: spots are spotting help, which that category does not allow.
import { contestApi, type Session } from '../../api/contest';

const RECENT = 3 * 86_400_000;
export const unassisted = (list: Session[], now: number): Session | undefined =>
  list.find((s) => !s.endedAt && s.category.assisted !== 'ASSISTED' && now - Date.parse(s.startedAt) < RECENT && Date.parse(s.startedAt) <= now);

/** The running contest log that hides spotting help, if there is one. */
export const noSpottingHelp = () => contestApi.sessions().then((l) => unassisted(l, Date.now()), () => undefined);
