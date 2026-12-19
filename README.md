# W1GIV

A self-hosted station manager for amateur radio: operating, logging, QSLs, awards, rigs, memories, antennas, station
profiles, spots, satellites and nets, in one web app on your own server. One log for every QSO you have made, split
by the place you made it from, kept in step with **Logbook of The World**, **QRZ Logbook**, **Club Log**, **HamQTH** and **World Radio League**. FT8 and
FT4 through **WSJT-X**, run entirely from the browser, and **SSTV** pictures received and sent.

**Documentation: [w1giv.com](https://w1giv.com)** · [Releases](https://github.com/gemivnet/W1GIV/releases) ·
[Quick start](docs/getting-started/quick-start.md)

![Operate](docs/screenshots/web/operate.png)

| | |
|---|---|
| ![Logbook](docs/screenshots/web/logbook.png) | ![Awards](docs/screenshots/web/awards.png) |
| ![QSO detail](docs/screenshots/web/qso.png) | ![Station profiles](docs/screenshots/web/stations.png) |
| ![Contest](docs/screenshots/web/contest.png) | ![QSL cards](docs/screenshots/web/qsl.png) |

More: [digital](docs/screenshots/web/digital.png), [tune](docs/screenshots/web/tune.png), [rigs](docs/screenshots/web/rigs.png),
[memories](docs/screenshots/web/memories.png), [scanner](docs/screenshots/web/scanner.png),
[antenna lab](docs/screenshots/web/antenna-lab.png), [spots](docs/screenshots/web/spots.png),
[satellites](docs/screenshots/web/satellites.png), [nets](docs/screenshots/web/nets.png), and on a phone:
[operate](docs/screenshots/web/operate-phone.png), [logbook](docs/screenshots/web/logbook-phone.png).

*Screenshots are rendered from invented demo data by `yarn screenshots` and refreshed by CI on every push.*

## Before you transmit with it

> W1GIV can key your transmitter. It answers callers, calls CQ again after a contact and tunes the radio. You are the control operator and you are responsible for every transmission (47 CFR 97.103, 97.105). Use these features only while you are at a control point, watching and able to stop the station at once. Unattended operation is automatic control, which 47 CFR 97.221 allows for FT8 only on 6 m and up, in the HF segments it lists, and elsewhere only to answer a station that is itself under local or remote control (never on the 60 m channels). Calling CQ anywhere else on HF needs you at the control point. W1GIV does not check your license class unless you set it. This software comes with no warranty of any kind, and its authors are not liable for any damage or rule violation from its use (AGPL-3.0, sections 15 and 16).
>
> W1GIV has no login. Anyone who can reach it on your network can make your station transmit. Keep it on a private network you control, never forward its port to the internet, and use a VPN for remote access.

More in [Operating safely](docs/operating/safety.md) and [Security](docs/security.md).

## Install

```sh
V=1.0.0   # the newest release
curl -fsSLO https://github.com/gemivnet/W1GIV/releases/download/v$V/compose.yaml
curl -fsSL -o .env https://github.com/gemivnet/W1GIV/releases/download/v$V/env.example
docker compose up -d      # then open http://<this computer>:8080
```

The setup wizard takes it from there. The computer beside the radio runs the station app:
[Windows installer](docs/station/windows.md) or a [headless Linux station](docs/station/linux.md) (not yet proven on
a radio).

| | |
|---|---|
| [How it works](docs/getting-started/how-it-works.md) | [What the web app does](docs/operating/features.md) |
| [Configuration](docs/configuration.md) | [Upgrading and backups](docs/upgrading.md) |
| [HTTP API](docs/reference/api.md) | [Troubleshooting](docs/troubleshooting.md) |
| [Developing and releasing](docs/developing.md) | [Contributing](CONTRIBUTING.md) |

## Licence

AGPL-3.0-only, with the TrustedQSL linking permission in [LICENSE-EXCEPTION.txt](LICENSE-EXCEPTION.txt). Third-party
licences: [Licences and credits](docs/legal.md). W1GIV is an independent project, not affiliated with or endorsed by
ARRL, QRZ.com, Club Log, HamQTH, World Radio League, the WSJT-X developers or Icom.
