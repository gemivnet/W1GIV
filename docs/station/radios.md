---
description: Connect a radio to the W1GIV station computer through hamlib's rigctld, with the IC-7100 as the worked example.
---

# Radios

W1GIV reaches the radio through hamlib's `rigctld`, so any radio hamlib supports for CAT can work. On the server's
**Station Computer** page, choose:

| Setting | What it is |
|---|---|
| Radio model | hamlib's model number (the list comes from the station's own `rigctld -l`) |
| Serial port | the radio's USB serial port, as the station computer reports it |
| Baud rate | the radio's CAT speed; it must match the radio's menu |
| CI-V address | Icom only, in hex (`88` for the IC-7100) |
| Sound devices | the radio's USB audio codec, for input and output |

The station app starts `rigctld -m <model> -r <port> -s <baud> [-c 0x<civ>] -T 0.0.0.0 -t 4532`, and WSJT-X uses it as
"Hamlib NET rigctl" with PTT over CAT. rigctld listens on all of the station computer's addresses, port 4532, because
the server talks to the radio through it too: add `<station computer>:4532` as the radio's rigctld address on the
**Rigs** page, so Tune, the meters, the transmit level and the SWR guard work. rigctld has no login and can key the
radio: keep the station computer on your own network (on Windows, allow rigctld on private networks only when the
firewall asks), and never forward port 4532 from your router.

## Worked example: Icom IC-7100

One USB cable carries both CAT and audio. It shows up as a Silicon Labs CP210x serial port and a TI "USB Audio CODEC".
hamlib model **3070**, **19200** baud, CI-V address **88**.

On the radio, `MENU` > `SET` > `Connectors` > `CI-V`:

| Item | Set to | Why |
|---|---|---|
| CI-V Address | `88h` (the default) | must match the CI-V address above |
| CI-V USB Port | `Unlink from [REMOTE]` | gives the USB port its own baud rate |
| CI-V USB Baud Rate | `19200` | must match the baud rate above |
| CI-V USB Echo Back | `OFF` | the safe setting |

For digital modes over the same cable, in `MENU` > `SET` > `Connectors`: `DATA MOD` = `USB` (the modulation input in
data mode). W1GIV sets WSJT-X to Data mode, so the radio uses its USB-D filter and that input.

You do not set the transmit audio level by hand: while WSJT-X transmits, the server reads the radio's ALC and power,
and the station app raises or lowers the playback volume of the radio's sound device to keep ALC at or near zero
(ALC action distorts a digital signal and spreads it onto its neighbours).

## More than one radio

One radio at a time is supported today. Several radios on one CI-V bus, and several stations running at once, are
planned.
