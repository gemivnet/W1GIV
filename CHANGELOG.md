# w1giv

## 1.4.0

### Minor Changes

- b91439b: Docs: an All features page (w1giv.com/features/), linked from the home page and first in the menu, lists everything W1GIV does. A pull request with a new or changed feature (a minor or major changeset) must update it, or CI refuses it. Docs corrections: `SATS_ACTIVE` takes NORAD numbers, LoTW's stuck-upload check runs after 72 hours, and the security page names the one image loaded from elsewhere (a QRZ photo).
- b91439b: Digital: a contact is finished before the next call. A click while the server waits for a late answer, after reports went across, is queued until the contact ends, so their RR73 still gets your 73 and WSJT-X logs it. As a safety net, a contact they finished (their RR73, RRR or 73, reports both ways) that WSJT-X never logged is logged by the server from the messages, two periods later, unless it is held for review or was discarded. A click on the station a transmission is already going to no longer restarts it. Awards: "Confirmed by: Both" is now labelled "Either", which is what it counts; the QSO page no longer says awards count LoTW only.

## 1.3.0

### Minor Changes

- 14402a1: The sidebar shows the client (this page), server and host (each paired station app) versions at its bottom left. A page older than the server offers a reload; a station app behind the server is shown in amber, and its hover text says it updates itself once the station has been idle for 30 minutes. `/api/version` now also lists the paired station apps with their versions.

## 1.2.0

### Minor Changes

- 5f6f2a9: Digital, Looking for: "New or unconfirmed" counts a grid only when no band has it confirmed ("Unconfirmed grid: EN80"). A new last step, "Plus unconfirmed grids on this band", adds grids confirmed on other bands but not this one ("Unconfirmed grid 20m: EN80"), which otherwise neither suggest a call nor make a row worth a try.

## 1.1.0

### Minor Changes

- 057286d: CI-V bus: the station app serves old Icoms on one CI-V interface (such as a CT-17) as their own rigctld ports, set up on the Station Computer page, with each radio's answer shown. Receive and memory control only; nothing on the bus can transmit.

## 1.0.1

### Patch Changes

- 26858bd: Station pairing: the app says which name it was paired as, a station folder it cannot write is found before the code is used, and a Linux station is listed under its computer's name instead of a container id.

## 1.0.0

### Major Changes

- 77f845f: First release. W1GIV now installs and updates like a program: a server image and a headless Linux station image on
  GHCR (amd64 and arm64), a Windows installer for the station app, a setup wizard in the web app, signed release
  checksums, and documentation at w1giv.com. Before anything can transmit, the control operator warning is read and
  accepted once, a US license class keeps WSJT-X inside your privileges, and calling CQ again stops when nobody is at
  a page.
