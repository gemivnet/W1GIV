# w1giv

## 1.23.1

### Patch Changes

- c146958: Digital: a row that asks "Click again to drop" keeps its height, so the rows below it no longer move up under the pointer
- c146958: Updated libraries in the Rust programs: aes-gcm 0.11, sha2 0.11 and brotli 9. Passwords and keys saved before still open
- c146958: A certificate backup that is already installed is counted as installed by the Rust server, instead of being retried and logged as a failure every 6 hours

## 1.23.0

### Minor Changes

- 93ed028: Calling CQ: a station that answers is sent the report twice before a newer caller is taken, and one that was left is still answered with RR73 when its R-report comes. Such a station stays under "Calling you" and can be clicked.

## 1.22.0

### Minor Changes

- 25ec006: Digital: a station that sends its R-report again after your RR73 gets the RR73 once more by itself. It goes out again only once, and not after Halt or once you have called someone else.

## 1.21.1

### Patch Changes

- 860edc4: The DX cluster setting takes several nodes, comma-separated: when one drops or stays silent after login, the next is tried.
- 6ce1d13: The transmit drive is remembered per band and set again on a band change, so the first transmissions on a band no longer go out short of power or with too much ALC.
- 6ce1d13: Last calls: a station that had finished with someone else when you called is no longer said to have been "already working" a station it had only called earlier. The Rust server takes several DX cluster nodes too.

## 1.21.0

### Minor Changes

- f03ddac: The chance of an answer is averaged with a second model, a random forest grown from your own history of calls. The This session panel shows how the new chance does against the old one as calls come in. `W1GIV_CHANCE_FOREST=off` turns it off.

### Patch Changes

- f03ddac: Call CQ starts with the next period: the station app sets even or odd before Enable Tx, and a CQ pressed during any transmission waits for its end. After our RR73 the next caller is answered and a click goes at once, without waiting for their 73 (the contact is still held from the log until it comes or you log it). The distance of a station stays when its grid is no longer among the decodes on the page: the last one it sent, else its callbook address. Our RR73 is not sent again by itself. A station's grid counts for 3 hours, both for being offered on Digital and for the grid written to the log. The logbook and a contact's page show a distance too when no grid was sent, measured to the callbook address and saying so. Last calls shows a call as soon as their next period has gone by. A station heard far from its callbook address shows the state of the grid it sends, not just the country.

## 1.20.1

### Patch Changes

- ae85625: QRZ confirmations download again (QRZ stopped answering the old request), a foreign station no longer shows a United States mailing city, and a station can be marked "Does QSL via manager".
- 58f2e74: The contact strip shows what you just clicked instead of the station before it. A card that arrives: tick every contact it names (date, time, band, mode and reports shown), and only those count as confirmed by it. This session: a call with another station worked in between is one call, "transmit was off" is gone from Last calls, QSOs an hour and stations called are counted right, and tail-ends are left out of the answer rate. QRZ confirmations now bring the other station's state, so a state QRZ has confirmed counts.

## 1.20.0

### Minor Changes

- 434245a: QSL Cards is now a line of stages: QSOs, To write, To mail, Waiting and Received, with each card in exactly one of them. The copy sheet marks a card written only with its button, never with a swipe or an arrow key. Pages open faster: a smaller download, and quicker Performance, Awards, Map and Memories pages. When reading QRZ stops for the day, the settings always say why.

## 1.19.2

### Patch Changes

- 6bf6d23: The QSL Cards pages answer about ten times faster: what they are made from is kept until something in it changes, and the license files are read before the page is opened, after a start and when a new license build comes.

## 1.19.1

### Patch Changes

- 7efdcf2: New look (Stylesheet 2.0): raised cards and side list, the library's search box, tabs and menus. Controls stay where they were.

## 1.19.0

### Minor Changes

- d4d9726: HamAlert alerts as a fourth spot source, with a sound, a desktop notice and a flag on Digital. A receive audio meter on
  Digital and a dot in the top bar. The Windows station app restarts the radio's USB sound card by itself when it stops
  sending audio (after a one-time setup as administrator), and the server keeps each dropout with the last transmission.
- 779694e: Band activity shows signal bars, 1 to 4, beside each station's dB.

### Patch Changes

- 79b7bfc: The Rust server no longer keeps the memory of every large answer it has made: on a busy station it could grow past the container's 2 GB and be restarted in the middle of operating. The Logbook fits a laptop screen again: the sync buttons are one Sync menu, and the filters for the log services and archive stations are under More filters.
- 779694e: When the station you called answers in the same period as somebody else who calls you, the one you called is answered, even when the other is decoded first.
- Bump thiserror from 2.0.23 to 2.0.24 in /rust in the minor-and-patch group (#85)
- Bump base64 from 0.22.1 to 0.23.1 in /rust (#86)
- ca2689b: The HamAlert username check reads characters, so the server's own source check (replies read with a size limit) passes again.
- 8e7cd87: A callsign looked up in the local FCC license data no longer loads its whole file into memory: the first card check after a start takes about 5 seconds instead of 25 with a log of a few thousand contacts, and the Rust server gives freed memory back to the system every minute.
- 19963f8: Band activity on the Digital page uses two colors: red for a station calling you, blue for one you need (a new DXCC, zone or state). Everything else is plain, best first in each period, and a tail-end carries a small "Tail" tag.

## 1.18.2

### Patch Changes

- Bump the minor-and-patch group in /rust with 2 updates (#74)
- Bump sha1 from 0.10.7 to 0.11.0 in /rust (#75)
- 9644a12: Bump the minor-and-patch group with 4 updates
- Bump the minor-and-patch group with 4 updates (#72)
- Bump the minor-and-patch group with 5 updates (#79)
- a0a6c6a: The published compose file runs the server read-only, without extra rights and with a memory limit, and listens on IPv4 only (or on the one address in `W1GIV_BIND`). Releases wait for the Rust tests.
- a0a6c6a: Answers from outside services are limited in size and checked before use, redirects are followed only where they are safe, and a bad date from LoTW no longer stops later downloads.
- a0a6c6a: Programs that only claim to be WSJT-X can do less: Enable Tx and the tuner are not pressed while two computers send as WSJT-X, the radio's own dial decides whether a band change is real, Halt goes to every sender heard in the last 10 minutes, a flood of contacts or decodes no longer fills the log, and an answer is not replied to when nobody has used a page or WSJT-X lately. Two computers of your own: name each address in W1GIV_WSJTX_ALLOW. Satellite tracking sets only uplinks on the satellite segments (not AO-7 mode B on 432 MHz), says so when it does not, and keeps the frequencies a pass was started with. Reload pages left open: an old page no longer counts as somebody being there, and a CQ run would end. Halt also stops an Enable Tx that comes on up to 5 seconds later because the press was still on its way, and a server clock set back by more than 2 seconds halts everything.
- a0a6c6a: Once a station computer is paired, its audio, noise and NanoVNA reports are taken only with its token. The W1GIV Station app already sends it; the older helper scripts have to be replaced by the app.
- a0a6c6a: The Linux station installer and updater now run only an image listed in the release's signed checksums, the container
  drops its capabilities, `W1GIV_RIGCTLD_BIND` limits where rigctld is published, and the build's package checks are
  stricter. Run the new installer once on an existing Linux station.
- a0a6c6a: A radio's rigctld address with leading zeros (`010.0.0.1`, which a system reads as 8.0.0.1) is refused, and a radio given by name is connected to only when the name leads to a private network address.
- a0a6c6a: The station app now stands in front of rigctld on port 4532 and passes on only rig commands, so a web page open on the radio computer cannot reach the radio, and it puts the radio back to receive if the app ends or hangs. It also stops reading a download or a server answer that grows past a limit. After the update, Windows may ask once, or need you, to allow W1GIV Station through the firewall (private networks only) before the server reaches the radio again.
- a0a6c6a: Uploads are now limited to what an honest one holds: noise sweeps and audio, certificate files, SSTV audio and analyzer imports. Received SSTV pictures are not saved while the disk with the log has under 1 GB free.

## 1.18.1

### Patch Changes

- c19235f: Updated dependencies: commander 15 for the command line, ESLint 10 for the code checks.

## 1.18.0

### Minor Changes

- 656bd79: A third way to run the server, `W1GIV_SERVER=rust-only`: one Rust program with no Node process. It is opt-in; the default and `rust` work as before. See rust/SWITCH.md.

### Patch Changes

- b7bbbc4: QSL cards: every station in the lists and its details has a link to its QRZ page.
- 656bd79: The Rust server no longer tries a certificate file that is installed already every six hours, writing a failure each time.

## 1.17.0

### Minor Changes

- d90d09e: Station computer: the Rust station app is released beside the TypeScript one (its own Windows installer and `-rust` images), with a way over and back. No station moves by itself. A WSJT-X path set on the Station Computer page is now looked for at once.

### Patch Changes

- d90d09e: Station app: more ways a transmitter could be left on are closed (a lost server, a container stop, a refused unkey, sleep, logoff, a hung sound player or process list), and on Windows a crashed or failed new version no longer leaves the station off.
- d90d09e: Station app: a rigctld that goes silent while WSJT-X holds the key is replaced, the note that the radio may be keyed survives a crash or an update, a restart with the server away can still unkey, a fresh WSJT-X is not restarted in the middle of a transmission, a start missed on a failed look is made, an older installer no longer leaves two apps running, and a failed download on Linux is tried again.
  
  Also: an update that was put back on a Windows computer because it did not stay up is not installed there again by itself, and an install that fails part way starts the station app again.
- d90d09e: Station app: after losing the server, Halt Tx is tried again until the button was really pressed (it counted as done when no WSJT-X window was found), and a hung or failed look at the running programs no longer holds it back.
  
  Station app: a radio that did not confirm it went back to receive is sent the unkey again every few seconds until it does.
  
  Station app: a picture that cannot be played no longer keys the radio first.
  
  Station app: a restart of WSJT-X takes PTT off after closing it, as Start WSJT-X does.
- d90d09e: Station app: rigctld is never stopped or restarted while the radio may be keyed: a picture is ended, WSJT-X halted and the radio read back on receive first, also after WSJT-X was closed.
  
  Station app (Windows): Halt Tx finds every WSJT-X window without listing programs, reads Enable Tx back, and a Halt that hung never presses later.
  
  Station app: a version that did not install is not installed again at once after the restart, and less often after three tries.
  
  Station app (TypeScript): a second station app for the same folder, this one or the Rust one, does not start.
  
  Station app: before keying for a picture the playback device is opened, not only looked up.
  
  Station app: a WSJT-X that quits while its settings wait, or after an error, is noticed too, and the radio unkeyed.
- d90d09e: A server stopped in the instant a sync ended no longer leaves the sync's lock behind, which held up the next sync for two minutes.

## 1.16.1

### Patch Changes

- 820886c: A QSL card that confirms several contacts stays one card, with its pictures, when those contacts are deleted and put back in any order.

## 1.16.0

### Minor Changes

- bae11dc: A paper QSL card manager at `/next/qsl` (with the Rust server): who replies direct and why, what to send first for new
  states and countries, a "does not direct QSL" mark that only you set, a copy sheet for writing cards by hand, tracking
  with stamps and reply rates, scans of paper and electronic cards, and states and countries confirmed on paper.

## 1.15.4

### Patch Changes

- e36b009: Rust server: right after a start the power boost counts as off until its setting has been read.

## 1.15.3

### Patch Changes

- 59a1165: With no license class set, FCC license data (or a station file) that cannot be read now refuses tune, the radio's
  tuner and CW instead of checking nothing. No data installed, or a callsign that is not in it, works as before.

## 1.15.2

### Patch Changes

- ac90791: The boxes for adding and changing a QSO (callsign, date, reports, grid, name, QTH, state) have the same look as every other box again.

## 1.15.1

### Patch Changes

- 9dd2ad4: SSTV: a picture stopped while the station computer is still fetching its sound file no longer keys the radio for a moment afterwards. The station app asks the server once more right before it keys, and without an answer it does not key.

## 1.15.0

### Minor Changes

- 80d62ab: New look, and a dark theme that follows your device. Buttons, fields, panels, tables and dialogs now come from the Stylesheet design system, labels are in sentence case, and the map, waterfall and band colors have dark versions. The web fonts are gone: the app uses your system's own.

### Patch Changes

- 4637d3c: Bump actions/upload-pages-artifact from 5.0.0 to 5.0.1
- bb6f9e2: Bump the minor-and-patch group with 3 updates
- 80d62ab: Uploads are no longer sent twice after a restart, a paused machine or two syncs at once. A sync that was held up and finds that another took over sends nothing, to LoTW, QRZ, Club Log, HamQTH or World Radio League. If LoTW was sent contacts and never answered (the server restarted or the connection broke), they wait an hour and for a later download that does not show them before they go again. The page says that they wait, the monitor is not told of a failure, and a sync runs by itself the same day to send them, at most twice; after that they go at the nightly sync or a sync by hand. A sync that stops half way because the server restarts is run again after the start, one that finds another running waits for it instead of being skipped, and a run that stopped frees its lock after 2 minutes instead of 2 hours. Uploads sent very slowly are given up on, many large ones at once no longer fill the memory, and a save already received is finished when the server is stopped.
- 80d62ab: Radios and memories check what they are given. A number that is no radio frequency, offset or channel is refused instead of being saved and breaking the memory list; a list that already holds such an entry reads again, so it can be deleted. A CHIRP import for a radio that does not exist saves nothing, and a row with an offset that does not parse is listed as refused while the other rows are imported. A name that is not text is refused with a clear message. A DCS code kept only in an old entry's notes now keeps the channel receive only on a radio without DCS, and the export no longer writes the code back for it. The memory list and the virtual banks are read at one moment. A radio profile that would not read back as saved is refused, and a radio whose stored profile cannot be read keeps every channel receive only until the profile is saved again. Writing a channel that is receive only on one radio now warns that the radio can still transmit there.
- 80d62ab: QRZ error texts no longer show the QRZ password or session key, and the Settings page shows no "last four" hint for a secret shorter than 8 characters.
- 80d62ab: QSL settings are saved all together or not at all, and a scan that cannot be deleted keeps its picture.
- 80d62ab: The Rust server can run the live spots (the DX cluster and Reverse Beacon Network logins, Parks on the Air, and the pages made from them) as its unit `spots`. It is off unless named in `W1GIV_RUST_OWNS`.
- 80d62ab: Settings refuses a time zone written in a form that can be read two ways (`CST`, `est5edt`, `+05:00`): use a zone name such as America/Denver.
- 80d62ab: Antenna analyzer: a marker on the very last frequency of a sweep now shows the impedance of that point, not of one near the start.

## 1.14.12

### Patch Changes

- c5c15bb: CW from the site follows your license class, and Halt ends it.
  
  - A CW text is refused outside your license class's part of the band, before the operator warning is accepted, and when the class that is set cannot be read.
  - Halt TX and a server shutdown stop CW that the radio's keyer is still sending. A stop the radio does not take is tried three times, then the radio is unkeyed and the page says so.
  - Halt TX also ends a tune, a sweep and the tuner, also when it is pressed before they have keyed the radio. "Stop auto TX" lets a WSJT-X transmission, a tune and CW finish.
  - With no WSJT-X linked, Halt says so when the radio did not confirm that a tune or a picture is off the air.
  - After an SSTV picture that ran to its end the page says so when the radio still transmits; when the station app could not confirm its unkey, the server keeps unkeying.
  - A Halt during a press of the tuner no longer cuts the tune asked for after it.
  - An unkey that got no answer and is carried out late is no longer taken for the radio receiving.
  - A radio that keys when a noise scan switches its tuner back on, or that goes on transmitting after an SSTV picture was stopped, is held and unkeyed until it stops, also while the log is busy.
  - The NanoVNA measures nothing while a tune, the tuner, an SSTV picture or CW from the site may have the radio on the air.
  - Decodes waiting to be saved are kept when the log cannot be opened for a moment.
  - An SSTV picture is refused before the operator warning is accepted and while the NanoVNA measures.
  - Nothing new is keyed once the server is stopping, and the container gets 20 seconds to stop.

## 1.14.11

### Patch Changes

- 5777646: Tune and the tuner button now ask the radio itself whether the carrier is off, and keep unkeying until it says so. A TUNE press the radio does not answer is unkeyed too. Scans, satellite tracking and memory jobs never retune a radio that may be transmitting. Stopping CW no longer waits for other commands. Tune and the tuner button work only after the operator warning is accepted.
  
  The last tune results load again after a tune. A contact marked busted no longer counts as worked when the Digital page explains how your calls went. A damaged held contact no longer keeps the others from the log. PSK Reporter reports stay readable with a very long antenna name.
  
  Halt TX works while WSJT-X is closed or restarting: a CQ planned for its return is dropped. One WSJT-X that cannot be reached no longer costs the others their repeated Halt, and a click just before Halt no longer stops the repeats. A transmission that moves outside your license class or the 60 m rules is halted, not only one that starts there, and a license class that cannot be read stops every transmission. A CQ is resumed after a WSJT-X restart only while somebody is at a page. A station you click goes before the server's own answer to a caller. Contacts kept while the log could not be written are never lost to an unreadable file or listed twice.

## 1.14.10

### Patch Changes

- c1fb16c: At the end of an SSTV picture the station app unkeys the radio at once, also when the sound player hangs, and says so when the radio does not confirm it. Two station apps on one computer no longer share a picture's file. A DX cluster node or POTA answer that never ends no longer slows the server down.

## 1.14.9

### Patch Changes

- 9e1979a: A spot with a callsign of absurd length can no longer hold the server up, and a spot with an impossible time is dropped. "Spot me" never sends again because a line from the cluster looked like a refusal, recognises its own spot after such a line, and says so when the cluster closes the connection before answering.

## 1.14.8

### Patch Changes

- 52e10c1: A crafted DX cluster line can no longer hold the server up, and one malformed POTA entry no longer fails the whole poll. "Spot me" now says why it did not send (too soon, or the cluster is not connected), sends once when pressed twice, and no longer takes another station's comment for a refusal.

## 1.14.7

### Patch Changes

- 92e04a6: The nightly sync no longer stops coming when another program is writing to the log just as a run ends: the next night, and the retry after a failure, are always set.

## 1.14.6

### Patch Changes

- e42eead: Fixing contest contacts no longer loses what you typed. A call, band, mode, time, frequency or report corrected on the
  QSO page now reaches the contest log, and a contact moved to a band the contest does not have stops counting. A correction in the contest log keeps the comment, notes, name, power and looked-up details of the
  contact (what described the old station is dropped when the call changes), and never drops a paper card.
  
  Also: two programs writing the log at once can no longer store one contact twice; serial numbers and the numbers of
  contest logs, cards and scans are never used again; control characters cannot add lines to a Cabrillo file; a scan has
  to be the image type it says it is; a typed date more than a week from the rest of a contest log is asked about.

## 1.14.5

### Patch Changes

- 93d02ce: PSK Reporter's live feed: when more than 300 reports arrive at once, all of them are kept. A performance period for a date that does not exist, or in a time zone 12 hours ahead of UTC or more, no longer hangs.

## 1.14.4

### Patch Changes

- facfff7: Map: the "Both" choice under Confirmed by is gone; Either, LoTW, QRZ and Club Log stay. A browser that had Both picked shows Either.

## 1.14.3

### Patch Changes

- 054f478: Station app: once the app is stopping, keying the radio for an SSTV picture makes no new try, so a slow radio cannot be keyed after the stop's unkey.

## 1.14.2

### Patch Changes

- 58bb7d5: Station app: when the app is told to stop while a key for an SSTV picture is still on its way to the radio, it waits for it (5 s at most) and unkeys once more before exiting.

## 1.14.1

### Patch Changes

- 74ddbaa: Station app: an SSTV picture still being fetched or keyed when the app stops no longer keys the radio; a key already sent is taken off before the app exits.

## 1.14.0

### Minor Changes

- 40c3db3: SSTV, a tab of the Digital page: Switch to SSTV holds WSJT-X and tunes the band's SSTV frequency, pictures in 14 modes are decoded on the server from the station app's receive audio and kept, one-click logging prefilled from the FSK ID, CQ, Reply and 73 cards over your own photos sent only on Send (keyed by the station app, stopped by Stop or Halt), and Listen to the ISS with Doppler, receive only.

## 1.13.2

### Patch Changes

- 014f946: World Radio League: each station profile gets a logbook of its own, named after it (one of that name already there is
  used). With a single profile, the default or only logbook is used first, as before. A QSO whose profile changes moves
  to the new logbook. The database layout changes (schema 6): the log is copied to `backups/` first.

## 1.13.1

### Patch Changes

- 1ce7582: Operate, Spots: a long reason ("DXCC not confirmed") no longer slides over the call and the mode; it wraps instead.

## 1.13.0

### Minor Changes

- 195d00d: World Radio League: every QSO of every profile goes to one logbook of your account, with the nightly sync or the Sync WRL
  button. Set an API key under Settings (a free account is enough). A Logbook column and filter, a line on the status card
  and the QSO page show what is there. The database layout changes (schema 5): the log is copied to `backups/` first, and
  an older version refuses to open it afterwards.

## 1.12.1

### Patch Changes

- a87672a: Logbook and Operate: the LoTW, QRZ, Club Log and HamQTH state of each contact is an icon instead of a word, with the
  words on hover and a key under the Logbook. A Club Log or HamQTH match has an
  icon of its own, apart from a confirmation. The QSO page keeps the words.

## 1.12.0

### Minor Changes

- 0508beb: HamQTH: every QSO of every profile goes to the HamQTH log of its callsign, with the nightly sync or the Sync HamQTH
  button. Set an API key, or your callsign and password, under Settings. A Logbook column and filter, a line on the status
  card and the QSO page show what is there and what the other station's HamQTH log has too (shown only, never counted for
  awards). A log on HamQTH that W1GIV did not put there is never replaced. The database layout changes (schema 4): the log
  is copied to `backups/` first, and an older version refuses to open it afterwards.

## 1.11.0

### Minor Changes

- 135d9a5: Digital: a station with no grid known (none in its message, none heard from it in 24 hours) cannot call you or be
  tail-ended: its calls to you, CQs and 73 rows are not listed and nothing answers it by itself. Special event, compound
  and /M calls, which cannot send a grid, are exempt. The dupe check also takes the grid from the last 24 hours only. The
  station app now notices WSJT-X quitting when it was already running as the app started.

## 1.10.0

### Minor Changes

- 4a49db7: Digital: a station already worked on this band in a data mode, from where it is now, is never listed (calls to you
  included) and never answered by itself. A new grid, a POTA activation, or a mobile or portable call from another grid
  is not a dupe, and such a station is a normal row instead of a grey one.

## 1.9.0

### Minor Changes

- 08f9fd6: Start WSJT-X from the site: when WSJT-X has quit or stopped sending, the Digital page and the Station Computer page
  offer Start WSJT-X, and the station app reports WSJT-X as not running instead of "started".

## 1.8.5

### Patch Changes

- 60327bb: Digital: when WSJT-X has decoded nothing and the station app's receive audio meter has had no audio either for 30 seconds, the page says the radio's sound card has stopped and to turn the radio off and on, instead of suggesting a WSJT-X restart that cannot help.

## 1.8.4

### Patch Changes

- 4ef38ae: Station app: a disconnect says what went. A port still there with no sound card of any kind is the Windows session (Remote Desktop takes its sound until someone logs in at the PC), not the radio; the log used to say the port was gone.

## 1.8.3

### Patch Changes

- c889682: Tests: the Digital "our own fault" test no longer fails when a 15 s period boundary falls in the middle of it.

## 1.8.2

### Patch Changes

- 65f0fd0: Automatic transmit drive: at most one change per transmission. The level moved every 2 s within one (27, 23, 25, 27, 23%), which kept the ALC jumping.

## 1.8.1

### Patch Changes

- e87b05c: Automatic transmit drive: judged on the median of a transmission's ALC and power readings from 4 s in, never on one reading. A single ALC spike turned the drive down while the output was short of the power set.

## 1.8.0

### Minor Changes

- 5bf0b6f: Nets: an Up next card with the next nets from the whole directory and your own, and Tune selects the memory channel that holds a net (frequency, mode and tone) when the active rig has one. Memory channels can be selected through the API. A repeater shift left on the radio turns Enable Tx off and is cleared before FT8 goes out.

## 1.7.1

### Patch Changes

- b7b0af7: Radio memories: a Heard or Worked mark no longer moves an entry to the top of its virtual banks. Every virtual bank keeps
  its own order on every radio (an air bank laid out by airport stays that way); the mark shows on the entry, and a full
  bank still never offers a verified entry to take out.

## 1.7.0

### Minor Changes

- 1d298b1: Radio memories: virtual banks. A virtual bank is a named run of channels on a radio ("2 m repeaters" on 001-036), kept
  by W1GIV; the same name on several radios is kept in the same order on each. Entries marked Heard or Worked come
  first in every virtual bank, moving an entry moves it on every radio with that bank, a new entry goes at the end on the
  radios ticked, a full bank names the unverified entry that could make room (a verified one is never taken out), and a
  layout repacks a radio with 2 free channels per bank, shown before it is applied. On the Memories page: channels
  grouped by virtual bank with up and down, a virtual bank editor ("Make from categories" makes them from what is on a
  radio without moving anything), and "Add to virtual bank" on a selected entry.
  
  Radio profiles: a radio can count channels from 0 and show the plain number while its banks are only blocks it steps
  through (the IC-R7100's memories 000-899 in banks of 100).
  
  Database schema 3: a new table, rigs_vbanks. The log is copied to backups/ before 3 first opens it.

## 1.6.1

### Patch Changes

- 269f49d: Radio memories: the CHIRP CSV export writes each channel's power in watts ("5W", "0.125W") from the radio's power list,
  where it wrote the level name ("HIGH"), which CHIRP refuses, dropping every row. A CHIRP CSV read into a radio maps its
  watts back to the radio's nearest level.

## 1.6.0

### Minor Changes

- afb9541: Map: "Confirmed by" has a Club Log choice. A region counts as confirmed when one of its contacts was matched by Club Log against the other station's log. Map only: the Awards page and Digital never count Club Log. Each region's contact list now names Club Log beside LoTW and QRZ.

## 1.5.0

### Minor Changes

- 1961c7e: Memories: one frequency library that holds everything a radio memory can (duplex with split and receive only, CTCSS both ways, DCS both ways with polarity, CHIRP cross modes, step, filter, data mode, skip, D-STAR calls), each entry's position with distance and direction from home (the new Home position setting, else the home grid's centre), and a Verified mark (Heard or Worked, with the radio and the date; the Scanner only suggests). Categories replace groups on the page (the API keeps `group` and adds `category`). Rigs: a memory profile per radio (name length, transmit ranges, banks such as A-E of 99 so channels show as A23, the modes, tones and steps its channels store, scan lists, power levels, per-channel settings) and reference fields (hardware, firmware and flash date, bootloader, serial, cable, service notes). Putting an entry on a radio follows its profile: a frequency or mode it cannot hold is refused with the reason, what only transmitting needs (a tone it lacks, a split, a long offset, a frequency outside its transmit ranges) leaves the channel receive only on that radio, a long name gets a short channel name that can be edited, and channel settings are set per channel. CHIRP CSV reads and writes every column. Older logs move DCS, cross tone and Duplex off from the notes into the new fields on first start. The schema version is now 2: the log is copied to `backups/` before the upgrade.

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
