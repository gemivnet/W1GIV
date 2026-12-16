// Station notes for the Part 97 page: a short plain note shown above a section's text, saying what the rule means for
// this station. Keyed by section number; an empty string shows nothing. Every fact here was checked against the eCFR
// text of 2026-12-10; a reading that goes beyond the text says so. Keep notes free of personal data (public repo). If
// the FCC amends one of these sections, read the new text before trusting its note.
export const PART97_NOTES: Record<string, string> = {
  '97.3':
    'Three definitions decide how this station may run. Local control (31): the control operator works the station directly. ' +
    'Remote control (39): through a control link. Automatic control (6): the rules are met without the control operator at a control point. ' +
    'The control point (14) is wherever the control operator function is performed.',
  '97.101':
    'Good amateur practice, and (d): no willful interference. Calling a station in the middle of its contact with someone else is what ' +
    'the Digital page now avoids: such a station is waited for and called once it is free.',
  '97.105':
    'You, as control operator, must make sure the station operates properly at once, whatever the type of control. ' +
    'Halt (or Esc) on the Digital page, or Halt Tx in WSJT-X, stops a transmission.',
  '97.109':
    'Under local or remote control the control operator must be at the control point. Only stations this part names may be ' +
    'automatically controlled; for FT8 that is 97.221. Our reading: using the site while you are at it, watching and able to halt, is ' +
    'local or remote control; letting it call CQ or answer callers while nobody is at a control point is automatic control. The FCC has ' +
    'not ruled on software like this by name.',
  '97.119':
    'Your call sign at the end of each communication and at least every 10 minutes. Standard FT8 messages carry your call in every ' +
    'transmission. Free text may not, so do not end a contact on free text that leaves your call out.',
  '97.221':
    'Automatic control of a data emission is allowed on 6 m and shorter wavelengths, and on HF only in the segments listed in (b). ' +
    'The usual FT8 frequencies (3.573, 7.074, 10.136, 14.074, 18.100, 21.074, 24.915 and 28.074 MHz) are all outside them. ' +
    'Elsewhere on HF, (c) allows it only while responding to a station under local or remote control, with no transmission over 500 Hz wide.',
  '97.301':
    'Your bands are in the table for your license class: (b) Amateur Extra, (c) Advanced, (d) General, (e) Technician and Novice; (a) adds 6 m and up for every class. ' +
    'The continental US is in ITU Region 2. Set your class in Settings and the site keeps WSJT-X inside it.',
  '97.305':
    'FT8 is a data emission. On HF it may go out in the RTTY and data segments of (c): for example all of 80 m and 30 m, ' +
    '7.000 to 7.125 MHz on 40 m, 14.00 to 14.15 MHz on 20 m, and on 60 m only 5.332, 5.348, 5.373, 5.405 MHz and 5.3515 to 5.3665 MHz.',
  '97.307':
    'In those HF segments (f)(3) limits a data emission to 2.8 kHz wide. An FT8 signal is about 50 Hz wide. Spurious emissions on HF ' +
    'must be at least 43 dB down for a transmitter installed after January 1, 2003 (d).',
  '97.313':
    'Use the least power that does the job (a). The limit is 1.5 kW PEP (b), and 200 W PEP on 10.10 to 10.15 MHz (c)(1). On 60 m: ' +
    '100 W ERP on 5.332, 5.348, 5.373 and 5.405 MHz, and 9.15 W ERP in 5.3515 to 5.3665 MHz (i), with a half-wave dipole counted as 0 dBd.',
};
