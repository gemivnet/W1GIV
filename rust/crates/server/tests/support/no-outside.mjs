// Loaded into a TypeScript server a test starts (`node --import`): a connection to anything but this machine fails.
import net from 'node:net';

const here = new Set([undefined, '', 'localhost', '127.0.0.1', '::1', '0.0.0.0', '::']);
const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function (...args) {
  let o = args[0];
  if (Array.isArray(o)) o = o[0];
  if (typeof o !== 'object' || o === null) o = { port: o, host: typeof args[1] === 'string' ? args[1] : undefined };
  if (!o.path && !here.has(o.host)) {
    process.stderr.write(`[no-outside] refused a connection to ${o.host}\n`);
    process.nextTick(() => this.destroy(new Error('no outside connections in tests')));
    return this;
  }
  return connect.apply(this, args);
};
