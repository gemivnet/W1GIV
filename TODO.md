# W1GIV todo

Everything left before the web app has no mock panels and runs unattended. Worked top to bottom; each item is
ticked in the commit that finishes it. `web/src/sources.ts` is the source of truth for what is still mock.

## Polish what is already real

- [x] Spots: take the entity from the DXCC resolver (cty.csv) instead of the compact prefix table
- [x] Spots: "New mode" and "New grid" reasons in the Why column
- [x] Spots: "My rigs can work" filters by the bands and modes of the rigs in the inventory
- [x] Spots and Operate: Tune sends the spot's frequency and mode to the active rig
- [x] Nets: satellite passes on the calendar (good passes only)
- [x] Contests: keep the major contests (hundreds to thousands of entrants) and hide small ones, with "show all"
- [x] Screenshots: demo orbital elements that match the frozen demo date, so Satellites shows passes
- [x] Awards test: the bare-log case resolves entities like production does

## Replace the remaining mock panels

- [x] Reminders: browser notifications before followed nets, skeds and chosen satellite passes
- [x] Contest logging: Field Day, Winter Field Day, state QSO parties, ARRL VHF and the big HF contests; exchange per
      contest, serials, dupe check, rate, band map from spots, Cabrillo export
- [x] Paper QSLs: sent and received cards, bureau or direct, postage, card scans
- [x] Station profiles: planned portable and mobile profiles from the UI
- [x] Scanner: step a rig through a memory group or a range over rigctld, stop on signal (S meter)
- [x] Satellites: Doppler tracking that retunes the rig through rigctld during a pass
- [x] Memories: write a radio's channel plan over rigctld where hamlib supports it
- [x] Digital: WSJT-X UDP link (decodes, status, logged QSOs) from WSJT-X next to the radio

## Run it

- [x] Feed health: one endpoint for every feed's last success, and a monitor on it
- [x] Adversarial audit of the whole app, then fix what holds (2026-12-08, six auditors, record in AUDIT.md)

## Waiting on something outside the code

- [x] FT8 from the Windows desktop for now: WSJT-X UDP path tested end to end
- [x] Rig control from w1giv while WSJT-X runs on the desktop (both firewall openings approved and tested)
- [ ] Shack computer: run `pi/setup.sh`, set the IC-7100's rigctld address in Rigs (needs its address and access)
- [x] QRZ XML: credentials once the subscription exists (lookups, QSL details, links live 2026-12-08)
- [x] QRZ Logbook: home book linked 2026-12-08; only QSOs from that day on go to QRZ (owner's choice)
- [x] LoTW: the new certificate from ARRL (installed 2026-12-08, valid to 2029-12-07; first upload accepted)
