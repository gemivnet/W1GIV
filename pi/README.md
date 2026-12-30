# Shack Pi kit: rigctld for W1GIV

The radios are cabled to a Raspberry Pi in the shack. The Pi runs only hamlib's `rigctld`, one per radio, listening
on the LAN. The W1GIV server connects to it over TCP to read frequency, mode, S meter, power and SWR, and to tune.
Nothing else from W1GIV runs on the Pi.

```
radio --USB--> Raspberry Pi (rigctld :4532) <--TCP, LAN-- W1GIV server (rigs feature)
```

## First setup: the IC-7100 on one USB cable

The IC-7100's single USB cable carries both CAT (CI-V) and audio. On the Pi it shows up as two devices:

| | what | on the Pi |
|---|---|---|
| CAT | Silicon Labs CP210x USB serial bridge | `/dev/serial/by-id/usb-Silicon_Labs_CP210x_..._if00-port0` (name varies; it contains `CP210`) |
| Audio | TI PCM2901/PCM2903 "USB Audio CODEC" | ALSA card `CODEC`, e.g. `hw:CARD=CODEC,DEV=0` |

hamlib settings: model **3070** (IC-7100), **19200** baud, CI-V address **0x88**.

### 1. Check the radio's menu

`MENU` > `SET` > `Connectors` > `CI-V`:

| item | set to | why |
|---|---|---|
| CI-V Address | `88h` (default) | must match `-c 0x88` |
| CI-V USB Port | `Unlink from [REMOTE]` | gives the USB port its own baud rate |
| CI-V USB Baud Rate | `19200` | must match `-s 19200` (Auto also works once a program has talked to it, a fixed value is safer) |
| CI-V USB Echo Back | `OFF` | hamlib copes with echo on recent versions, but OFF is the safe setting |
| CI-V Transceive | `OFF` or `ON` | OFF keeps unsolicited frames off the line; rigctld polls anyway |

For digital modes on the same cable also check `MENU` > `SET` > `Connectors`: `USB AF Output Level`,
`USB MOD Level`, `DATA OFF MOD` / `DATA MOD` = `USB`, and `USB SEND` / `USB Keying` = `OFF` unless a program keys
through RTS/DTR.

### 2. Run the setup script

Copy this folder to the Pi (Raspberry Pi OS Bookworm or any Debian), plug in the IC-7100, turn it on, then:

```sh
./setup.sh --list                     # shows serial devices and USB audio codecs, changes nothing
cp rigs.conf.example rigs.conf        # the IC-7100 line is already there (device auto:CP210x)
sudo ./setup.sh
```

The script is idempotent: run it again after any change. It

1. installs `libhamlib-utils` (rigctld, rigctl) and `alsa-utils` if they are missing,
2. lists `/dev/serial/by-id/*` and the USB audio codec cards with their ALSA names,
3. writes one systemd unit per line of `rigs.conf`, `rigctld-<name>.service`, running
   `rigctld -m <model> -r /dev/serial/by-id/... -s <baud> -c <civ> -T 0.0.0.0 -t <port>` as a dynamic user in the
   `dialout` group, restarting every 10 s while the radio is off (its USB port only exists while it is on),
4. removes units it made earlier for radios no longer in `rigs.conf`,
5. checks each one with `rigctl -m 2 -r 127.0.0.1:<port> f` and prints the Pi's addresses.

Firewall: rigctld has no login, so anyone who can reach the port can tune the radio. Keep it on the house LAN. With
ufw installed, `sudo ALLOW_FROM=<W1GIV server IP> ./setup.sh` opens the ports to that address only.

Nothing filters what this rigctld is sent. Run no web browser on the Pi: a web page could send it rig commands. Hamlib
older than 4.7.2 has known holes, so let only the server reach the ports.

### 3. Tell W1GIV where the Pi is

In W1GIV, Rigs > IC-7100 > Edit: control `rigctld`, address `<pi address>:4532`. The rig turns green and shows the
live frequency within a second or two. While the address is empty the screen says "Set the Pi address"; while the Pi
does not answer it says "Offline" with the reason (connection refused, timeout).

The same through the API: `PUT /api/rigs/<id>` with `{"rigctld": "<pi address>:4532"}`.

Test from any machine with hamlib: `rigctl -m 2 -r <pi address>:4532 f` prints the frequency.

### Audio (not streamed yet)

W1GIV does not move audio yet. The codec is there for a program running on the Pi itself:

- **WSJT-X on the Pi**: Settings > Radio: Rig `Hamlib NET rigctl`, Network Server `127.0.0.1:4532`, PTT method
  `CAT`. Settings > Audio: Input and Output `plughw:CARD=CODEC,DEV=0` (the name `setup.sh --list` printed). rigctld
  serves several clients at once, so W1GIV and WSJT-X can both use it.
- **A later streaming relay** (for the Digital screen or remote operating) would capture from and play to the same
  ALSA device. The hook: audio device = `hw:CARD=CODEC,DEV=0` (48 kHz, 16-bit, mono or stereo; use `plughw:` for
  other rates). If a second USB codec is ever added, ALSA names it `CODEC_1`; `setup.sh --list` shows which is which.

## Other radios

| radio | hamlib model | CI-V address (default) | baud | notes |
|---|---|---|---|---|
| Icom IC-7100 | 3070 | 0x88 | 19200 (USB) | built-in USB, see above |
| Icom IC-7300 / IC-9700 / IC-705 | 3073 / 3081 / 3085 | 0x94 / 0xA2 / 0xA4 | 19200 or 115200 (USB) | built-in USB, same as the IC-7100 |
| older Icom with a CI-V jack | `rigctl -l \| grep -i icom` | the driver's default, or the radio's menu | usually 1200 | needs a level converter (CT-17 or a USB CI-V cable); some use the old 4-byte frequency format, which hamlib handles |
| any radio without CAT | | | | manual in W1GIV, logged by name |

Sources: hamlib `riglist.h` (model numbers) and each driver's `priv_caps` default address. The 1200 baud figure is
what 1980s Icoms run on CI-V by default; hamlib allows up to 9600, and some units have an internal option for
a faster rate. If one does not answer at 1200, check its manual and any address change made by a previous owner
(the address is set by internal jumpers or a menu on some of them). None of these older radios report S meter,
power or SWR over CI-V, so W1GIV shows only frequency and mode for them.

**One bus or one cable each.** CI-V is a shared bus, but each `rigctld` opens its serial port exclusively, so two
radios on one CT-17 cannot both be served at once. Two options:

- *Recommended*: one USB CI-V cable per radio. Each gets its own `/dev/serial/by-id/` path and its own rigctld and
  port, all running together. Prefer FTDI-based cables: they carry a serial number, so the by-id names differ. Cheap
  CH340 cables often have identical by-id names; use `/dev/serial/by-path/...` (the physical USB socket) for those.
- *One shared bus*: give the radios the same device in `rigs.conf`. `setup.sh` adds `Conflicts=` between their units
  and enables only the first; `sudo systemctl start rigctld-ic475h` switches to another (stopping the one running).

Until a radio is cabled, keep it in the W1GIV inventory as `manual` (or `rigctld` with no address).
