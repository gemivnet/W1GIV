// The control operator and safety texts shown before the station can transmit (setup wizard, first Call CQ). The
// same words are in README.md, docs/ and the Windows installer's licence page: change them everywhere together.
// Source: the legal audit of 2026-12-16 (47 CFR 97.103, 97.105, 97.109, 97.213, 97.221, AGPL-3.0 sections 15-16);
// the 97.221 sentence was checked against the rule text (its (c) allows answering a station under local control).

export const CONTROL_OPERATOR =
  'W1GIV can key your transmitter. It answers callers, calls CQ again after a contact and tunes the radio. You are the ' +
  'control operator and you are responsible for every transmission (47 CFR 97.103, 97.105). Use these features only ' +
  'while you are at a control point, watching and able to stop the station at once. Unattended operation is automatic ' +
  'control, which 47 CFR 97.221 allows for FT8 only on 6 m and up, in the HF segments it lists, and elsewhere only to ' +
  'answer a station that is itself under local or remote control (never on the 60 m channels). Calling CQ anywhere ' +
  'else on HF needs you at the control point. W1GIV does not check your license class unless you set it. This ' +
  'software comes with no warranty of ' +
  'any kind, and its authors are not liable for any damage or rule violation from its use (AGPL-3.0, sections 15 and 16).';

export const NO_LOGIN =
  'W1GIV has no login. Anyone who can reach it on your network can make your station transmit. Keep it on a private ' +
  'network you control, never forward its port to the internet, and use a VPN for remote access.';

export const NOT_US =
  'W1GIV\'s built-in rule checks (60 m, power, license class, the Part 97 page) follow US rules only. Your own license ' +
  'and your country\'s rules apply, and they may forbid features that US rules allow.';

export const PSK_REPORTER =
  'Report the stations you decode to PSK Reporter? This publishes your call sign, grid square and antenna on ' +
  'pskreporter.info.';

export const CQ_PROMISE = 'I will stay at this page while W1GIV calls CQ and answers. If I leave, I will press Stop CQ or Halt.';

/** Stored per browser once the operator has ticked CQ_PROMISE. */
export const CQ_ACK_KEY = 'w1giv-cq-ack';
