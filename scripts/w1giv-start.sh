#!/bin/sh
# The image's command. As always the TypeScript server alone; with W1GIV_SERVER=rust the Rust server takes the port and
# the TypeScript server runs behind it; with W1GIV_SERVER=rust-only the Rust server runs alone (rust/SWITCH.md).
# exec: the server is the container's first process either way.
case "${W1GIV_SERVER:-typescript}" in
  # what the Rust server owned is this server's again: a list left in .env must not stop the way back
  typescript) unset W1GIV_RUST_OWNS W1GIV_RUST_URL W1GIV_INTERNAL_TOKEN; exec node dist/cli.js serve ;;
  rust) exec w1giv-server supervise node dist/cli.js serve ;;
  # alone: every part is its own, so a list left in .env means nothing
  rust-only) unset W1GIV_RUST_OWNS W1GIV_RUST_URL W1GIV_INTERNAL_TOKEN W1GIV_TS_URL; exec w1giv-server serve ;;
  *) echo "W1GIV_SERVER=$W1GIV_SERVER is not known: set it to rust or rust-only, or leave it unset" >&2; exit 1 ;;
esac
