// What every screen shows, panel by panel: REAL (from the backend: the log, LoTW, a feed, a radio) or MOCK
// (invented data from web/src/mock/, shown under the <Mock /> chip). test/sources.test.ts checks this list against
// the code: a screen that imports from mock/ must list a mock panel here and render <Mock />; one listed as all
// real must not touch mock/. Update this file in the same change that wires a panel to a real API.

export type Source =
  | { panel: string; real: string } // real: which API or feed it reads
  | { panel: string; mock: string }; // mock: what it waits for

export const SOURCES: Record<string, { file: string; route: string; panels: Source[] }> = {
  operate: { file: 'Operate.tsx', route: '/', panels: [
    { panel: 'Station, rig, antenna header', real: '/api/stations (live station)' },
    { panel: 'Clock', real: 'browser clock' },
    { panel: 'Log a contact, now or another time', real: 'POST /api/logentry' },
    { panel: 'Recent', real: '/api/qsos' },
    { panel: 'Worked before', real: '/api/qsos?call=' },
    { panel: 'Lookup', real: '/api/lookup/:call' },
    { panel: 'Up next: contest', real: '/api/contests' },
    { panel: 'Radio panel (VFO, S meter)', real: '/api/rigs/active/stream (rigctld), manual otherwise' },
    { panel: 'Spots (needed)', real: '/api/spots?needed=true' },
    { panel: 'Conditions', real: '/api/solar (N0NBH hamqsl.com)' },
    { panel: 'Up next: satellite pass', real: '/api/sats/next' },
    { panel: 'Up next: next followed net', real: '/api/nets/next' },
  ] },
  digital: { file: 'Digital.tsx', route: '/digital', panels: [
    { panel: 'Recent contacts', real: '/api/qsos?limit=5' },
    { panel: 'Contact strip, band activity, passband, In QSO, halt, held QSOs', real: '/api/wsjtx (WSJT-X UDP link: decodes, status, Reply, Halt Tx, logged ADIF)' },
    { panel: 'Who can hear you, best next call, why a try failed, bands, quiet spots, session, missed today, decode history', real: '/api/digital (advice only, from saved decodes, PSK Reporter and the log; the page works without it)' },
    { panel: 'Band and power', real: '/api/rigs/active/stream, POST /api/rigs/active/set' },
    { panel: 'Heard by', real: '/api/psk (PSK Reporter)' },
    { panel: 'Sounds', real: 'made in the browser from the state above' },
    { panel: 'SSTV tab: switch over, coming in, pictures, Log, Reply', real: '/api/sstv, /api/sstv/live.png, /api/sstv/images (decoded from the station app\'s receive audio), POST /api/logentry' },
    { panel: 'SSTV tab: send a picture, photos', real: 'POST /api/sstv/send (played and keyed by the station app), /api/sstv/photos' },
    { panel: 'SSTV tab: the ISS', real: 'POST /api/sstv/iss (the satellite tracker, receive only), passes from /api/sats data' },
  ] },
  tune: { file: 'Tune.tsx', route: '/tune', panels: [
    { panel: 'Carrier, result, last check per band', real: '/api/tune, /api/rigs/antennas (keys the active rig through rigctld, reads SWR, forward power, ALC)' },
  ] },
  grids: { file: 'Grids.tsx', route: '/grids', panels: [
    { panel: 'Contacts by grid, DXCC entity, CQ zone, ITU zone, state and province, per band', real: '/api/maps (the log); outlines /maps/*.json (scripts/build-maps.ts)' },
    { panel: 'Heard by me, heard me (24 h to all)', real: '/api/maps (WSJT-X decodes, PSK Reporter, WSPRnet, kept in heard_daily)' },
    { panel: 'New grids heard now', real: '/api/digital/advice (WSJT-X decodes)' },
  ] },
  contest: { file: 'Contest.tsx', route: '/contest', panels: [
    { panel: 'Contest calendar', real: '/api/contests (WA7BNM RSS)' },
    { panel: 'Log it (rules and mode for a calendar row)', real: '/api/contest/match' },
    { panel: 'Contest logging, score, rate, mults needed, Cabrillo', real: '/api/contest/sessions (also writes the main log; start and end from /api/contests)' },
    { panel: 'Band map (assisted only)', real: '/api/contest/sessions/:id/bandmap (live spots)' },
    { panel: 'F-keys (CW)', real: 'POST /api/rigs/active/morse (rigctld send_morse)' },
  ] },
  logbook: { file: 'Logbook.tsx', route: '/logbook', panels: [{ panel: 'Everything', real: '/api/qsos, /api/facets, /api/logentry (add, imports and undo), POST /api/sync, POST /api/qrz/sync, POST /api/clublog/sync, POST /api/hamqth/sync, POST /api/wrl/sync (list rows carry the Club Log, HamQTH and World Radio League state, ?clublog=, ?hamqth= and ?wrl= filter); status card: /api/status, /api/health, /api/qrz, /api/clublog, /api/hamqth, /api/wrl' }] },
  qso: { file: 'QsoDetail.tsx', route: '/qso/:id', panels: [
    { panel: 'Contact, station, confirmations, fields', real: '/api/qsos/:id, /api/qsos?call=, PUT /api/logentry/:id, /api/logentry/neighbors/:id' },
    { panel: 'Lookup, resolved DXCC entity', real: '/api/lookup/:call (QRZ, FCC license data, callook, cty)' },
    { panel: 'Paper card', real: '/api/qsl/qso/:id' },
  ] },
  qsl: { file: 'Qsl.tsx', route: '/qsl', panels: [
    { panel: 'LoTW confirmations and counts', real: '/api/qsos?confirmed=true&sort=qsl, /api/status' },
    { panel: 'Paper and bureau cards, postage, scans, suggestions, labels', real: '/api/qsl (cards, scans, labels)' },
  ] },
  awards: { file: 'Awards.tsx', route: '/awards', panels: [
    { panel: 'Behind a state, entity, zone or grid', real: '/api/awards/detail (contacts that count, live spots that would fill it)' },
    { panel: 'Missing entities', real: '/api/awards/missing (cty country list less what is worked)' },
    { panel: 'DXCC, WAS, by band, entities', real: '/api/awards (DXCC field, else the cty resolver; confirmed = LoTW, QRZ or either, as picked)' },
    { panel: 'VUCC, WAZ', real: '/api/awards (GRIDSQUARE 6m and up, CQZ else resolver)' },
  ] },
  rigs: { file: 'Rigs.tsx', route: '/rigs', panels: [
    { panel: 'Rig list, detail, presets, add / edit / remove / make active', real: '/api/rigs, /api/rigs/antennas (rig inventory)' },
    { panel: 'Live frequency, mode, S meter, power, SWR, tune', real: '/api/rigs/stream, POST /api/rigs/:id/set (rigctld on the shack Pi)' },
  ] },
  memories: { file: 'Memories.tsx', route: '/memories', panels: [
    { panel: 'Channel library, per-radio channel plans, CHIRP CSV import / export', real: '/api/rigs/memories, /api/rigs/memories.csv' },
    { panel: 'Read from / write to the radio', real: '/api/rigs/:id/radio (memories over rigctld: set_mem, vfo_op FROM_VFO / TO_VFO)' },
  ] },
  scanner: { file: 'Scanner.tsx', route: '/scanner', panels: [{ panel: 'Scan setup, now hearing, activity log', real: '/api/scanner (steps a rig over rigctld)' }] },
  noise: { file: 'Noise.tsx', route: '/noise', panels: [
    { panel: 'Quick check: the hot spots of the house noise, per thing switched', real: '/api/noise (quick), POST /api/noise/quick (the hot spots from two full scans, receive only)' },
    { panel: 'Listening now: receive audio noise, a value a second', real: '/api/noise/audio (the radio\'s receive audio, from the station app)' },
    { panel: 'Across HF: scan, chart, floor per band', real: '/api/noise, /api/noise/scans/:id, POST /api/noise/scan (steps the active rig over rigctld, receive only; S-meter and receive audio)' },
    { panel: 'While you operate: floor per band and antenna setup, over time', real: '/api/noise (S-meter read in the quiet end of FT8 / FT4 periods)' },
  ] },
  lab: { file: 'AntennaLab.tsx', route: '/antenna-lab', panels: [
    { panel: 'Antennas (add / edit / delete)', real: '/api/rigs/antennas' },
    { panel: 'NanoVNA: calibrate, measure, live SWR, scans and comparisons', real: '/api/vna/* (the NanoVNA on the shack PC, through the station app)' },
  ] },
  perf: { file: 'Performance.tsx', route: '/performance', panels: [
    { panel: 'Compare, trend (against the neighbors)', real: '/api/perf/compare, /api/perf/daily (PSK Reporter, wspr.live, WSJT-X decodes, transmissions)' },
    { panel: 'Antenna variants', real: '/api/perf/variants' },
    { panel: 'Always collecting', real: '/api/perf/status' },
  ] },
  stations: { file: 'Stations.tsx', route: '/stations', panels: [
    { panel: 'Configured profiles, counts, certificate', real: '/api/stations, /api/status' },
    { panel: 'New, edit, archive profiles; portable and mobile; position', real: 'POST/PUT/DELETE /api/stations, PUT /api/stations/:id/position (stations.yaml)' },
  ] },
  spots: { file: 'Spots.tsx', route: '/spots', panels: [
    { panel: 'Live spots, filters, sources, band activity', real: '/api/spots, /api/spots/bands, /api/spots/status (DX cluster, POTA, RBN)' },
    { panel: 'Needed, new, not confirmed', real: '/api/spots awards (counted as on the Awards page; the state from POTA or the lookup cache)' },
    { panel: 'Tune, Work', real: 'POST /api/rigs/active (rigctld), then the log form' },
    { panel: 'Alerts', real: '/api/spots?award=DXCC,WAS&status=new (browser notification)' },
    { panel: 'Who hears me', real: '/api/spots/heard (RBN skimmers, needs W1GIV_RBN=1)' },
    { panel: 'Solar, band conditions', real: '/api/solar (N0NBH, hamqsl.com)' },
  ] },
  sats: { file: 'Satellites.tsx', route: '/satellites', panels: [
    { panel: 'Passes, countdown', real: '/api/sats/passes?track=0 (CelesTrak elements, SGP4)' },
    { panel: 'Sky plot', real: '/api/sats/passes/track (the picked pass)' },
    { panel: 'Log a satellite contact', real: 'POST /api/qsos' },
    { panel: 'Uplink, downlink, Doppler', real: '/api/sats (SatNOGS DB transmitters), range rate from the pass track' },
    { panel: 'Remind me before a pass', real: '/api/reminders/settings, POST /api/reminders/sats (browser notification)' },
    { panel: 'Arm Doppler tracking', real: '/api/sats/track (retunes the rig over rigctld, AOS to LOS)' },
  ] },
  rules: { file: 'Rules.tsx', route: '/rules', panels: [
    { panel: 'Section list by subpart, section text, current-as-of date', real: '/api/part97, /api/part97/section/:num (47 CFR Part 97 from the eCFR, cached weekly)' },
    { panel: 'Search', real: '/api/part97/search?q=' },
    { panel: 'Station note', real: '/api/part97/section/:num (src/features/part97-notes.ts)' },
  ] },
  nets: { file: 'Nets.tsx', route: '/nets', panels: [
    { panel: 'Up next: the next nets in the directory and your own, Tune (a memory channel that holds the net when the active rig has one)', real: '/api/nets/next?all=1, /api/rigs/memories, POST /api/rigs/active/memory' },
    { panel: 'Week and month calendar, detail card, check-in', real: '/api/nets/calendar, POST /api/nets/checkins (net directory sheet, your nets, hamfests, satellite passes you set a reminder for)' },
    { panel: 'Tune, Log', real: 'POST /api/rigs/active/set, or /api/rigs/active/memory when a memory channel holds the net (rigctld), then the log form' },
    { panel: 'New net, New sked, Skeds, Your nets', real: '/api/nets/mine (POST, PUT, DELETE)' },
    { panel: 'Browse directory', real: '/api/nets/directory, POST/DELETE /api/nets/directory/:key/follow' },
    { panel: 'Upcoming hamfests', real: '/api/hamfests?upcoming=1 (hamfest sheet)' },
    { panel: 'Reminders (your nets, followed nets)', real: '/api/reminders (browser notification)' },
  ] },
  setup: { file: 'Setup.tsx', route: '/setup', panels: [
    { panel: 'Steps done and left', real: '/api/setup' },
    { panel: 'Station profile', real: 'POST /api/stations' },
    { panel: 'LoTW, QRZ, Club Log, HamQTH and World Radio League logins, LoTW login test', real: '/api/settings, POST /api/settings/test/lotw' },
    { panel: 'Certificate: install a .p12 or .tq6, request a .tq5', real: 'POST /api/setup/certificate/upload, POST /api/setup/certificate/request' },
    { panel: 'Pair the station computer', real: 'POST /api/station/pair-code' },
  ] },
  settings: { file: 'Settings.tsx', route: '/settings', panels: [
    { panel: 'Settings by group, environment values locked', real: '/api/settings (GET, PUT)' },
    { panel: 'QRZ Logbook key per profile', real: 'PUT /api/settings (QRZ_LOGBOOK:<station>), /api/setup' },
    { panel: 'Restart to apply', real: 'POST /api/restart' },
    { panel: 'Version, release notes, source', real: '/api/version' },
  ] },
  station: { file: 'Station.tsx', route: '/station', panels: [
    { panel: 'Paired station computers, what each found, job states, version', real: '/api/station/agents (from each station app\'s report)' },
    { panel: 'Radio, sound devices, jobs, updates', real: 'PUT /api/station/agents/:id' },
    { panel: 'CI-V bus: its port, its radios and whether each answers', real: 'PUT /api/station/agents/:id (each station app\'s report: civ)' },
    { panel: 'Pair a station computer', real: 'POST /api/station/pair-code' },
  ] },
};

export const isMock = (s: Source): s is { panel: string; mock: string } => 'mock' in s;
