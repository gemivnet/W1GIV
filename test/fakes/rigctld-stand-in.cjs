#!/usr/bin/env node
// A stand-in rigctld program: listens where -T and -t say, notes every line it gets in $RIG_LOG, answers like a rig on
// receive. Invented data only.
/* eslint-disable @typescript-eslint/no-require-imports -- it runs as a plain script, not a module */
const { appendFileSync } = require('node:fs');
const { createServer } = require('node:net');
const arg = (name) => process.argv[process.argv.lastIndexOf(name) + 1];
createServer((s) => {
  let buf = '';
  s.on('error', () => {});
  s.on('data', (d) => {
    buf += d;
    let nl;
    while ((nl = buf.indexOf('\n')) >= 0) {
      const line = buf.slice(0, nl); buf = buf.slice(nl + 1);
      appendFileSync(process.env.RIG_LOG, `${line}\n`);
      s.write(line === 't' ? '0\n' : 'RPRT 0\n');
    }
  });
}).listen(Number(arg('-t')), arg('-T'), () => appendFileSync(process.env.RIG_LOG, `listening ${arg('-T')} ${arg('-t')} pid ${process.pid}\n`));
