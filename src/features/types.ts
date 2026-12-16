// A feature module: its own tables, HTTP routes and background work. Each lives in one file (or folder) under
// src/features/, so features can be built side by side without touching server.ts or db.ts.
import type { IncomingMessage, ServerResponse } from 'node:http';
import type { Config } from '../config.js';
import type { Log } from '../db.js';

export interface Ctx {
  cfg: Config;
  log: Log;
  req: IncomingMessage;
  res: ServerResponse;
  url: URL;
  /** Named groups from the route's path pattern. */
  params: Record<string, string>;
  /** Request body: JSON-parsed when the client sent JSON, else the raw text. */
  body: () => Promise<unknown>;
  /** The request body as bytes (an uploaded file), at most `max` bytes (413 past it). */
  raw: (max?: number) => Promise<Buffer>;
}

export interface Route {
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';
  /** Exact path, or a RegExp with named groups, e.g. /^\/api\/rigs\/(?<id>\d+)$/. */
  path: string | RegExp;
  /** Return a value to send it as JSON (200), or a { status, body } reply; return nothing if you wrote res yourself. */
  handle: (ctx: Ctx) => Promise<unknown> | unknown;
}

export class Reply {
  constructor(public status: number, public body: unknown, public type = 'application/json') {}
}

export interface Feature {
  name: string;
  /** SQL run once at start (CREATE TABLE IF NOT EXISTS ...). Tables are prefixed with the feature name. */
  schema?: string;
  routes?: Route[];
  /** Background work for `w1giv serve` (feeds, polling). Return a stop function. */
  start?: (cfg: Config, log: Log) => (() => void) | void;
}
