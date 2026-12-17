---
description: How W1GIV protects a station that has no login, which files hold secrets, and how to report a vulnerability.
---

# Security

## The model: no login, a private network

W1GIV has no login. Anyone who can reach it on your network can make your station transmit. Keep it on a private
network you control, never forward its port to the internet, and use a VPN for remote access.

What it does have:

- Another web site you visit cannot make your browser drive the station: requests that change anything must carry the
  header `X-W1GIV: 1` and come from W1GIV's own origin, and cross-site requests for the API are refused.
- `W1GIV_HOSTS` (the names you reach it by, comma separated) makes it refuse any other Host header, which stops DNS
  rebinding. Set it when W1GIV has a name on your network.
- A strict Content Security Policy: scripts, styles, fonts and requests come only from the server itself. The one
  thing loaded from elsewhere is an image: the QRZ photo of a looked-up call, fetched without a referrer.
- Station computers pair with a one-time code and then use a token of their own (stored hashed on the server).
- Passwords and keys entered in Settings are encrypted at rest (AES-256-GCM) with `data/secret.key`. The server only
  ever shows their last four characters.

## Files that hold secrets

| File | What it is | Keep it |
|---|---|---|
| `data/secret.key` | Decrypts the passwords and keys saved in Settings | With the data folder, mode 0600. Without it those settings have to be entered again. |
| `data/tqsl/` | Your LoTW certificate and its private key | Never share it. Losing it without a `.p12` backup means asking ARRL for a new certificate. |
| `data/backups/*.p12` | Backups of that certificate with its key | Somewhere safe off the server, like the database backups. |
| `data/backups/*.sqlite` | Copies of the log made before a schema change | They hold your whole log. |

Anyone with a copy of the data folder has your LoTW signing key and your saved passwords. Back it up like you would a
password manager's file.

The TQSL key passphrase is passed to tqsllib on the command line, so other programs inside the same container or host
can see it in the process list while a signing runs.

## Reporting a vulnerability

Please report it privately through GitHub: the repository's Security tab, "Report a vulnerability". Do not open a
public issue for it. You will get an answer within a week. Fixes ship as a normal release, with the report credited
if you want that.

Supported: the latest release. There are no backports.
