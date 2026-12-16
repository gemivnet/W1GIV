# w1giv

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
