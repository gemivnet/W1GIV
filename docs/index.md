---
title: "W1GIV: self-hosted ham radio station manager"
description: One web app for the whole station. Logging kept in step with LoTW, QRZ, Club Log, HamQTH and World Radio League, FT8 through WSJT-X from the browser, SSTV, awards, rigs, antennas, spots, satellites and nets. Open source, self-hosted.
hide:
  - toc
---

# W1GIV

**A self-hosted station manager for amateur radio.** Operating, logging, QSLs, awards, rigs, memories, antennas,
station profiles, spots, satellites and nets, in one web app that runs on your own server.

[Quick start](getting-started/quick-start.md){ .md-button .md-button--primary }
[Download](https://github.com/gemivnet/W1GIV/releases/latest){ .md-button }
[Source on GitHub](https://github.com/gemivnet/W1GIV){ .md-button }

**[See everything W1GIV does: the full feature list](features.md)**

![The Operate page](screenshots/web/operate.png)

## One log, kept in step everywhere

- **Every QSO you have made, split by the station location you made it from.** Moving house means a new station
  profile; the old one becomes an archive whose history stays and from which nothing new is uploaded.
- **Logbook of The World in both directions**: every accepted QSO and QSL pulled down, and anything LoTW is missing
  signed and uploaded, nightly and on demand.
- **QRZ Logbook and Club Log** kept up to date as you log, with their confirmations and matches shown next to LoTW's.
- **HamQTH** and **World Radio League** brought up to date every night.

## FT8 and FT4 from the browser

WSJT-X keeps decoding and transmitting; the Digital page does the rest. Band activity with each caller's name,
location and distance, award flags (new DXCC, new state, unconfirmed), a suggestion of who to call next and whether
they can hear you, the contact under way, and Halt TX that cancels everything planned. Nothing transmits until you
click, and calling CQ again stops when nobody is at the page.

**SSTV** is a tab of the same page: pictures received in fourteen modes and kept, one-click logging, cards over your
own photos sent only when you press Send, and the ISS on its next pass.

## The rest of the station

- **Awards**: DXCC, WAS (by band and mode), WAZ and VUCC, per station.
- **Spots and propagation**: DX cluster, POTA, RBN, solar conditions, and a map of who heard you on PSK Reporter.
- **Rigs and memories**: radios through hamlib's rigctld, CHIRP import and export.
- **Antennas**: a NanoVNA driven from the page, each scan compared with earlier ones from the same place.
- **Satellites, nets and contests**: passes with Doppler, net and hamfest lists, the contest calendar.

## Runs where you do

The server is one Docker container. A small station app on the computer beside the radio links WSJT-X, rigctld and
the sound card to it. Windows today; a headless Linux station is built and tested without a radio, not yet proven on
one.

More in the [full feature list](features.md). Open source under the AGPL-3.0. Screenshots on this site are made from invented demo data.
