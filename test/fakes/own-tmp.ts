// Imported first by a test file whose code leaves something in the system's temporary folder: the whole process gets a
// folder of its own there, and it goes when the process ends.
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const own = mkdtempSync(join(tmpdir(), 'w1giv-test-'));
process.env.TMPDIR = own;
process.on('exit', () => { rmSync(own, { recursive: true, force: true }); });
