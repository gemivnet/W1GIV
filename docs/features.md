---
title: "All features"
description: Everything W1GIV does, as a list. Logging kept in step with LoTW, QRZ Logbook, Club Log, HamQTH and World Radio League; FT8 and FT4 through WSJT-X from the browser; SSTV pictures received and sent; DXCC, WAS, WAZ and VUCC awards; radios through hamlib rigctld; CHIRP memories; a scanner; SWR and noise checks; a NanoVNA; satellites with Doppler tracking; nets, contests with Cabrillo, spots and the Part 97 rules.
---

# All features

Everything W1GIV does, in one list. W1GIV is a free, open-source (AGPL-3.0), self-hosted station manager for amateur
radio: a web app on your own server, and a small station app on the computer beside the radio. How each part works is
in the rest of these docs; [What the web app does](operating/features.md) walks through it page by page.

Each new or changed feature is added here in the same change that makes it.

**On this page:** [FT8 and WSJT-X](#ft8-ft4-and-digital-modes-through-wsjt-x) · [SSTV](#sstv) ·
[Logbook](#logbook) · [Station locations](#station-locations-profiles) · [LoTW](#logbook-of-the-world-lotw) ·
[QRZ Logbook](#qrz-logbook) · [Club Log](#club-log) · [HamQTH](#hamqth) · [World Radio League](#world-radio-league) · [QSL cards](#paper-qsl-cards) · [Lookup](#callsign-lookup) ·
[DXCC](#dxcc-entities-and-zones) · [Awards](#awards) · [Map](#map) · [Radios](#radios) ·
[Memories and CHIRP](#memories-and-chirp) · [Scanner](#scanner) · [Tune and SWR](#tune-and-swr) · [Noise](#noise) ·
[Antennas and NanoVNA](#antennas-and-the-nanovna) · [Performance](#station-performance) ·
[Station computer](#the-station-computer) · [CI-V bus](#old-icoms-on-a-ci-v-bus) ·
[Remote rigs](#remote-rigs-on-a-raspberry-pi) · [Operate](#operate-page) · [Spots](#spots-and-propagation) ·
[Satellites](#satellites) · [Nets](#nets-skeds-and-hamfests) · [Contests](#contests) · [Part 97](#part-97-rules) ·
[Reminders](#reminders-and-notifications) · [Web app](#the-web-app) · [Setup](#setup-and-settings) · [Running it](#running-it) · [Security](#security) ·
[Releases](#releases-and-open-source)

## FT8, FT4 and digital modes through WSJT-X

WSJT-X keeps decoding and transmitting; the Digital page in the browser does everything else.

- **WSJT-X (and JTDX) over the UDP reporting link**
    - Listens on UDP port 2237 by default; the port is set with `W1GIV_WSJTX_PORT`, and `off` or `0` turns the link off.
    - Speaks the WSJT-X UDP protocol (Qt QDataStream, schema 2): reads Heartbeat, Status, Decode, Clear, Close, Logged
      ADIF and WSPR Decode; sends Reply, Halt Tx, Free Text, Replay, Clear, Location, Switch Configuration and
      Configure.
    - Only trusted networks may talk to it: loopback and the private IPv4 ranges by default, or the list in
      `W1GIV_WSJTX_ALLOW` (addresses or CIDRs, `!` to exclude one). Everything else is dropped unread.
    - When two computers send as WSJT-X, Enable Tx and the tuner are not pressed, a CQ run ends and nothing is reported to
      PSK Reporter, unless each is named by its own address in `W1GIV_WSJTX_ALLOW`. Halt goes to every address and port heard
      in the last 10 minutes, 256 at most, and says so when there were more.
    - An answer that comes after the last allowed call is replied to only while somebody is there: a click here or
      Enable Tx pressed in WSJT-X in the last 10 minutes, or a page in use in the last 5; otherwise it is listed, and one
      click goes on.
    - Up to 8 WSJT-X instances at once (at most 4 per address), each tied to the address it was first heard from, with a
      selector on the page when more than one is linked.
    - Until WSJT-X is heard, the page shows the exact settings to enter (UDP server address, port, Accept UDP requests).
    - An instance counts as online for 60 seconds after its last packet and is forgotten after 10 minutes of silence;
      WSJT-X is asked to replay its band activity when it first appears, so the page is never empty.
- **Eight modes from the page**: FT8, FT4, WSPR, JT65, JT9, Q65, FST4 and MSK144.

### Band activity

- **Decodes grouped by period**
    - The last four periods on this band, newest first, with your own transmissions in their slot; a band change
      starts the list afresh.
    - Each caller's first name, location and distance from your grid, looked up in the background and cached.
    - Rows sorted by worth: calls to you, then must, worth a try, plain, skip and busy, then by the chance of an
      answer, then by audio frequency.
    - The list holds still: it is sorted once, when a period's first decodes come in, and no row changes place until the
      next period. Late decodes go under their period, your own transmission is named in the newest header, and when
      something is added above the row under the pointer the page scrolls by as much.
    - One line per station, all the same height (two-line cards on a phone).
    - Colours: light red for calls to you, blue for must; everything else is plain, and a tail-end carries a "Tail" tag.
    - Signal bars, 1 to 4, beside each dB figure: a bar is added at -14, -9 and -2 dB.
- **Dupes never listed**: a station already in the log on this band in a data mode (FT8 and FT4 count together) is
  left out of the list, the passband and the Calling you bar, whatever the filters, calls to you included, when it is
  where it was worked: its grid now (as sent, else the last one it sent) matches the logged one, or either is unknown.
  A /M, /MM, /AM or /P call counts only with its suffix and from the same grid; a POTA activator (CQ POTA, or spotted on
  POTA) always shows. One worked from another grid is a normal row, not grey. The grid "now" is the one in the message,
  else one the station sent in the last 3 hours.
- **No calls from randoms**: a station that could send a grid (a standard call, not a special event, compound or /M
  call), sent none in the message, and was heard with none in the last 3 hours, is not listed when it calls you, calls
  CQ or ends a contact with someone (no tail-ending it), is left out of the Calling you bar and Call next, and is never
  answered by itself. Its other rows still show, and the station you are working always does.
- **Calling you bar**: every station that called you on this band in the last 10 minutes, with SNR and age, in a
  fixed-height bar that stays put while the list scrolls. A click answers. Nobody in it changes place while the pointer
  is over it, and the station called next is named there.
    - A station that answers your CQ without ever having sent a grid is there in gray, marked "no grid sent". A click
      answers it; nothing answers it by itself.
- **Click to answer**
    - A click anywhere on the row of a CQ or a call to you answers it, the way a double-click in WSJT-X would. The
      magnifying glass at its left end looks the station up.
    - A press counts for the station that was under the pointer when the button went down, whatever the list does before
      it comes up. For 0.3 s after a new period has come in a press sends nothing and says so.
      So does one let go away from the row, and a finger held for more than 0.7 s. A tap that stops a scrolling page
      answers nobody.
    - The row shows the seconds left to answer in this slot, or "answer next" when it is too late.
    - An answer more than a third of the way into the slot waits for the next one (a late start is allowed up to 1.5 s
      on FT8 and 0.75 s on FT4), and the page says so.
- **A record of every press** (Rust server): the station a click named and what came of it, presses that sent nothing and
  why, every Halt with what sent it and what was on the air, and every notice are kept in the log database, in the table
  `digital_actions`. It stays on your server.
- **Tail-end calls**: a station that sends RR73 or 73 to someone else, and has sent its grid on the air, is offered as
  "call next" for 75 seconds (hidden with Hide tailing on).
- **Call when free**: a CQ station that started working someone else shows "working K1ABC" and a click queues it.
- **Directed CQs**
    - CQs not meant for you are greyed with a chip such as "CQ DX only": continent calls (CQ AS), CQ DX from your own
      country, contest words (TEST, WW, RU, FD, SS, NAQP, WPX and others) and prefix calls that do not match you.
    - POTA, SOTA, WWFF, IOTA, QRP, BOTA and LOTA CQs stay open to everyone.
- **Message parsing**: hashed calls in angle brackets, Fox and Hound multi-stream messages, R-grid replies, directed-CQ
  words, and RR73 (which looks like a grid square).
- **Row chips**: at most two per row, the chance of an answer (with "heard you" when the station reported your signal)
  and one reason; the tooltip lists the rest.
- **Award flags on rows**: New DXCC, New CQ zone, New state, New grid, New DXCC on this band, Unconfirmed DXCC,
  Unconfirmed state, Unconfirmed grid, and "no LoTW" for a station that never uploads.
    - Unconfirmed means LoTW and QRZ have not both confirmed it, and the chip names which is missing.
    - An unconfirmed grid is one no band has confirmed; a grid confirmed on another band but not this one has its own
      flag.
    - 60 m counts for no DXCC or WAS.
- **Filters**
    - Callable only: CQs from stations not yet worked on this band, calls to you, tail-ends and contacts to pick back up.
    - Looking for, five steps, each including the one before: Anyone; New or unconfirmed; Plus new grids; Plus new grids
      on this band; Plus unconfirmed grids on this band. It also steers who is suggested and which sounds play.
    - Hide tailing: hides the 73 and RR73 rows of other people's contacts.
    - Hide long shots: hides stations with under a 25% chance of an answer, or with no chance yet and copied below -17
      dB; calls to you, the station you are calling and a new DXCC, zone or state always show.
    - A count of the decodes the filters hide; every filter is remembered in the browser.
- **Phone layout**: rows become two-line cards that answer when tapped, a small button opens QRZ.com, and the operating
  bar moves to the bottom of the screen.
- **Keyboard**: Up and Down move through answerable rows, Enter calls the marked one, Esc halts TX, `?` shows the
  shortcuts. Calling CQ is a click only, and a held-down Enter is ignored.

### Who to call next (advice only)

- **Call next line**: one line above the list names the station most worth calling, why, and a Call button. Nothing is
  sent until you click.
    - A station calling you comes first; a new DXCC, CQ zone or state next, however unlikely; otherwise an award with
      real evidence beats the rest.
    - Never suggested during a contact; skips dupes, stations logged on the band, ones worked there in CW or phone only
      unless they call you, a
      station unanswered for 20 minutes, and one missed 4 or more times in a day.
- **Tiers**: must, worth a try, plain or skip for every station.
- **Chance of an answer**: a small logistic model refit from your own last 1000 ended calls, shown to the nearest 5%
  (5 to 80%).
    - Uses how well you copy them, whether they heard you, your recent answer rate on the band, calls missed today,
      others calling them and the band's answer rate.
    - The tooltip explains the basis, and the model checks its own record.
    - From 300 ended calls on it is averaged with a second model, a random forest of 300 trees grown from your last
      3000 calls: signal, distance, position, hour, who they are talking to, how busy they are, who hears you on PSK
      Reporter, and more. This session shows how both did on the calls since, so you can see whether it helps.
- **Who hears you**: from PSK Reporter reports of your signal in the last hour, the station answering you, a station in
  your grid square hearing you, or receivers within 250 miles of them in the last 30 minutes. No evidence is shown as unknown, never as no.
- **Power to try**: a suggestion from how strongly stations just reported you (0.84 dB per dB of power), in steps of 5
  to 100 W, up to 50 W or the most the radio ran cleanly on that band this month, whichever is more; on 40 to 10 m,
  and a fixed 30 W on 80 m. It sets nothing until you click.
- **Which band now**: each band in the band list carries a hint from the last hour, such as "3 hear you, you hear 40,
  farthest 1,200 miles".
- **Quiet transmit offsets**: up to three clear spots in the 400 to 2600 Hz passband, at least 150 Hz apart, from the
  widest gaps between recent decodes.
- **Missed in the last 24 h**: needed stations decoded at least twice and not worked on that band, with their entity, award
  reason, times heard, whether they heard you and the hours they usually show up (once seen on 3 days or more).
- **This session**: QSOs (a session ends after 2 hours without activity), QSOs per hour (after 10 minutes), new DXCC and
  states, stations called and how many never answered, the overall answer rate (tail-ends counted apart), and the last 6
  calls with outcomes.

### The contact under way

- **Contact strip**: the station, a five-step tracker (Call, Report, R-report, RR73, 73), tries left and a plain-words
  line saying what is happening and what comes next.
- **Stalled contacts**
    - A contact that goes quiet shows what was last heard, with "Pick it back up" (answer their latest message again)
      and "Let it go".
    - When they keep sending their R-report after your RR73, the strip says "still needs your RR73".
- **Log it by hand**: when both reports went across but the contact is not in the log, one button logs it from the
  saved messages (FT4 as MFSK with submode FT4).
- **Why a try failed**: after an unanswered call, a line says why when it is known: they were working someone else, went
  back to CQ, did not copy you, the radio put out 0 W, SWR was high, or the transmission was cut short. Otherwise it
  says not known.
- **Tail-end tracking**: calls made as another contact ended are tagged and counted apart in the answer rates.

### Calling CQ

- **Call CQ from the browser**: sends "CQ CALL GRID" (13 characters at most, "CQ CALL" when the grid will not fit),
  answers the first station that replies, and, with the station app running, calls CQ again after each contact until
  Stop CQ. Without the station app, Enable Tx is clicked in WSJT-X by hand and the run ends after one contact.
    - The first station to open a contact in a period gets a report, as WSJT-X's Call 1st would, unless it was logged on
      this band in the last 10 minutes, is a dupe (worked on this band from where it is now) or a random with no known
      grid (see Band activity).
    - When two reports in a row to a caller go unheard and another station calls you, the newest caller is answered; the
      station left is still answered with RR73 when its R-report comes within 5 minutes and nothing else is under way.
    - Callers already waiting when a contact ends are answered, strongest first, before the next CQ; never a dupe or a
      random.
    - With the station app, the transmit offset moves to the clearest spot before a CQ, unless the current one is
      already clear.
    - The next CQ or answer waits for the right phase of the slot, so a transmission never starts mid-slot.
    - With the station app, it starts with the next period: the app ticks WSJT-X's Tx even or odd to suit. Pressed
      during a transmission, it waits for that one to end.
- **CQ ends by itself**: when WSJT-X goes quiet for 60 seconds, the radio is tuned elsewhere or the mode changes,
  transmit did not come on or was turned off in WSJT-X, WSJT-X's watchdog fires, a contact stops halfway for 6 periods,
  or you click a station yourself.
- **Someone must be at a page**: a CQ run needs a W1GIV page that is visible and was used in the last 10 minutes. After
  150 seconds without one the run ends and a CQ already enabled is halted.
    - The first Call CQ from each browser asks you to promise to stay at the page.
- **Stop CQ**: stops now, or lets the contact under way finish and says whose.
- **Resume after a WSJT-X restart**: a CQ that was running when WSJT-X was restarted for lost transmit audio resumes on
  the same band within 3 minutes.

### Answering, tries and queueing

- **Tries before giving up**: a station that does not answer is called a set number of times (0 to 20, 0 means keep
  calling), then Enable Tx is turned off. Messages after they answer have their own Repeats setting.
- **Reply after the last allowed call**: if the station answers after your last try, the server replies so WSJT-X moves
  on, at most 4 times for one station.
- **Late answers**: a station you called in the last 5 minutes that answers after you gave up or moved on is answered,
  unless you are mid-contact or pressed Halt.
- **Stops calling a station that went to someone else**: Enable Tx is turned off, the page names who they are working,
  and they are queued for when they are free.
- **RR73 ends the contact**: once your RR73 is out, a new caller is answered and a click goes at once, without waiting for
  their 73.
- **RR73 once more when it was missed**: a station that sends its R-report again after your RR73 gets it one more time by
  itself, never a third, and not after Halt or once you have moved on.
- **Queue next**: a station clicked during your contact, or while it works someone else, is called once both are over.
    - One queued at a time, the newest click wins; a busy station is waited on for 3 minutes; a queued call lasts at most
      15 minutes.
    - Cancel on the page, Halt or a band change removes it.
- **Slip guard**: during a contact a click on another station needs a second click within 4 seconds; two clicks within
  400 ms count as one; clicks within about 300 ms of the rows moving are ignored.
- **Mid-contact guard**: nothing answers another station while your report or RR73 is going out or is next (WSJT-X
  would restart that transmission with the new message), or while the server waits for a late answer after reports
  went across; the click is queued, and the contact is finished first.
- **No restart of your own transmission**: a click on the station a transmission is already going to sends nothing.
- **Answers on a clear spot**: with the station app running and Hold Tx Freq ticked, an answer goes out on a clear
  spot chosen for that slot, off the answered station's frequency.

### Safety

- **Halt TX**: always enabled, also on Esc. Halts every linked WSJT-X and clears everything planned (queued answer, next
  CQ, auto-tune, power boost), and sends Halt again at 400 and 1200 ms if WSJT-X still reports transmitting. Works the
  same while WSJT-X is closed or restarting: a CQ planned for its return is dropped. Also ends CW the radio's keyer is
  still sending, and a tune, a sweep or the tuner.
  Enable Tx that comes on within 5 seconds after a stop, because the press was still on its way, is turned off again.
  A server clock set back by more than 2 seconds halts everything too.
- **Stop auto TX**: turns WSJT-X's auto TX off without cutting a transmission under way.
- **License class privileges** (set in the setup wizard, Settings or `W1GIV_LICENSE_CLASS`: US Technician, General,
  Advanced or Extra; nothing is checked while it is unset): Enable Tx is turned off outside your class's data segments
  (47 CFR 97.301, 97.305(c)), and a transmission that starts or moves outside them is halted.
  A class that cannot be read stops every transmission.
- **No repeater shift on a data transmission**: while Enable Tx is on, the radio's repeater shift is read (every 15 s);
  a DUP+ or DUP- left from a repeater or memory channel turns Enable Tx off, halts a transmission that starts with it,
  and is set back to simplex.
- **60 m rules**: outside the 5351.5 to 5366.5 kHz segment and the 5332, 5348, 5373 and 5405 kHz channels, or with a
  power that cannot be read, Enable Tx is turned off; a radio set over the 9.15 W ERP limit is turned down; a
  transmission whose forward power reads over 1.1 times the limit twice is halted; antenna gain set with
  `W1GIV_60M_GAIN_DBD`.
- **SWR guard**: SWR, forward power and ALC read once a second during every transmission; a warning at SWR 2 and Halt
  at 3 on two readings in a row, both settable on the page.
- **Stale-call guard**: an R-report, RR73 or 73 to a station that was not decoded calling you on this band in the last
  10 minutes, or a report to one not decoded on the band at all, is halted as it starts (once the server has watched
  the band for 2 minutes).
- **Transmit hold during radio jobs**: while a scan, noise scan, tune carrier, tuner, memory read or write, or the
  NanoVNA has the radio, Enable Tx is off and nothing can be answered or called.
- **Radio tuned elsewhere**: if the radio's dial moves under WSJT-X, transmitting stops and nothing planned goes out.
- **Orphaned transmission**: if WSJT-X goes silent mid-transmission, the radio is put back to receive through rigctld.
- **Dead audio**: two transmissions in a row with 0 W out stop the station, have the station app restart WSJT-X, and
  resume a CQ that was running.
- **Stalled audio**: no decodes for 3 periods while online shows a notice suggesting a WSJT-X restart.
- **Silent sound card**: when the station app's receive audio meter has also had no audio for 30 seconds while it keeps
  reporting, that notice says the radio's sound card has stopped and to turn the radio off and on instead, since a
  WSJT-X restart cannot help then.
- **Sound card restarted by itself** (Windows station app, after a one-time `allow-sound-card-restart.ps1` run as
  administrator with the radio on): no receive audio block for 45 seconds with the radio connected halts WSJT-X,
  confirms the radio reads receive, closes WSJT-X, restarts the radio's USB sound card and starts WSJT-X again. The
  restart is a scheduled task that runs `pnputil /restart-device` on the one USB device chosen at setup (vendor 08BB by
  default, the Texas Instruments codec in Icom and many other radios); only an administrator can change it, and the app,
  which runs without administrator rights, can only start it and read its result. While it runs the app keys nothing
  and its rigctld port is closed. Reported done only once audio comes again. Never while keyed or sending a picture; at
  most every 10 minutes and 3 times an hour, then it asks for the radio to be turned off and on. Each dropout is kept in
  the server's events with the end, band, power and SWR of the last transmission.
- **Receive audio meter**: the radio's receive audio level beside WSJT-X's status on Digital, from the station app, every
  2 seconds; it turns red and says how long when the sound card sends nothing. A dot in the top bar of every page does
  the same (green, or red with "No RX audio"), and shows nothing while the radio is off.
- **What the server did**: the last 20 actions (stopped calling, SWR, power changes, queued stations) listed on the page.

### Power, drive and receive

- **More power for a repeated report** (on by default): when a station has not copied your report, the power doubles,
  up to 50 W, for the repeat and goes back when the contact ends; 40 to 10 m only, never 60 m, skipped at the SWR
  warning level.
- **Automatic transmit drive** (with the station app): the radio's USB audio playback level is nudged down when ALC is
  above 0.3 and up a little when there is no ALC and output is under 80% of the power set, judged on the median of at
  least three once-a-second readings from 4 s into the transmission, so one spike changes nothing, and changed at most
  once per transmission. The level each band ended at is remembered, also over a restart, and set again when WSJT-X
  moves to that band.
- **Receive filter kept at 3 kHz**: while WSJT-X runs FT8 or FT4 in PKTUSB, a filter under 2800 Hz is set back to 3000
  Hz.
- **Meters**: watts out, SWR, ALC and drive for the transmission under way or the last one.
- **Every transmission recorded**: band, frequency, mode, message, power set, and median forward power, SWR and ALC.

### Logging digital contacts

- **Automatic logging**: every QSO WSJT-X logs lands in the right station's log with the active rig, then goes on to
  LoTW, QRZ and Club Log.
- **Measured power in the log**: the median forward power measured over your transmissions to that station, or the
  power set when there is no reading.
- **Grid filled in**: a contact logged without the other station's grid gets the one they last sent on the air in
  the 3 hours before, on any band; a mobile profile also gets its current state, county and grid.
- **Wait for their 73**: after your RR73 a contact is held until they send 73 (logged by itself if it comes within 10
  minutes); Log anyway and Discard on the page.
- **No duplicates**: a repeated 73 that makes WSJT-X log the same contact twice is logged once.
- **Finished contacts always logged**: a contact they finished (their RR73, RRR or 73, reports exchanged both ways)
  that WSJT-X did not log within two periods is logged by the server from the saved messages, once, unless it is held
  for review or you discarded it.
- **Held for review**: contacts from a station never decoded calling you, or that no live station profile takes, are
  held with the reason and Log anyway, Discard and Retry.
- **Never lost when the log is busy**: a contact the database cannot take (full disk, another program writing) is kept in
  memory and in an ADIF file and retried every 2 seconds, also after a restart.
- **Recent contacts**: the last 5 QSOs of any mode, with RST, power and antenna.
- **Confirmations on screen**: TX on and off, each transmission and each QSO logged.

### Sounds and notifications

- **Five sounds, each with its own switch**: someone calls you, a new DXCC, CQ zone or state, a new or unconfirmed grid,
  QSO logged, and TX stopped on a problem; a volume control and a preview of each.
- **Sounds only for stations you can call**: they follow the filters, stay silent for a station busy with someone else,
  only the big ones sound during a contact, an unconfirmed grid alone rings nothing, and each station is announced once.
- **Browser notifications** for the same events while you are on another tab.
- **Tab title** shows who is waiting, such as "(2) K1ABC calling and 1 more".

### Advanced view and WSJT-X controls

- **Simple and Advanced views**, remembered in the browser. Advanced adds the passband, UTC, DT and Hz columns, full
  status, every WSJT-X control, a mode guide and decode history.
- **Passband graph**: the last four periods across 0 to 3000 Hz with RX and TX markers, your transmissions, quiet spots
  and decodes coloured by strength and need; click a decode to answer, an empty spot to set the Rx offset.
- **Operating bar**: mode, band, dial frequency, a period clock (seconds left, 1st or 2nd period, TX), tries, power in
  watts, Call CQ and Halt TX, always on screen.
- **Band list tunes the radio**: picking a band tunes the active radio to the mode's dial frequency in PKTUSB (FT8: 160
  m to 70 cm; FT4, WSPR, JT65 and JT9 their own lists).
- **Every setting the UDP link allows**
    - Submodes (Q65 A to E, JT65 A to C, JT9 A to H), T/R periods (Q65 15 s to 300 s, FST4 15 s to 30 min, MSK144 5 to
      30 s), frequency tolerance (1 to 1000 Hz) and fast mode (JT9, MSK144); JT4 and FST4W settings too when WSJT-X is
      already in those modes.
    - Rx offset, a call and grid to work with standard messages generated, and quick free texts (TNX 73 GL, TU 73 GL,
      PSE AGN, QRZ? and more).
    - Replay, clear band activity, set the grid for the session (portable operation), switch WSJT-X configuration.
- **Mode guide**: period, bandwidth, sensitivity, dial frequencies and the standard exchange for each mode.
- **Spot me**: one spot of your signal to the DX cluster, at most once per band every 15 minutes, with whether the
  cluster echoed it.
- **Decode history search**: every saved decode searchable by call or text.
- **Every decode kept**: all decoded messages are stored for good, so who called whom can always be looked up.

### PSK Reporter

- **Heard by**: PSK Reporter receivers that decoded you on this band and mode in the last 30 minutes, with count,
  median and best SNR, the farthest distance, a map and the five farthest receivers.
- **Reports polled and stored**: one PSK Reporter query every 5 minutes (their limit), your own reports every 10, kept
  for good. `W1GIV_PSK=off` turns it off.
- **Live MQTT feed**: reports of your call within seconds, and of senders in your grid square on FT8 and FT4 for
  comparisons (`W1GIV_PSK_MQTT=off`, `W1GIV_PSK_NEIGHBOURS=off`).
- **Report what you decode** (off on a new server; a server that already had a log starts with it on): spots of what WSJT-X decodes are sent to PSK Reporter over IPFIX (UDP
  4739) with your call, grid and antenna, batched at most every 5 minutes.
- **LoTW user list** (`W1GIV_LOTW_USERS=off` turns it off): ARRL's public LoTW activity list is fetched weekly, so a station that never uploads, or has not for a
  year, is flagged and an unconfirmed contact with it is not counted as a reason to call.

## SSTV

A tab of the Digital page. The server decodes and encodes the pictures itself; the station app streams the radio's
receive audio to it and plays a picture into the radio's sound card. No SSTV program is needed on the station computer.

- **Switch to SSTV** halts WSJT-X if it is transmitting, holds it (Enable Tx is turned straight off again while SSTV is
  on) and tunes the band's SSTV frequency in USB data: 3.845, 7.171, 14.230, 21.340 or 28.680 MHz, the ARRL band
  plan's. **Back to FT8** puts the radio's frequency and mode back and lets WSJT-X go. Nothing changes before the button
  is pressed, and SSTV stays on across a server restart. Tune and SWR still work while it is on.
- **Fourteen modes received**: Robot 36 and 72, Martin 1 and 2, Scottie 1, 2 and DX, PD 50, 90, 120, 160, 180, 240 and
  290, told apart by the VIS header (timings from JL Barber's Dayton paper, 2000).
- **Pictures that hold together**: the start of each line is found from its sync pulse, and the line rate is fitted
  across the picture, so a sound card whose clock is off by a fraction of a percent does not slant it. A sender up to
  about 120 Hz off frequency is measured and followed.
- **The picture coming in**, line by line on the page, with its mode and how far off frequency the sender is.
- **Every picture kept**, received and sent, in the database. A picture cut off partway is kept and marked partial
  (8 seconds without a sync line ends it). Received pictures stop being saved, with a notice on the page, while the
  disk with the log has under 1 GB free.
- **The sender's call**: the FSK ID MMSSTV and QSSTV send after a picture (6-bit characters at 45.45 baud, checksum
  checked) is read and shown with the picture.
- **Log from a picture**: one click opens the call (from the FSK ID), the reports (595 by default) and Log; the contact
  goes in as mode SSTV at the time and frequency the picture came in, and the picture links to it.
- **Reply** sets up a reply card to that station, in the received picture's mode when it is one that can be sent, else
  Scottie 1. A mode menu overrides it.
- **Cards to send**: CQ, Reply and 73 cards with your call, their call, the report and your grid square, over a photo you
  upload (JPEG, PNG, WebP or GIF, up to 8 MB) or a plain background; each of the three lines can be edited.
- **Send** asks first, then keys the radio through the station app at the power the radio is set to, the same as FT8;
  the audio is set to WSJT-X's own output level (its Pwr slider). The picture ends with your call as an FSK ID. Modes
  sent: Robot 36 and 72, Martin 1 and 2, Scottie 1 and 2, PD 50 to PD 180; Scottie DX, PD 240 and PD 290 (over three
  minutes) are receive only.
- **Stops for sure**: Stop and Halt TX end a picture at once (the server also unkeys the radio over its own rigctld
  link); the station app unkeys after 10 seconds without the server, after the picture's length plus 10 seconds, and
  when it stops. While a picture goes out nothing else may retune or key the radio, and updates and restarts wait.
- **License check before sending**: with a license class set, a picture is refused outside that class's phone and image
  segments (47 CFR 97.305(c); Technicians on HF are refused, 97.307(f)(10)); receiving is never limited.
- **Listen to the ISS**: on its next pass, the radio follows the Doppler shift on 437.550 MHz FM (ARISS events in
  2026, Robot 36) or 145.800 MHz (earlier events, PD 120), decodes what comes down and puts the radio back after the
  pass. Receive only.

## Logbook

- **One log for every contact, from every source**
    - Each QSO is stored once however many sources report it: any logger's ADIF, WSJT-X, old eQSL or QRZ dumps, and
      LoTW itself.
    - Later sources only fill fields that are missing; a field two sources disagree on keeps the first value.
    - LoTW's copy matches by call, band, mode group (CW, phone, data, image) and start time within 30 minutes; two
      local logs must share the mode or be within 2 minutes. SSB, USB and LSB count as one mode.
    - Contacts never merge across station locations.
- **Modes and bands the ADIF way**
    - Logged or edited by hand, FT4, JS8, Q65 and FST4 are filed as MFSK with a submode, USB and LSB as SSB, PSK31 and
      PSK63 as PSK, and C4FM, DMR, D-STAR and FreeDV as DIGITALVOICE; FT8 stands alone. Imports keep the mode as
      written.
    - The band is derived from the frequency, 2190 m to 4 mm (ADIF's 560 m and the millimetre bands above 4 mm
      excepted), including 8, 5 and 4 m for contacts made abroad.
- **Logbook list**
    - 50 contacts a page, newest first: date, UTC time, call, name and place, distance and compass direction from your
      grid, band, mode, power, and LoTW, QRZ, Club Log, HamQTH and World Radio League status.
    - The state at each service is an icon with its own shape and color, its words on hover, and a key under the list.
      A Club Log or HamQTH match has its own icon, apart from a LoTW or QRZ confirmation.
    - Name and place come from the QSO, or else from the callsign lookup. A lookup's city is left out when it is a
      United States mail address for a foreign call, or far from the grid square the station sent: a US or Canadian
      station then shows the states or provinces of that square. Without a grid the distance is to the callbook address.
    - Search across call, grid, name, QTH, comment, notes, country and state.
    - Filters: station, band, mode, LoTW confirmed or not, QRZ state, Club Log state, HamQTH state, World Radio League state, and archive stations shown or
      hidden.
    - Saved views: All, This month, Unconfirmed, To upload.
    - Filters live in the page address, so Back, reload and shared links bring the same list back.
    - Keyboard: arrows move between rows, Enter opens a QSO, space selects.
    - Select rows, or everything the filter matches, and export just those.
    - A notice when WSJT-X contacts are held for review and not in the log yet.
- **QSO page**
    - The contact, your station (profile, rig, antenna, power, grid), confirmations, notes, every other ADIF field, and
      the other recent contacts with the same call (up to 19).
    - Previous and next follow the list the QSO was opened from, filters included.
    - Where the QSO came from: LoTW download, an ADIF import (with its file name), Operate, added by hand.
    - A lookup card: who holds the call, location, license class and status, grant and expiry dates, previous call,
      zones, QSL preferences, mailing address, each line labelled with its source.
    - A plain-words outlook for LoTW and QRZ: waiting, sent, confirmed, or kept off LoTW and why.
    - Club Log, HamQTH and World Radio League state, the QRZ log id, the contest it was logged in, and the paper card with its scans.

### Logging a contact

- **Log a contact** on Operate, made now or at any earlier date and time.
- **Add a QSO from another time** for old paper logs or radios the computer cannot see: the draft is kept if you leave
  the page, and date, band, mode, frequency, rig, power and antenna carry over to the next line.
- **Checked before it is saved**
    - As you type, the server says which station profile the QSO will land on, whether it goes to LoTW and QRZ, and
      what is wrong.
    - Valid callsign, a UTC date and time that exists, not more than 10 minutes ahead, not before 1945, a frequency on an
      amateur band that matches the band, a mode, a 4, 6 or 8 character grid, a state code, power up to 2000 W, and not
      your own call.
    - A probable duplicate (same call, band and mode group within 30 minutes) is refused until you confirm it is a
      different contact.
- **Fills itself in**
    - Typing a frequency picks the band; the usual RST (599 or 59) follows the mode.
    - Name, grid and QTH from the callsign lookup or the last QSO with that call.
    - Rig and antenna from the station profile, with the antenna picked per band from the antenna inventory; the power
      you typed last stays.
- **Worked before**: the five latest contacts with the call, across every station, and the six most recent contacts.
- **Callsign panel anywhere**: click any callsign for its history, lookup, distance and bearing, and what it would add
  to your awards (new DXCC, new state, unconfirmed), with buttons to log it, see it in the logbook or open it on QRZ.

### Editing, deleting and correcting

- **Edit every field**: call, band, mode, frequency, time, RST, grid, name, QTH, state, power, rig, antenna, comment and
  notes.
- **LoTW-safe edits**
    - A QSO LoTW has not seen changes in place; so does a sent one whose LoTW match survives the edit.
    - Otherwise the corrected contact is added as a new QSO and the old one is marked busted.
    - Giving up a LoTW confirmation needs your explicit OK, and the form says what will happen before you save.
    - An edit made on a stale page is refused.
- **Busted calls**: a QSO already sent to LoTW is marked busted instead of deleted; it stops counting for awards, comes
  off QRZ, Club Log, HamQTH and World Radio League, and is shown struck through. Undo puts it back, unless the corrected QSO is still there.
- **Delete with undo**: a QSO LoTW has not seen is deleted with its paper card record and QRZ copy; Undo restores it
  with the same number and card.
- **Changing a call** drops the old call's entity, state, zones, county, prefix, continent and IOTA.

### Importing and exporting

- **Import ADIF from any logger**, from the Logbook page or `w1giv import`
    - ADIF 3, length-delimited fields read as bytes, UTF-8 or Latin-1, a byte-order mark skipped, LoTW's trailing notes
      ignored, impossible dates rejected; up to 20 MB per upload.
    - A summary: records read, added, merged, details filled in, unusable, and counts per station.
    - Long files go in batches, so the server keeps answering during an import.
    - New QSOs that do not add up (bad band, future date, your own call) stay in the log but never go to LoTW, and the
      import lists them.
    - History imports may fill archive stations.
- **Undo an import**: removes what the import added and still owns alone; a QSO stays if LoTW has it, another source
  also had it, it changed since, it has a paper card or it is in a contest log. The latest import shows for 7 days with
  an Undo button, earlier ones on request.
- **Export ADIF** from the Logbook: the filtered list or a selection, as ADIF 3.1.4 with byte-count lengths.
    - LoTW state in LOTW_QSL_SENT and LOTW_QSL_RCVD with dates; paper card state in QSL_SENT, QSL_RCVD, their dates and
      the via fields.
    - `w1giv export` writes every field the log holds, W1GIV's own included, oldest first.
- **Log API**: POST ADIF or JSON to `/api/qsos`; a batch with any record that does not add up is refused as a whole,
  with each record's reason.

## Station locations (profiles)

- **Every location kept apart**
    - Each QSO belongs to exactly one station profile: the station callsign first, then the grid it was logged from (a
      6-character match beats a 4-character one), then dates (without a grid, or between profiles that share one); a
      QSO that matches nothing is unassigned and never uploaded.
    - A profile for a call also catches the call with /M or /P, and the other way round.
    - Profile dates are local days in the server's time zone.
- **Three kinds of profile**: fixed, portable (an outing with a first day) and mobile (the grid changes from QSO to QSO).
  A dated outing wins over the home station on its days.
- **Archive profiles**: tick Archive on the old profile when you move; its history stays, imports and LoTW downloads may
  still fill it, nothing new can be logged to it, and only QSOs that were already waiting still go up to LoTW.
- **Profile editor in the web app**
    - Create, edit, archive and delete profiles; `stations.yaml` is written with its comments kept and the previous
      file saved, and the log is re-sorted at once (the old file comes back if that fails).
    - Fields: name, callsign, grid, first and last day, DXCC entity, state, county, CQ and ITU zones (derived from
      state and grid for US fixed stations unless typed), rig, antenna, upload on or off, archive, TQSL location name.
    - A profile with QSOs can only be archived, not deleted.
    - Warnings for overlapping profiles the rules cannot settle.
- **Mobile position**: a current grid, state and county, typed or from the browser's location, stamped on QSOs logged
  within 15 minutes of now.
- **Profile cards**: status (Active, Planned, Over, archive), LoTW location, certificate state, QSOs to upload, uploads
  done, QRZ link state.
- **Station details fill each QSO**: callsign, DXCC, grid, state, county, zones, rig and antenna fill what the logger
  left out, and a mobile QSO takes them from where it was made.
- **Safe against a missing profiles file**: the server refuses to run if the log has QSOs but no profiles are loaded,
  so no QSO loses its station.

## Logbook of The World (LoTW)

- **Pulls everything from LoTW**
    - Every accepted QSO and every QSL from `lotwreport.adi`, incrementally from the watermarks LoTW returns, with the
      other station's DXCC, zones, state, county and grid.
    - A wrong login (LoTW answers an HTML page) or a truncated report is an error, never "no new QSOs".
    - What the other station certified overrides what a logger wrote; once confirmed, a QSO never goes back.
- **Uploads what LoTW is missing**
    - Signed with your certificate through ARRL's TrustedQSL library (tqsllib), each station with its own TQSL station
      location written from the profile, gzipped and posted to LoTW. No TQSL program or window is needed.
    - Only the fields LoTW needs are sent.
    - Busted calls and records that do not add up are never sent; QSOs outside the certificate's or the profile's
      dates stay queued, with an event saying how many.
    - A /M or /P profile signs with the base call's certificate, since ARRL issues none for portable suffixes.
    - Rovers: a mobile profile's QSOs are signed per grid, state and county under their own generated locations.
    - An upload stops, with nothing sent, if a QSO changed while it was being signed.
    - TQSL's results are reported in words: accepted, partly skipped, nothing to sign, rejected, LoTW busy, wrong key
      passphrase and the rest.
- **Checks its own work**: pulls again 60 seconds after an upload; a QSO reported uploaded that LoTW still does not show
  after 72 hours goes back in the queue (`w1giv requeue` does it by hand).
- **Nightly sync** at `SYNC_AT` (default 03:30 local time), then QRZ, Club Log, HamQTH and World Radio League; a run missed while the server was off
  is caught up at start; an unreachable or busy LoTW is retried 1 hour and again 3 hours later.
- **Pull and Upload buttons** in the Logbook; one sync at a time, shared with the command line through a lock.
- **A banner** on Operate and Logbook when the last LoTW sync failed, with the reason, the QSOs waiting and a Retry
  button.
- **Certificates without the TQSL program**
    - `w1giv cert request` makes the key pair and the `.tq5` request on the server; the key never leaves it.
    - Install ARRL's `.tq6` or a `.p12` backup from the setup wizard in the browser, with `w1giv cert import`, or by
      dropping it in the inbox folder (checked every 5 minutes, each file installed once).
    - From the wizard or the inbox, the waiting QSOs go up right after the install.
    - From the inbox, a `.p12` backup of certificate and key is written after each install (needs `P12_PASSWORD`).
    - With the Rust server, a certificate file that is installed already is noted once and not tried again.
    - `w1giv cert list` shows call, DXCC, status, QSO date range and expiry; `w1giv cert backup` exports a `.p12`.

## QRZ Logbook

- **One QRZ logbook per station profile**, each with its own API key (needs a key; archive profiles included).
- **Upload**: every QSO a book is missing goes up one at a time, up to 1000 a run; a new QSO goes up about 30 seconds
  after it is logged (`W1GIV_QRZ_LIVE=0` turns that off).
- **Edits replace QRZ's copy**; deleted, busted or moved QSOs come off QRZ.
- **Only standard fields go to QRZ**: no internal fields, other services' QSL state or paper QSL fields.
- **Confirmations pulled back** and matched by QRZ log id, else call, band, mode group and 15 minutes; shown next to
  LoTW's.
- **Careful with the API**: one request at a time, a book stops at the first refused key, and the key is never shown
  beyond its last four characters.
- **Start date**: QSOs dated before `QRZ_FROM` that QRZ never had stay off it.
- **Commands and buttons**: `w1giv qrz sync`, `w1giv qrz status`, Sync QRZ in the Logbook, a QRZ state per QSO and a
  QRZ filter.

## Club Log

- **Every QSO of every profile** goes to the Club Log log of the profile's callsign through Club Log's REST API (needs a
  token), in batches of 100, at most 5000 a run, within Club Log's 60 requests a minute.
- **Confirmations travel too**: LoTW confirmations as LOTW_QSL_RCVD, paper cards from the QSL table.
- **Changes found by hash**: an edit, a new LoTW confirmation or a paper card sends the QSO again; a new QSO goes up about
  30 seconds after it is logged (`W1GIV_CLUBLOG_LIVE=0` turns that off).
- **Deletes**: a deleted, busted or unassigned QSO, or an old copy Club Log kept separately, comes off by its id; more
  than 25 or 5% (whichever is larger) gone at once are held until `w1giv clublog sync --allow-deletes`.
- **Matches** shown on the QSO and in the Logbook's Club Log column and filter, never counted for awards.
- **Plays by Club Log's rules**: a refused token stops automatic runs until it changes, and a rate limit waits for its
  Retry-After.

## HamQTH

- **Every QSO of every profile** goes to the HamQTH log of the profile's callsign through the HamQTH API v2, with an API
  key or your callsign and password. HamQTH and its API are free.
- **With the nightly sync or by hand**, never after each contact.
- **Up to 200 changes go one at a time**: new QSOs added, edits and new LoTW confirmations changed in place, deleted,
  busted and unassigned QSOs taken off.
- **More than 200 go as one file** that replaces the log there; HamQTH emails you its result.
- **A log W1GIV did not put there is never replaced**: HamQTH is asked first, and then QSOs are only added or changed one
  at a time, up to 1000 a run per callsign (`w1giv hamqth sync --replace` overrules that).
- **Only the fields HamQTH stores are sent**, with LoTW confirmations and paper cards. Comments, notes and email addresses
  stay in your log.
- **Looks in the other station's HamQTH log**: up to 300 QSOs a night are checked by call, date and band. A hit is shown on
  the QSO and in the Logbook's HamQTH column and filter, never counted for awards. Data provided by
  [HamQTH.com](https://www.hamqth.com/).
- **Careful**: more than 25 or 5% (whichever is larger) gone at once are held until `w1giv hamqth sync --allow-deletes`; a
  refused login stops automatic runs until it changes.

## World Radio League

- **Every QSO of every profile** goes to your World Radio League account through its API, with an API key. A free account
  is enough.
- **With the nightly sync or by hand**, never after each contact.
- **Each QSO keeps its own station callsign and grid**, so contacts made from elsewhere stay there.
- **A logbook per station profile**, named after the profile: one of that name already there, or a new one. With a single
  profile, your default logbook or your only one is used first. A QSO whose profile changes is taken out of the old
  logbook and added to the new one, since a contact cannot be moved between logbooks there.
- **Up to 200 new QSOs go one at a time**, more as one ADIF file. Nothing there is replaced, and a QSO World Radio League
  already holds (same calls, band and mode within 15 minutes) is not stored twice.
- **Edits change only what changed**; deleted, busted and unassigned QSOs are taken off.
- **A QSO without a frequency** goes in a file, since the API takes none without one.
- **Comments, notes and email addresses stay in your log.**
- **No confirmations come back**: World Radio League confirms contacts on its own site, and its API does not say which.
- **Careful**: more than 25 or 5% (whichever is larger) gone at once are held until `w1giv wrl sync --allow-deletes`; a
  refused key stops automatic runs until it changes.

## Paper QSL cards

The card manager needs the Rust server: at `/next/qsl` with `W1GIV_SERVER=rust`, at `/qsl` with
`W1GIV_SERVER=rust-only`.

- **Who replies**: one verdict per station (replies, probably, through a manager, needs an envelope, bureau only,
  suspected no, unknown, or your own yes or no), each with the exact words behind it, where they come from and their
  date. Read from your marks, paper cards received, the QRZ QSL information and QSL sentences of the QRZ page (English,
  Spanish, Italian, German, French and Portuguese wording), the QRZ mail flag, unanswered cards, the mailing address and
  the licence status.
- **To send**: states and countries with no paper card yet come first, one station each, ranked by how likely it
  replies; then everyone else who replies direct. Overseas only for a country not confirmed on LoTW, QRZ or paper.
  Stations asking for an SASE, an envelope or money have their own list. Only contacts of stations that are not
  archives are suggested; filters, search, sorting, adding many at once, and "Not now" for 90 days. Progress to WAS and
  DXCC on paper, confirmed and mailed-and-waiting counted apart (WAS from profiles within 50 miles of the live one,
  DXCC from profiles in its entity).
- **Does not direct QSL**: a mark only you set. Stations that may not send cards, cards unanswered after 6 months (12
  overseas) and addresses that differ between QRZ and FCC data are listed to check, with "They do reply" and "Ask me
  later" (30 days). Marks can be undone, searched and edited, and set from a contact or the callsign panel. A paper card
  received later clears a "no" mark.
- **QRZ link** beside every station in the lists and in its details, opening its QRZ page in a new tab.
- **Copy sheet** for writing cards by hand, on a phone, tablet or desktop, laid out like the back of the card: a table of
  the contacts, station boxes, PSE or TNX, how to answer (direct always, LoTW while a contact is not confirmed there,
  the bureau only if you tick it), and the address with an ATTN line. "Write card" on a contact or in the callsign panel, or on ticked
  logbook rows, opens it; the address in block capitals, what is missing or odd, arrow keys and swipes that only turn the
  page, one button that marks the card written and shows the next, the screen kept awake where the
  browser can, and a printout of all cards. Up to 3 contacts with a station on one card. "To radio" is the call as
  logged; one card is never filled with two logged calls on its own.
- **My card layout**: box numbers, labels, values and formats, contact rows, address lines and preprinted boxes.
- **Stages of a card**: QSOs, To write, To mail, Waiting and Received, each a list with its count, and every card in
  exactly one of them. Written moves a card on to To mail, mailed (many at once) to Waiting, a card that arrived to
  Received; each step can be undone or put back. A card can be put at the top of To write, sent straight to them,
  through their manager or through the bureau, and one with nothing to wait for can be marked "No reply needed".
  "A card arrived" takes in a card by callsign, also one nobody was waiting for, and says when you still owe one back. You
  tick every contact their card names (date, time, band, mode and reports shown), and only those count as confirmed by it.
- **Card numbers**: postcard and international postage and the stamps you have left, with a warning when the cards to
  mail need more; totals by year; reply rate and usual days to a reply, by country and by verdict; a timeline for each
  station.
- **Card scans and electronic cards**: many at once by drop, file picker, camera or paste (JPEG, PNG, WebP, PDF; HEIC
  where the browser can turn it into JPEG, the original kept beside it), up to 20 MB each. Matched by the call in the file name, fronts paired with
  backs (numbered ones by their numbers), turned and cropped with the original kept, searched by call, country, state, year and kind. A paper card marks
  their card received; an electronic card is kept with the contact and never counts as paper or as a confirmation.
  Deleting can be undone for 30 days; the file stays on disk.
- **Your marks on a station**: does direct QSL, does not, or does QSL via a manager you name. Each can be undone.
- **Paper awards**: states and countries confirmed by paper cards. The Awards page is not changed by this.
- **QRZ pages in the background**, for candidate stations only, one request every few seconds, stopping for the day on a
  session or limit error or after three requests without an answer. Pages are read only when `W1GIV_RUST_OWNS` includes `lookup`; off with a switch in the QSL
  settings or `W1GIV_QSL_FETCH=off`.
- **Printable labels** on 30-up letter sheets (Avery 5160 layout): QSO labels for the back of a card, or address labels
  with the manager's address and your return address.
- **LoTW confirmations on the same page**, listed by QSL date.
- **Card state in ADIF exports** and on the QSO page, for every contact on the card.

## Callsign lookup

- **Merged lookup** from several sources by priority, every field labelled with where it came from
    - QRZ XML (needs a QRZ login): worldwide, with grid, QSL preferences, manager, email, web page, photo, aliases and
      time zone.
    - Local FCC license data built on the server, read from disk with no network; a licensee who asked the FCC to
      withhold the address keeps only the state.
    - callook.info for US calls when there is no local data (`W1GIV_CALLOOK=off` disables it).
    - The DXCC resolver for everything else.
- **Cache**: answers kept for 30 days, "not found" for 3 days, errors never cached, refresh on request.
- **US licensees abroad**: a call such as VP2E/W1AW is looked up as its home call but placed in the entity it operates
  from.
- **Mailing address** for QSL envelopes and labels.

## DXCC entities and zones

- **Callsign to DXCC entity**, CQ zone, ITU zone, continent and UTC offset from AD1C's `cty.csv`, the file contest
  loggers use.
- **Kept current**: checked every 6 hours, downloaded when a week old, and a download that does not look like a country
  file is refused; a built-in prefix list answers until the first download. `W1GIV_CTY_URL` changes the source.
- **Special cases**: exact-call entries, per-prefix zone overrides, WAE areas counted as their parent entity, portable
  suffixes (/P, /M, /QRP and others) ignored, /MM and /AM in no entity, and operating prefixes such as W1AW/VP2E.
- **Corrected CQ zones**: US zones follow the state, and Canadian call areas get their own CQ and ITU zones.

## Awards

- **DXCC, WAS, WAZ and VUCC counted live from the log**, per station, with "Confirmed by" LoTW, QRZ, or either one.
- **DXCC**: worked and confirmed entities out of the 340 current ones, by band, with filters (worked, not confirmed,
  confirmed, missing), search, what is left for 100 and the next endorsement.
- **Worked All States**: 50 states (DC counts as Maryland), by band and by mode group, FT8 on its own; a state known only
  from the callsign lookup counts as worked, not confirmed.
- **Worked All Zones**: the 40 CQ zones.
- **VUCC**: grid squares per band from 6 m up, with each band's goal.
- **The sponsors' rules built in**
    - Satellites, repeaters, EchoLink, IRLP and internet-linked contacts count for none of the four; 60 m gives no DXCC
      or WAS credit; ships and aircraft count for no entity, state or zone; WAZ and VUCC leave out crossband; VUCC
      starts in 1983; busted calls never count.
    - Each award counts the stations its rules allow: DXCC and WAZ every profile in the same entity, WAS within 50
      miles, VUCC within 200 km. An archived station counts for itself only.
    - On a confirmed QSO, LoTW's record of entity, state, zone and grid wins.
- **Drill-down**: click a state, entity, zone or grid for the contacts behind it and the stations on the air now that
  would fill it.
- **What is still needed**, and a per-call "needed for" check everywhere a callsign shows.

## Map

- **Contacts on a world map** by grid square, DXCC entity, CQ zone, ITU zone, US state and Canadian province, on every
  band or one, zoomable, with regional views.
- **Any station or all of them**, confirmed by LoTW, QRZ, either one, or by a Club Log match (on the map only:
  awards never count Club Log); a region placed only from a grid or call counts as worked, never confirmed.
- **Each region's contacts** list who confirmed each one: LoTW, QRZ, Club Log.
- **Heard layers** on the live station's map: stations WSJT-X decoded here, and stations that reported you to PSK Reporter or WSPRnet, over 24
  hours, 7 days, 90 days or everything; places heard but never worked stand out. Kept forever.
- **Look for new grids**: opens the Digital page filtered to stations in grids you have not worked on the band.
- **Outlines** from Natural Earth, zone outlines from HB9HIL.

## Radios

- **Any radio hamlib supports**, through hamlib's `rigctld` over TCP (default port 4532).
- **Rig inventory**: name, maker, model, transceiver, receiver or accessory, bands, modes, maximum power, memory channels, hamlib
  model, CI-V address, receive coverage, notes, and the QSOs logged with each.
    - Control per rig: rigctld, manual (logged by name only) or none.
    - One active rig, used by Operate, Digital, Tune, Noise, the scanner and logging.
    - A preset antenna and power per rig (the antenna is what PSK Reporter is told; the power is shown on Operate).
    - Seed or update the inventory over the API from a JSON list.
- **Live readout**: frequency, mode, passband, S-meter, power setting and PTT, and while transmitting SWR, forward power
  and ALC.
    - Polled about once a second, only while a page is watching, and pushed to the browser as a live stream.
    - Reads a radio does not support are noticed and not asked again; the Rigs page shows what the radio provides.
    - A radio that does not answer is shown offline with the reason and retried with a back-off.
- **Control from the page**: frequency (100 kHz to 10 GHz), any hamlib mode and power in watts; passband (0 to 20 kHz)
  through the API.
    - PKTUSB and PKTLSB get a 3 kHz filter so the radio's narrow default does not cut FT8.
    - Per-band maximum power built in for several Icoms (a lower maximum on 2 m and 70 cm), so power and meters scale
      right.
- **Never changes a radio that is transmitting**: PTT is read before every change; commands are refused while keyed or
  when PTT cannot be read; a power change asked for mid-transmission waits for its end.
- **US 60 m rules on every change**: frequencies, modes and powers the rules do not allow are refused, the power is
  lowered to the limit when none was asked for, and a half-done change is put back to a legal state.
- **WSJT-X taken off transmit** before the active radio is moved more than 3 kHz or to another mode.
- **Memory channels**: select a channel on the active rig (`POST /api/rigs/active/memory`, by label like A23), with the
  same transmit guards as a tune; on an Icom with banks the bank goes out as CI-V `08 A0 0n`. The next tune puts the
  radio back on its VFO, and a tune to any mode but FM clears a repeater shift.
- **CW** through the radio's keyer (hamlib send_morse), from the Contest page's F-keys: up to 200 characters, only in
  CW mode, inside your license class's part of an amateur band (150 Hz from its edges) and within the 60 m rules, and only once the operator
  warning is accepted. Stop, Halt TX and a server shutdown end it; a stop the radio does not take is tried three times,
  then the radio is unkeyed and you are told.
- **Receive coverage** per rig (for example `0.03-199.999, 400-470`), used by the scanner and channel planning.
- **A memory profile per rig**: transmit ranges, channel name length, banks and their size, the modes, tones, steps,
  power levels and per-channel settings its memories hold, and how channels get in (CHIRP, CI-V, front panel).
- **Reference fields per rig**: hardware revision, firmware and when it was flashed, bootloader, serial number,
  programming cable and port, service notes.
- **rigctld addresses on the private network only**.
- **One job per radio at a time**: scanner, noise scan, Doppler tracking, memory jobs, tune carrier and manual tuning each
  take a lease on the rig, and a second job is told who has it.
- **The radio put back**: long jobs record the radio's state first and restore it at the end (frequency, mode and
  passband for scans and tune; VFOs and split for Doppler tracking; shift, offset and tones too for memory jobs).
- **Restart radio**: when the active radio stops answering for 4 seconds, the radio pages grey out and offer Restart
  radio, which has the station app restart rigctld, try a CAT power-on and restart WSJT-X.
- **Start WSJT-X**: when WSJT-X has quit or not been heard for a minute, the Digital page (and the Station Computer
  page, when the app reports it not running) offers Start WSJT-X. The station app starts it; one that runs without
  sending is halted, closed and the radio's PTT turned off through rigctld first. Refused while WSJT-X is being heard.
- **Transmit meters** in the sidebar while the radio transmits: power out of the maximum, SWR (amber at 2, red at 3) and
  ALC.

## Memories and CHIRP

- **One frequency library**: each entry holds everything a radio memory can: frequency, mode (FM, NFM, AM, NAM, USB,
  LSB, CW, CWR, RTTY, DV, C4FM, DMR, P25, NXDN, WFM, DATA, ATSC), duplex (+, -, split with its own transmit frequency,
  or receive only), CTCSS sent and decoded, DCS sent and decoded with polarity, CHIRP's cross tone modes, tuning step,
  Icom data mode and filter, skip or priority, D-STAR code and UR, RPT1, RPT2 calls, Category and notes.
    - Search by name, MHz, place or notes; sort by Category, nearest, frequency or name.
- **Where it is**: an entry can carry the transmitter's position and what that point is; the page shows distance and
  compass direction from home (the Home position setting, else the centre of the home station's grid square).
- **Verified**: the operator marks an entry Heard or Worked, with the radio and the date. Worked is refused where the
  operator may not transmit or on a receiver. The Scanner's last stop with a signal on that frequency shows as a
  suggestion, never as a mark.
- **A profile per radio**: channel count, banks (blocks of channels the radio numbers itself, so channel 23 of A-E x 99
  shows as A23, or blocks it only steps through while it shows the plain number, like a receiver's memories 000-899
  counted from 0), channel name length, receive and transmit ranges, the modes a channel stores, CTCSS, DCS, split,
  largest offset, steps, scan lists, power levels, and the channel settings it keeps per channel with their values.
- **Channels per radio**: drag entries onto a radio or use "Add to"; an entry the radio cannot hold (a frequency it
  does not receive, a mode its memories lack) is refused with the reason, and what only transmitting needs (a tone it
  lacks, a split, a longer offset, a frequency outside its transmit ranges) keeps the channel receive only on that
  radio, stored without the tone it lacks. A name too long for the radio's display gets a short channel
  name, unique on that radio and editable. Channel settings (power, scan lists and whatever the radio keeps) are set
  per channel from the values its profile lists. "Add all in Category" skips what does not fit and says why.
- **Virtual banks**: named runs of channels on a radio ("2 m repeaters" on 001-036), kept by W1GIV, also inside a
  radio's own banks. The same name on several radios is the same virtual bank, kept in the same order on each:
    - Each virtual bank keeps the operator's own order: a Heard or Worked mark shows on the entry and moves nothing.
    - Moving an entry up or down in a virtual bank moves it on every radio with that bank; their other entries stay.
    - A new entry goes at the end of its virtual bank, on the radios ticked; each shows its free channels or why it
      cannot hold the entry.
    - A full virtual bank names the last unverified entry that could make room and takes it out only when asked; a
      verified entry is never taken out.
    - Made from what is on a radio, by Category and band, with nothing moved; names and ranges editable.
    - A layout repacks a radio's virtual banks with 2 free channels at the end of each, shown before it is applied,
      taking out only unverified entries when the radio is too full.
- **CHIRP CSV import and export**
    - Every CHIRP column in and out: Duplex (including split and off), Tone, rToneFreq, cToneFreq, DtcsCode,
      RxDtcsCode, DtcsPolarity, CrossMode, Mode, TStep, Skip, Power, URCALL, RPT1CALL, RPT2CALL, DVCODE.
    - Import into the library, skipping duplicates; imported for a radio, the file's channel numbers are kept where
      they are free, and its Power column goes to the channel settings.
    - Export the whole library, one Category or one radio's channels, with that radio's channel names and power.
    - D-STAR as DV, C4FM and YSF as DN, NXDN as DIG; NFM stays NFM (12.5 kHz).
    - **Transmit-safe**: any channel outside the US amateur bands, or whose transmit frequency is, marked receive only,
      or outside the radio's own transmit ranges, is written with Duplex off, so a handheld cannot key on police, air,
      rail, marine or GMRS channels.
    - Cells that a spreadsheet could run as a formula are written safely.
- **Write memories into a radio** over rigctld: frequency, mode, repeater shift and offset, tone or tone squelch, each
  channel read back and reported verified, with its previous contents kept. Names are not written (hamlib has no
  portable way), channels go into the bank selected on the radio, and receive-only entries, split, DCS and cross tone
  channels are left to CHIRP, each named in the job's report. A radio whose profile lacks the tone gets the channel
  without it. A channel that is receive only on that radio alone (outside its transmit ranges, or without its tone) is
  written with a warning that the radio can still transmit there.
- **Read memories from a radio**, up to 1000 channels at a time, into the library and the radio's channels.
- **Memory jobs run on the server**, one per radio, with WSJT-X taken off transmit first and a wait for the radio to
  stop transmitting before each channel.
- **Safety check per channel**: a memory whose transmit frequency leaves the amateur bands, or breaks the 60 m rules, is
  refused (receive-only channels may sit in the library).

## Scanner

- **A scanner on the server** that keeps going with no browser open, one scan at a time.
- **What to scan**: memory groups as scan lists (FM, NFM, WFM, AM, USB, LSB and CW; digital voice skipped), or any range
  with a step of at least 100 Hz (up to 4000 steps).
- **Settings**: threshold -60 to +60 dB relative to S9, dwell 150 ms to 5 s, hang 0 to 30 s.
- **Controls**: stops on a signal by itself (threshold and hang time); pause and resume, skip, lock out a frequency,
  clear lockouts; works on any rig on rigctld.
- **Hit log**: time, rig, name, frequency, mode, seconds held and peak level for every stop, clearable.
- **Never transmits**: PTT is read every step, the scan holds while the radio transmits, WSJT-X is taken off transmit
  first, and frequency and mode are put back at the end.
- **Channels a radio cannot take** are left out before the scan, or locked out when the radio refuses them, instead of
  ending the scan.

## Tune and SWR

- **Check SWR with a short low-power carrier** on the active radio, reading its own meters (SWR, forward watts, ALC).
    - At one frequency (1 to 10 s, 1 to 25 W) or as a sweep of 2 to 9 points across a band, with a chart.
    - Carrier as RTTY, FM or AM (FM and AM only inside the US phone segments).
    - Median readings after the power settles; SWR counts only with at least 1 W out.
- **Stops on a bad match**: SWR 3 or more unkeys at once and stops the sweep.
- **The carrier always comes off**: unkeyed by a finally block and a watchdog, then the radio itself is asked whether it
  receives (later than Hamlib's 500 ms memory). A carrier not confirmed off ends the sweep and is retried on fresh
  connections until the radio is receiving, even after a restart. Then frequency, mode and power are put back.
- **License and band checks**: refused outside the amateur bands and outside your license class's part of the band (a
  sweep skips those points), and checked against the 60 m rules.
- **License class from FCC data**: with no class set it comes from local FCC license data when that is installed. Data
  that is there but cannot be read refuses tune and CW until it is fixed or the class is set.
- **The radio's own tuner**: press TUNE (hamlib) and follow SWR and power for up to 20 seconds.
- **Auto-tune on band change** (can be turned off): when WSJT-X moves to another HF or 6 m band, TUNE is pressed once,
  never on 60 m, in WSPR or on voice frequencies.
- **Last check per band**, kept and shown, and fed to the Performance page.

## Noise

- **HF noise scan** on request, receive only: 1.8 to 30 MHz in a 3 kHz filter, every 10 kHz inside the ham bands and 25
  kHz between them, about 8 minutes.
    - Preamp and attenuator off (rechecked after each retune) and the tuner in bypass, and each band's own setting
      restored at the end.
    - A scan that cannot put the radio back saves what it changed, and the server restores it within 30 minutes if the
      radio is receiving and still where the scan left it.
    - Per-band floor (25th percentile, so stations do not lift it) and median, charted in 500 kHz segments.
    - Compared with ITU-R P.372 man-made noise for residential and quiet rural sites.
- **Noise while you operate**: once a minute, the S-meter read in the quiet last second of an FT8 or FT4 period, no
  retuning; periods you transmit in are skipped.
- **Noise by antenna setup**, so a before and after shows.
- **Receive audio as a second meter**: the station app measures the radio's receive audio (300 to 2700 Hz) every 50 ms,
  finer than the S-meter, with a live chart of the last 10 minutes.
- **Quick check**: after a scan with the noise and one without (for example breakers off), only the frequencies where they
  differ most are read again, showing how much of the noise is the house.
- **Labels** for what you switched, such as "breaker 7 off".
- **Safe**: holds the radio's lease, so WSJT-X cannot transmit, and never retunes while PTT is on or unreadable.
- **Noise sweep from a laptop**: a Python script runs the same sweep from a Mac or Linux laptop on an IC-7100's USB, with
  the house network off, and uploads it when the network is back.

## Antennas and the NanoVNA

- **Antenna inventory**: name, type, bands, status (up, stored, planned, retired), notes, and its saved sweeps.
- **NanoVNA driven from the website** (NanoVNA-H and H4, DiSlord and hugen firmware) through the station app, which opens
  the port only while a job runs.
    - 10 kHz to 1500 MHz, 11 to 3201 points, long sweeps split into chunks and lost chunks asked for again.
    - Open, short and load calibration per sweep grid, a check that the standards were changed, and scans labelled
      fresh, old or uncalibrated.
    - Three or more reads combined by median (two are averaged), so broadcast spikes are thrown out.
    - Live SWR for trimming an antenna or finding a bad connector; transmitting is held while it works.
- **Profiles per antenna**: bands to sweep, coax type, length and velocity factor, reference impedance, markers and
  thresholds; templates for an HF wire on a tuner, a resonant HF antenna, VHF and UHF, a receive antenna (ADS-B) and a
  75 ohm TV antenna.
- **Analysis**: SWR, return loss, impedance and Smith chart per band; resonance dips; the span under 2:1; whether a tuner
  is needed.
- **Distance to fault** along the cable (connector, splice, damage, far end).
- **Coax loss**: the SWR at the far end of the coax and the share of power that reaches it, for RG-58, RG-8X, RG-213,
  LMR-240, LMR-400 and RG-6.
- **Compared over time**: scans saved by place (shack, feedpoint, arrestor and more) and compared with that place's
  baseline and previous scan, graded OK, Watch or Changed.
- **Touchstone import** (`.s1p`, and S11 from `.s2p`) **and `.s1p` export**; a sweep can also be uploaded without a
  NanoVNA.
- **The antenna page** shows its best SWR, the radio's own tune checks per band, and links to follow it on the air.

## Station performance

- **Always collecting**, with no page open: who heard you (PSK Reporter, Reverse Beacon Network, wspr.live), every WSJT-X
  decode, every transmission (power, forward watts, SWR, ALC), every tune check and hourly solar data. Nothing is
  pruned.
- **Antenna variants**: each antenna change recorded with a date and bands, and every report filed under the variant in
  use.
- **You against your neighbors**: each figure is your signal minus a nearby station's (same grid square, same mode, the
  same receiver and minutes for transmit, the same sender within 30 seconds for receive), so propagation cancels out.
- **Honest numbers**: 95% ranges, shown only with enough neighbors, hours and comparisons.
- **Views**: a scorecard for any period, two periods or variants compared, a day-by-day chart, near and far paths, by
  distance and by direction.
- **Power into the feed line** from measured forward power less reflected power.
- **WSPR comparisons** with stations in your grid square heard by the same receiver in the same slot.
- **Import WSJT-X's ALL.TXT** to add past decodes and transmissions.

## The station computer

The station app runs on the computer beside the radio. It links WSJT-X, rigctld and the sound card to the server.

- **Pairing**: a one-time code (8 characters, 30 minutes) from the server; the app then uses its own token, stored
  hashed. Any number of station computers, each shown with name, platform, app version and whether it is online, and each
  can be renamed or unpaired.
- **Settings come from the server**: radio (hamlib model with search, serial port, baud rate, CI-V address, rigctld port
  and options), sound devices and job switches, reaching the app within a minute.
- **Finds the radio**: one USB serial chip of the kind radios use (Silicon Labs, FTDI, CH340, Prolific, Icom) or one
  radio sound card is filled in by itself; the radio model is never guessed.
- **Follows the radio's power**: when the radio's port and sound card appear, it starts rigctld, WSJT-X and its helpers;
  when they go, it stops them and closes WSJT-X so it saves its settings.
- **Guards the rigctld port**: rigctld itself listens only inside the computer, on an address that changes at every
  start; the app serves port 4532 and passes rig commands on. Web browser requests and raw radio commands are refused.
  It serves 32 connections at once; past that a new one can only switch the transmitter off and read it. One
  that has sent no command at all within 30 seconds is closed; a client that has sent one may stay quiet.
  A second process puts the radio back to receive if the app ends or hangs while transmitting.
- **Keeps rigctld alive**: checked every 30 seconds and restarted with a back-off; WSJT-X restarted when the radio comes
  back (at most every 2 minutes); Halt is pressed before rigctld is ever stopped under a running WSJT-X.
- **Says when WSJT-X is gone**: WSJT-X closed or quit while the radio is on (started by the app or already running when
  it started) is reported within 30 seconds as not running, and is not started again by itself (it may have been closed
  on purpose).
- **Sets WSJT-X up for you**: while WSJT-X is closed, only the settings the station needs are written (rig control,
  PTT, UDP link, call and grid, audio device, auto log, RR73, Hold Tx Freq), with a backup; every other line stays as it
  was. A change waits until the station is idle.
- **Presses what the UDP link cannot**: Enable Tx (only when the server asks), Hold Tx Freq (ticked by itself), the Tx
  frequency and Halt, by UI Automation on Windows (handing the focus straight back) or AT-SPI on Linux.
- **Halts on its own**: 60 seconds without the server while WSJT-X runs presses Halt, repeated until it works.
- **Transmit level**: keeps the radio's ALC at or near zero by setting the sound card's playback level.
- **Radio clock**: set when it is more than 2 minutes off.
- **Receive audio** sent to the Noise page, and at 12 kHz to the server while it decodes SSTV.
- **SSTV pictures sent**: the app keys the radio over rigctld, plays the picture into the radio's sound card and
  unkeys at the end, on Stop or Halt, or after 10 seconds without the server.

### Windows station app

- **Windows 10 and 11, 64-bit**, installed per user with no administrator rights, so updates never prompt.
- **The installer** asks for the server address and pairing code (or `/SERVER=` and `/CODE=` for a silent install), shows
  the control operator notice first, and can download and install WSJT-X 3.0.2 from its official release, checked by
  SHA-256.
- **Runs at logon with no window**, in your own session.
- **Clean uninstall** that leaves WSJT-X and its settings.
- **Command line**: `pair`, `run`, `status`, `self-test`, `open`, `version`.

### The station app in Rust (not yet proven on a radio)

- **A second station app with the same jobs**, written in Rust, for Windows (`W1GIV-Station-Rust-Setup`) and Linux
  (`w1giv-station` images tagged `-rust`, amd64 and arm64). No station moves to it by itself.
- **Move over and back** with the installer on Windows, or `install-station.sh --app rust` and `--app typescript` on
  Linux: pairing, settings and WSJT-X's settings file stay, one app is left, and a running station is replaced only when
  the server says it is idle.
- **Updates itself only to Rust releases**, under the same rules as below.

### Headless Linux station (not yet proven on a radio)

- **One container** (`ghcr.io/gemivnet/w1giv-station`, amd64 and arm64): the official WSJT-X 3.0.2 build, hamlib, a
  virtual display, PulseAudio, AT-SPI and the station app. No monitor or desktop needed.
- **One-command install** on Debian or Ubuntu with `install-station.sh`, which installs Docker if needed and pairs.
- **Only sound devices and USB serial ports** may be opened inside the container.
- **Optional VNC view** of WSJT-X (`W1GIV_VNC=1` with a password).
- **Updates through a host updater**: the app asks for the server's version and the host pulls the image (`docker compose
  pull`, no signature check) and recreates the container, rolling back a version that fails and never retrying it.
- Tested in CI without a radio: WSJT-X decodes a simulated FT8 signal and takes every press.

### Updates

- **Only when idle**: not transmitting, Enable Tx off and nothing sent for 30 minutes; can be turned off.
- **Windows, from GitHub, signed**: the installer and its checksums come from the GitHub release, never from your
  server, and are installed only if the Ed25519 signature on `SHA256SUMS` verifies against the key built into the app.
  The update never stops rigctld; WSJT-X is started again after it, because its radio link goes through the app.
- **Linux**: through the host updater above, which recreates the container (WSJT-X and rigctld restart with it).

## Old Icoms on a CI-V bus

- **Several radios on one CI-V interface** (an Icom CT-17 or any CI-V cable): IC-735, IC-275, IC-375, IC-475, IC-575,
  IC-1275, IC-R7000 and IC-R7100, each served as its own rigctld port from 4533.
- **What it does**: frequency, mode, VFO, memory select, VFO to memory and back, and the S-meter where the radio has one.
- **Cannot transmit**: nothing on the bus can key a radio.
- **Says what is wrong**: per radio, whether it answers, and when nothing came back at all, not even the interface's
  echo, that the interface's power or cable is the place to look.

## Remote rigs on a Raspberry Pi

- **A Pi beside a radio** runs hamlib's rigctld only, for tuning, scanning, memories and meters from the server.
- **`setup.sh`** writes one systemd service per radio from `rigs.conf`, lists the serial and audio devices it finds, and
  can open the ports to the server only.
- **Rig control only**: for FT8, the radio's audio has to reach WSJT-X, so use the station app.

## Operate page

- **Everything for the next contact on one page**: log a contact, recent QSOs, worked before, the callsign lookup, needed
  spots, solar conditions, the next contest, satellite pass and net, and the radio panel (live through rigctld when the
  active rig answers).

## Spots and propagation

- **Live spots from four sources**, one row per station, band and source
    - A DX cluster over telnet with your callsign (any host and port; reconnects with a back-off).
    - Parks on the Air activator spots, with park reference, name and location, every 90 seconds.
    - The Reverse Beacon Network (optional, `W1GIV_RBN=1`): skimmers within 2000 km, with SNR and CW speed.
    - Your own HamAlert alerts (optional, a free hamalert.org account): the triggers you set there decide what comes.
      Read from HamAlert's telnet feed (hamalert.org port 7300, outbound only) as JSON, with SOTA and WWFF references;
      every field is checked and cut, and a line that is not an alert is dropped. Username and password on the
      Settings page (the password sealed like the other secrets; HamAlert's telnet login itself is unencrypted); a login HamAlert refuses is not tried again until it
      changes. Each new alert plays its own sound and shows a desktop notice on any page of the site (once per call and
      band in 30 minutes, one tab only), and the station is flagged "HamAlert" on Digital.
    - Spots expire (cluster, POTA and HamAlert after 60 minutes, RBN after 15), and a QRT spot clears the station's earlier ones.
- **Mode from the spot**: from the comment, else from the FT8 and FT4 frequencies or the band plan's CW and phone parts.
- **Country for every spot** from the cty file, portable calls included.
- **Needed against your log**: a new DXCC entity, an entity on a new band, a WAS state, a WAZ zone or a VUCC grid, each
  marked new or worked but not confirmed. Beacons and WSPR are never needed.
- **Filters**: needed, not confirmed or all; by award; by band (with counts); by source; "My rigs can work"; and calls
  never contacted. Kept in the page address.
- **Alerts** (optional browser notifications) for a spot that would be a new DXCC or state and that one of your rigs can
  work, at most once per call and band an hour.
- **Work**: tunes the rig and opens the log form.
- **Who hears me**: RBN skimmers that reported you, per band, with the farthest distance and best SNR.
- **Spot me** on the DX cluster, at most once per band every 15 minutes.
- **Source health**: connected or not, last spot and last error for each source.
- **Solar and band conditions** from N0NBH (hamqsl.com), hourly: SFI, sunspots, A and K, X-ray, geomagnetic field,
  signal noise, HF conditions by day and night, and VHF openings such as aurora and sporadic E; stale data is flagged.
- **Contest-friendly**: hidden while you log a contest as not assisted (or when that cannot be checked), with Show
  anyway.

## Satellites

- **Passes for every amateur satellite**: orbital elements from CelesTrak, transmitters from SatNOGS, passes computed
  with SGP4 for your grid: the next 12 hours on the page, up to 48 through the API.
    - AOS and LOS times and azimuths, peak elevation, and a sky plot of each pass.
    - Filters by peak elevation (any, 15, 30, 45 degrees) and by kind (in use, FM, linear, all).
    - A short list of the satellites in use (ISS, SO-50, RS-44, FO-29, AO-7, PO-101, AO-91, AO-123), replaceable with
      `SATS_ACTIVE`.
    - OSCAR names, and every voice link of a satellite with more than one.
- **Doppler**: live uplink and downlink frequencies corrected for Doppler, and the drift in Hz per second.
- **Doppler tracking of the radio** through rigctld, armed for a pass, from AOS to LOS
    - Receive frequency retuned every 1 to 10 seconds, and the transmit frequency too when the rig takes split.
    - The uplink is set only on the segments for satellites (47 CFR 97.209), the same for the whole pass; one outside them
      (AO-7 mode B on 432 MHz) is not set, and the page says not to transmit.
    - The uplink CTCSS tone set where the satellite needs one (from SatNOGS, or 141.3 Hz for PO-101).
    - Linear transponders: nudge the offset within the passband, the uplink following the right way on an inverting one.
    - Never retunes while transmitting; the radio's VFOs, mode and split are put back after the pass; a hand retune
      during the pass is respected.
    - Needs a 6-character grid, since a 4-character one can be 2 kHz off on 70 cm; armed within 15 minutes of AOS;
      stops after 5 unreadable PTT reads in a row.
- **Pass reminders** 5 minutes before a pass rises.
- **Log a satellite contact** from the page.

## Nets, skeds and hamfests

- **Net directory** from a sheet you point it at (CSV link or file), refreshed daily, searchable by name, sponsor,
  location, type or frequency and filterable by day and band.
    - Several frequencies per net, each with offset, PL tone, link and location.
    - Schedules read in plain words: "Weekdays", "1st 3rd 5th Saturday", "1st Thurs (Oct to Feb) @ 7:00PM", "Tue except
      2nd", one-off dates; anything not understood is flagged.
- **Up next** at the top of the Nets page: the next five nets (each once, at its next time, up to two days ahead) from the whole directory and your own
  nets and skeds, followed or not, with how soon each starts ("In 25 min", "On now"), the followed ones marked, and Tune.
- **Follow nets** to put them on your calendar.
- **Your own nets and skeds**: frequency, mode, tone, schedule, time, length, net control, reminder, notes and status
  (proposed, confirmed, cancelled).
- **Week and month calendar** with followed nets, your nets and skeds, hamfests and the satellite passes you picked.
- **Check-ins**: check in from 30 minutes before a net, save the stations heard, and see your count over recent nets.
- **Tune and log from a net**: when a memory channel on the active rig holds the net (the same frequency within 500 Hz,
  the same mode family, and the net's CTCSS tone when it lists one, so two repeaters sharing a frequency are told
  apart), Tune selects that channel ("Tune A23 · 147.120") and its offset and tone come with it; otherwise Tune sets
  the frequency and mode, and a repeater's offset and tone are set by hand. Log opens the log form.
- **Hamfests** from a sheet, with dates, place, price and website, cancelled ones marked.
- **Reminders** for nets and skeds, 0 to 1440 minutes ahead.

## Contests

- **Contest calendar** from the WA7BNM Contest Calendar: on now and the next 8 days, majors or all.
- **Rules built in** for ARRL Field Day, Winter Field Day, ARRL Sweepstakes, ARRL 10-Meter, ARRL International DX, CQ WW
  RTTY DX, CQ World Wide DX, CQ WPX, NAQP, ARRL VHF (January, June, September), CQ World Wide VHF, state QSO parties,
  IARU HF Championship, CWops Test, ARRL 160-Meter, ARRL RTTY Roundup, ARRL International Digital, CQ 160-Meter and Stew
  Perry Topband, and a generic scorer for any other.
- **Contest logging**
    - Call, band, mode and exchange, with the serial number filled in; each QSO also goes to the main log and on to LoTW.
    - Dupe check, points and new multipliers as you type.
    - The exchange a station sent in an earlier session of the same contest prefilled; CQ and ITU zones from the call.
    - A badly copied exchange is logged as typed and flagged.
    - QSOs outside the contest's hours are flagged.
    - Mobile, rover and county fields where the rules count them.
- **Live score**: QSOs, multipliers, claimed score, rate over the last 10 and 60 minutes, QSOs per hour, and the
  multipliers still needed where the list is closed (sections, states).
- **Band map** from live spots marked dupe, mult or new; a click tunes the radio and fills the call.
- **Assisted or not**: a not-assisted entry hides every spotting aid.
- **CW function keys** F1 to F8 (CQ, exchange, TU, my call, his call, repeat, AGN?, QRZ?) through the radio's keyer,
  Esc to stop.
- **Cabrillo 3.0 export** with category lines, claimed score and every header, dupes included and QSOs outside the contest
  as X-QSO.
- **Corrections follow the main log's rules**, so a QSO already on LoTW is busted and replaced, not rewritten.

## Part 97 rules

- **47 CFR Part 97 in the app**, from the official eCFR, refreshed weekly and kept if a refresh fails.
- **Browse by subpart**, with a link to each section on ecfr.gov.
- **Search** ranked by section number, heading and terms, with snippets.
- **Cross-references** in the text become links; tables shown as tables.
- **Station notes** above key sections (97.3, 97.101, 97.105, 97.109, 97.119, 97.221, 97.301, 97.305, 97.307, 97.313)
  saying what the rule means for this station.
- **Current-as-of date** and a note that it is not legal advice.
- **Links straight to a section**, such as `/rules?s=97.221`.

## Reminders and notifications

- **Browser notifications** for your nets and skeds, followed nets and satellite passes, at each one's lead time, shown
  once even with several tabs open.

## The web app

- **Every page in a sidebar**: Operate (Operate, Digital, Tune & SWR, Contest), Log (Logbook, QSL Cards, Awards, Map),
  Station (Rigs, Memories, Scanner, Noise, Antennas, Performance, Station Profiles, Station Computer, Settings) and
  Activity (Spots & Propagation, Satellites, Nets & Skeds, Part 97).
- **Pages appear when they can be used**: Memories once a channel exists, Scanner and Noise once a rig is set to
  rigctld with an address; until then they are listed under "Not in use yet".
- **UTC clock** (HH:MM:SS and date) always on screen.
- **Versions**: the client, server and each station app's version at the bottom of the sidebar, with a reload link when
  the page is older than the server.
- **Search** with Ctrl K (or `/`): pages and callsigns, with a call's history and lookup, log it, see it in the
  logbook, open it on QRZ, and a Halt TX action. Nothing in it tunes or transmits.
- **Works on a phone**: a top bar with menu, transmit meter, clock and search; Digital rows become cards.
- **Accessible**: a skip link, labelled regions, the page name announced to screen readers, the window title following
  the page.
- **Says when the server is down**, and checks again every 5 seconds.
- **Confirmations** as small notes at the bottom of the screen.
- **A page that fails** does not blank the rest of the app.
- **Radio pages go grey** with a Restart radio card while the radio is not answering.

## Setup and settings

- **Setup wizard** on a new server, each step saved as you go
    - Before you transmit: the control operator warning to read and accept, your license class, and whether to report
      your decodes to PSK Reporter.
    - Your station: callsign, profile name, grid (or from your device's location) and state.
    - LoTW login, with a Test button.
    - LoTW certificate from the browser: upload a `.p12` or ARRL's `.tq6`, or request a new one and download the `.tq5`.
    - Pair the station computer.
    - QRZ, Club Log, HamQTH and World Radio League, optional.
- **Settings page**: logins, keys and options in groups (control operator, LoTW, QRZ, Club Log, HamQTH, World Radio League, server, feeds), each
  checked before it is saved.
    - A QRZ Logbook key per station profile.
    - An environment variable always wins, and its setting shows as locked.
    - Restart from the page when a setting needs it, only while the station is idle and under a supervisor (the
      Docker image is one).
- **Secrets encrypted at rest** with AES-256-GCM and a key made on first run; only the last four characters are ever
  shown.
- **About**: version, commit, database schema, release notes, documentation, the source of the exact version you run,
  and third-party licences.

## Running it

- **The server is one Docker container** from the release's `compose.yaml`: web app on port 8080, the WSJT-X link on UDP
  2237, everything in one volume.
- **Server image** `ghcr.io/gemivnet/w1giv` for amd64 and arm64: runs as a non-root user, with a health check, TrustedQSL's
  library and no TQSL window.
- **Pinned versions**: you choose when to upgrade by changing one line; going back is the same edit, unless the newer
  release changed the database (then restore its backup).
- **Safe database upgrades**: before a newer release changes the log, it is copied to `backups/`; a log from a newer
  release is refused and the backup named.
- **Backups**: the log is one SQLite file; back up the whole data volume (profiles, secrets key, certificate and key
  files with it), as the docs show, with a restore onto a new server.
- **Three ways to run the server**: as released by default; with a Rust front server (`W1GIV_SERVER=rust`); or as one
  Rust program with no Node process (`W1GIV_SERVER=rust-only`, new and opt-in), which serves the Rust web pages, or the
  usual ones with `W1GIV_PAGES=react`. All three work on the same data folder, so switching back needs no conversion.
- **The `rust-only` server guards the log**: station profiles are not saved over a missing or empty `stations.yaml`;
  more than 25 contacts (or 5% of the log) never lose their station without `reassign --allow-unassign`; a contact
  that cannot be read is left out of every upload and export, named in `/api/health`, and never deleted at a service;
  a lost `secret.key` is replaced only after a confirmation on the Settings page; the backup before a database upgrade
  is checked before it gets its name.
- **Configuration** in the app or by environment variables.
- **Nightly jobs**: LoTW, QRZ, Club Log, HamQTH and World Radio League sync at a time you choose, caught up after downtime, retried after an outage,
  with an optional push-monitor heartbeat (Uptime Kuma and the like).
- **Certificate inbox** watched every 5 minutes.
- **Health checks**: `/healthz` (fails when the log cannot be written) and `/api/health` for every outside feed.
- **Stays responsive**: Halt, Tune and other urgent requests never wait on the database; heavy questions run in a worker
  thread.
- **Command line** in the image: `w1giv serve`, `sync`, `pull`, `upload --dry-run`, `requeue`, `import`, `export`,
  `status`, `qsos`, `stations`, `reassign`, `inbox`, `cert`, `qrz`, `clublog`, `hamqth` and `wrl`, sharing the server's data and locks and
  exiting non-zero on failure.
- **HTTP API**: every route the web app uses, documented for your own scripts.

## Security

- **For your private network**: no login, so it belongs behind your router or a VPN, never a forwarded port.
- **Every change needs a custom header** (`X-W1GIV: 1`) that another website cannot send.
- **Foreign origins and cross-site requests refused**.
- **DNS-rebinding guard**: allowed host names pinned with `W1GIV_HOSTS`.
- **Strict security headers**: no framing, no sniffing, no referrer, scripts only from the server itself.
- **Station computers pair** with a one-time code and their own hashed token.
- **Request size limits**.
- **The WSJT-X link** only takes packets from trusted addresses.
- **Security problems** are reported in the open, as an issue or a pull request on GitHub.

## Releases and open source

- **A release on every merge**, with a version, changelog, screenshots from invented demo data and a tag.
- **Images** for amd64 and arm64 with SBOM and provenance attestations.
- **The Windows installer** built, installed, self-tested and removed by CI before release.
- **Signed checksums**: `SHA256SUMS` signed with Ed25519 on every release.
- **Release notes** with install and upgrade steps for the server and both station computers.
- **Checked on every pull request**: lint, types, tests, every page opened in a browser, both images smoke-tested, the
  personal-data checks, CodeQL, dependency review and gitleaks.
- **AGPL-3.0**, with a linking exception for TrustedQSL: the app links to the source of the exact version it runs.
- **Third-party notices** served at `/licenses` and attached to every release.
- **GPL sources** for the bundled WSJT-X and Hamlib published.
- **Independent**: not affiliated with ARRL, QRZ.com, Club Log, HamQTH, World Radio League, the WSJT-X developers, Icom or any other named
  organisation.
