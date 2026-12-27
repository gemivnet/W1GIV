---
---

Rust tests: both servers of the stored-text test share one frozen clock (the TypeScript side now keeps `W1GIV_FAKE_NOW`), and the services test waits up to 60 s for its server to listen.
