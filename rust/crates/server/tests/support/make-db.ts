// An empty log with the TypeScript schema, at the path given, as `serve` makes it.
import { Log } from '../../../../../src/db.ts';
import { applySchemas } from '../../../../../src/features/index.ts';
import { markSchema } from '../../../../../src/schema.ts';

const log = new Log(process.argv[2]!, []);
applySchemas(log);
markSchema(log.db);
log.db.close();
