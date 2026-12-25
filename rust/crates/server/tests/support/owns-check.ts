// What `serve` of the TypeScript server does first, on its own: prints one line, "ok" or "refused: why".
import { checkOwnsAgree } from '../../../../../src/owns.ts';

try { await checkOwnsAgree(); console.log(JSON.stringify('ok')); } catch (e) { console.log(JSON.stringify(`refused: ${(e as Error).message}`)); }
