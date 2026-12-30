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

The station app starts `rigctld -m <model> -r <port> -s <baud> [-c 0x<civ>]` on an address inside the computer that
changes at every start, and itself listens on all of the computer's addresses, port 4532. It passes rig commands on to
rigctld one line at a time. WSJT-X uses it as "Hamlib NET rigctl" with PTT over CAT, and the server talks to the radio
through it too: add `<station computer>:4532` as the radio's rigctld address on the **Rigs** page, so Tune, the meters,
the transmit level and the SWR guard work.

What a web browser sends closes the connection, so a web page open on the computer cannot key the radio. So do raw
radio commands (`w`, `W`, and `send_raw` in any form but the one W1GIV uses) and commands split over two lines. The
port still has no login, and any program or computer that can reach it can key the radio: keep the station computer on
your own network (on Windows, allow W1GIV Station on private networks only when the firewall asks), and never forward
port 4532 from your router. If you run rigctld yourself, with the app not managing WSJT-X, none of this protects it.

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

## Old Icoms on a CI-V bus

Icom radios from before USB (the IC-735, IC-275, IC-375, IC-475, IC-575, IC-1275, IC-R7000 and IC-R7100) can share
one CI-V interface, such as Icom's CT-17, on one serial port. The station app runs that bus and serves each radio as
its own rigctld port, so the **Rigs** page can tune it, set its mode, pick and write memories and, on the IC-R7100,
read its S-meter. Nothing on the bus can transmit: these radios have no transmit command over CI-V, and a request to
key is refused. WSJT-X runs on the main radio only.

1. Connect each radio's CI-V (REMOTE) jack to the interface. The CT-17 has four jacks and runs from 9 to 15 V DC
   (CT-17 manual). It takes the computer's data on pin 2 of its DB-25 and sends on pin 3, with ground on pin 7 (its
   schematic). Its power light shows the supply only, not the data.
2. Every radio needs its own CI-V address (the usual ones differ already: IC-735 `04`, IC-275 `10`, IC-475 `14`,
   IC-1275 `18`, IC-R7100 `34`) and the same baud rate. 1200 baud is Icom's standard for these radios. Turn CI-V
   transceive off on each one, so one radio does not follow another.
3. On **Station Computer**, under **CI-V bus**, choose the interface's serial port and the baud rate, add each radio,
   and save. Each radio gets a port from 4533 up.
4. On **Rigs**, give each radio the address the page shows (the station computer's address and that radio's port).

The page says, for each radio, whether it answers. **No answer, and no echo from the CI-V interface** means the
computer's data never reached the bus: the interface's power or its cable to the computer, not the radios (a CT-17
sends back every byte the computer writes, so its echo comes even with every radio off). **No answer**
with the echo there means that radio: its power, its jack, its address or its baud rate.

The station computer's firewall must let the server reach those ports. Allow them from the server's address only.
On the [Linux station](linux.md#who-can-reach-rigctld), a port that Docker publishes bypasses ufw, so a ufw rule does
not limit it.

## More than one radio at once

WSJT-X runs on one radio at a time today. Several radios each running WSJT-X at the same time are planned.
