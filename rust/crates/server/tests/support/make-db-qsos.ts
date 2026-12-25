// An empty log with the TypeScript schema and one invented QSO waiting for LoTW: make-db-qsos.ts <db> <stations.yaml>.
import { readFileSync } from 'node:fs';
import { Log } from '../../../../../src/db.ts';
import { parseStations } from '../../../../../src/config.ts';
import { applySchemas } from '../../../../../src/features/index.ts';
import { markSchema } from '../../../../../src/schema.ts';

const log = new Log(process.argv[2]!, parseStations(readFileSync(process.argv[3]!, 'utf8')));
applySchemas(log);
markSchema(log.db);
log.addQso({ CALL: 'K1ABC', QSO_DATE: '20250301', TIME_ON: '1500', BAND: '20M', MODE: 'CW', STATION_CALLSIGN: 'N0CALL', MY_GRIDSQUARE: 'DM79wa' }, 'test');
log.db.close();
