# Porting a server feature: the rules

Read `CLAUDE.md`, `rust/PLAN.md` and a finished port first: `routes/nets.rs` (reads), `routes/rigs.rs` (writes),
`solar.rs` and `sats.rs` (a loop owned as a unit), with their tests.

- The Rust server is in front, answers the routes it has and forwards the rest to the TypeScript server; both open the same
  SQLite file. Behaviour is TypeScript's, bug for bug; a bug found is reported, and fixed in both only when asked.
- State in memory decides what can move. If TypeScript keeps a cache, a hub, a watcher or the rig lease that a route reads or
  changes, that route is forwarded, or the whole feature moves as a unit (`W1GIV_RUST_OWNS`, `src/owns.ts`,
  `crates/server/src/owns.rs`). With the unit unset the TypeScript server behaves exactly as before.
- Nothing that commands a radio, WSJT-X or the station app is ported before the last step (PLAN.md).
- Pure logic goes in `crates/core` (it also builds for wasm32), routes in `crates/server/src/routes/`.
- Writes: `WRITE_LOCK`, one `BEGIN IMMEDIATE` from the check to the write, never held across an await, 503 when busy.
  Several SELECTs for one answer run in one read transaction.
- What Rust cannot answer exactly is forwarded before anything is written. After a write nothing is forwarded.
- Stored JSON or text that does not parse is never read as a default (`db::js_value`, `tests/stored_json_guard.rs`):
  TypeScript cuts text by UTF-16 unit, so half an emoji can be stored, which JSON.parse reads and serde refuses.
- JSON goes out through `jsutil::to_json`; numbers, dates, sorting and regex white space as JavaScript has them (`jsutil`).
- Proof: contract tests that compare status, headers, body and every table after a write; a seeded random run for writes;
  edges exactly on every limit; then break the Rust code on purpose in a scratch copy and see the tests notice. Waits are
  on a state, not on a time, so a busy machine does not fail them.
- Public repo: invented data only (`N0CALL`, `K1ABC`, `DM79wa`, America/Denver, 192.0.2.x). Invented keys carry
  `// gitleaks:allow (invented)`. No network in tests: a stand-in server and an address override whose default is unchanged.
- Working beside others: small additive edits in shared files, re-read just before; your own `CARGO_TARGET_DIR` (on a local disk outside
  the checkout, never in it: they took about 9 GB each on average; remove it when you are done) and scratch
  folder; stop only processes you started, by PID (never pkill or killall); no git command that changes anything.
- Before reporting: `rust/ci-tests.sh services|lotw|feeds|hub|sstv|owns|rest` (a new server test file goes into one of those lists; `rust/ci-tests.sh check` says if not) side by side after one build, clippy `-D warnings`, fmt, the
  wasm32 build of core, `tsx --test test/*.test.ts`, tsc, eslint. Report what is native, what is forwarded and why, the
  numbers, every TypeScript line changed, bugs found, and what was not verified.
