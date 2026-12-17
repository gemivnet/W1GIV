---
description: What to check when decodes, the station app, rig control, LoTW or the server do not work.
---

# Troubleshooting

## No decodes on the Digital page

- **Is WSJT-X reaching the server?** The Digital page says when it last heard from WSJT-X. WSJT-X's UDP Server must
  be the server's address (unicast: a multicast group does not cross the container's port mapping), port 2237, and
  the sender must be allowed by `W1GIV_WSJTX_ALLOW` (default: loopback and the private ranges). A firewall on the
  server must let UDP 2237 in.
- **Is WSJT-X decoding at all?** A red warning appears when no decode pass has run for three periods. After a band
  change WSJT-X has been seen to freeze its waterfall: close WSJT-X and start it again (on the headless station,
  `docker compose restart` in `/opt/w1giv-station`).
- **Clock.** FT8 needs the computer's clock within about a second. Digital shows the median DT of the last period;
  keep the station computer synced to an NTP server.

## The station app shows offline

- Windows: `%ProgramData%\W1GIV Station\station.log`. Linux: `docker compose logs` in `/opt/w1giv-station`.
- "not paired": make a new code on the Setup page, run the installer again and enter the server address and the new
  code on its pairing page (Windows), or run `install-station.sh` again with `--code` (Linux).
- The server address must be reachable from the station computer (open `http://<server>:8080` there in a browser).

## The radio shows offline

- The radio must be on: its USB port only exists while it is.
- Model, port, baud rate and CI-V address on Station Computer must match the radio's menu ([Radios](station/radios.md)).
- When the radio stops answering, the station app waits (the radio is off or unplugged) and restarts nothing. When
  rigctld itself fails, it restarts it, waiting longer each time (30 seconds up to 10 minutes). Its log says which.
- The server reaches the radio through the station's rigctld: the Rigs page needs `<station computer>:4532` as the
  radio's address ([Radios](station/radios.md)).

## A QSO did not appear in the log

WSJT-X's QSO is filed under the station profile whose call and grid match. When none does, it is **held** on the
Digital page with Try again and Remove. QSOs made while the server was down never arrive over UDP: import WSJT-X's
`wsjtx_log.adi` on the Logbook page and the duplicates merge.

## LoTW

- "Username/password incorrect" comes back from LoTW as a normal web page; W1GIV reports it as a login error, never as
  "no new QSOs". Check the login on Settings with Test.
- Uploads need an active certificate whose QSO dates cover the contact: the Setup page shows them.
- A QSO LoTW still does not show 72 hours after an upload is flagged and queued again by the next sync; `w1giv requeue`
  (default 48 hours) puts uploaded but never seen QSOs back in the queue by hand.

## The server will not start

- "this log was last opened by a newer W1GIV": see [Going back](upgrading.md#going-back).
- "EACCES ... /data": with a bind mount instead of the named volume, the folder must belong to uid 1000
  (`sudo chown -R 1000:1000 ./data`).

## Scripts get 403 or 421

- 403 "changes need the X-W1GIV: 1 header": add `-H 'X-W1GIV: 1'` to POST, PUT and DELETE requests.
- 421 "unknown host": the name you used is not in `W1GIV_HOSTS`.
