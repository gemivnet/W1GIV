//! What every screen shows, panel by panel: REAL (from the backend: the log, LoTW, a feed, a radio) or MOCK
//! (invented data under the `Mock` chip of ui.rs). Port of web/src/sources.ts, kept in step with it.
//! `tests/sources-check.mjs` checks this list against the code: a screen file that renders `<Mock` must list a mock
//! panel here; one listed as all real must not. Update this file in the same change that wires a panel to a real API.

pub enum Source {
    Real(&'static str),
    Mock(&'static str),
}
pub struct Panel {
    pub panel: &'static str,
    pub source: Source,
}
pub struct Screen {
    pub key: &'static str,
    pub file: &'static str,
    pub route: &'static str,
    pub panels: &'static [Panel],
}
impl Panel {
    pub fn is_mock(&self) -> bool {
        matches!(self.source, Source::Mock(_))
    }
}

pub static SOURCES: &[Screen] = &[
    Screen {
        key: "operate",
        file: "Operate.tsx",
        route: "/",
        panels: &[
            Panel {
                panel: "Station, rig, antenna header",
                source: Source::Real("/api/stations (live station)"),
            },
            Panel {
                panel: "Clock",
                source: Source::Real("browser clock"),
            },
            Panel {
                panel: "Log a contact, now or another time",
                source: Source::Real("POST /api/logentry"),
            },
            Panel {
                panel: "Recent",
                source: Source::Real("/api/qsos"),
            },
            Panel {
                panel: "Worked before",
                source: Source::Real("/api/qsos?call="),
            },
            Panel {
                panel: "Lookup",
                source: Source::Real("/api/lookup/:call"),
            },
            Panel {
                panel: "Up next: contest",
                source: Source::Real("/api/contests"),
            },
            Panel {
                panel: "Radio panel (VFO, S meter)",
                source: Source::Real("/api/rigs/active/stream (rigctld), manual otherwise"),
            },
            Panel {
                panel: "Spots (needed)",
                source: Source::Real("/api/spots?needed=true"),
            },
            Panel {
                panel: "Conditions",
                source: Source::Real("/api/solar (N0NBH hamqsl.com)"),
            },
            Panel {
                panel: "Up next: satellite pass",
                source: Source::Real("/api/sats/next"),
            },
            Panel {
                panel: "Up next: next followed net",
                source: Source::Real("/api/nets/next"),
            },
        ],
    },
    Screen {
        key: "digital",
        file: "Digital.tsx",
        route: "/digital",
        panels: &[
            Panel {
                panel: "Recent contacts",
                source: Source::Real("/api/qsos?limit=5"),
            },
            Panel {
                panel: "Contact strip, band activity, passband, In QSO, halt, held QSOs",
                source: Source::Real(
                    "/api/wsjtx (WSJT-X UDP link: decodes, status, Reply, Halt Tx, logged ADIF)",
                ),
            },
            Panel {
                panel: "Who can hear you, best next call, why a try failed, bands, quiet spots, session, missed today, decode history",
                source: Source::Real(
                    "/api/digital (advice only, from saved decodes, PSK Reporter and the log; the page works without it)",
                ),
            },
            Panel {
                panel: "Band and power",
                source: Source::Real("/api/rigs/active/stream, POST /api/rigs/active/set"),
            },
            Panel {
                panel: "RX audio meter, HamAlert flag",
                source: Source::Real(
                    "/api/noise/audio (the radio's receive audio, from the station app), /api/spots?source=hamalert",
                ),
            },
            Panel {
                panel: "Heard by",
                source: Source::Real("/api/psk (PSK Reporter)"),
            },
            Panel {
                panel: "Sounds",
                source: Source::Real("made in the browser from the state above"),
            },
            Panel {
                panel: "SSTV tab: switch over, coming in, pictures, Log, Reply",
                source: Source::Real(
                    "/api/sstv, /api/sstv/live.png, /api/sstv/images (decoded from the station app's receive audio), POST /api/logentry",
                ),
            },
            Panel {
                panel: "SSTV tab: send a picture, photos",
                source: Source::Real(
                    "POST /api/sstv/send (played and keyed by the station app), /api/sstv/photos",
                ),
            },
            Panel {
                panel: "SSTV tab: the ISS",
                source: Source::Real(
                    "POST /api/sstv/iss (the satellite tracker, receive only), passes from /api/sats data",
                ),
            },
        ],
    },
    Screen {
        key: "tune",
        file: "Tune.tsx",
        route: "/tune",
        panels: &[Panel {
            panel: "Carrier, result, last check per band",
            source: Source::Real(
                "/api/tune, /api/rigs/antennas (keys the active rig through rigctld, reads SWR, forward power, ALC)",
            ),
        }],
    },
    Screen {
        key: "grids",
        file: "Grids.tsx",
        route: "/grids",
        panels: &[
            Panel {
                panel: "Contacts by grid, DXCC entity, CQ zone, ITU zone, state and province, per band",
                source: Source::Real(
                    "/api/maps (the log); outlines /maps/*.json (scripts/build-maps.ts)",
                ),
            },
            Panel {
                panel: "Heard by me, heard me (24 h to all)",
                source: Source::Real(
                    "/api/maps (WSJT-X decodes, PSK Reporter, WSPRnet, kept in heard_daily)",
                ),
            },
            Panel {
                panel: "New grids heard now",
                source: Source::Real("/api/digital/advice (WSJT-X decodes)"),
            },
        ],
    },
    Screen {
        key: "contest",
        file: "Contest.tsx",
        route: "/contest",
        panels: &[
            Panel {
                panel: "Contest calendar",
                source: Source::Real("/api/contests (WA7BNM RSS)"),
            },
            Panel {
                panel: "Log it (rules and mode for a calendar row)",
                source: Source::Real("/api/contest/match"),
            },
            Panel {
                panel: "Contest logging, score, rate, mults needed, Cabrillo",
                source: Source::Real(
                    "/api/contest/sessions (also writes the main log; start and end from /api/contests)",
                ),
            },
            Panel {
                panel: "Band map (assisted only)",
                source: Source::Real("/api/contest/sessions/:id/bandmap (live spots)"),
            },
            Panel {
                panel: "F-keys (CW)",
                source: Source::Real("POST /api/rigs/active/morse (rigctld send_morse)"),
            },
        ],
    },
    Screen {
        key: "logbook",
        file: "Logbook.tsx",
        route: "/logbook",
        panels: &[Panel {
            panel: "Everything",
            source: Source::Real(
                "/api/qsos, /api/facets, /api/logentry (add, imports and undo), POST /api/sync, POST /api/qrz/sync, POST /api/clublog/sync, POST /api/hamqth/sync, POST /api/wrl/sync (list rows carry the Club Log, HamQTH and World Radio League state, ?clublog=, ?hamqth= and ?wrl= filter); status card: /api/status, /api/health, /api/qrz, /api/clublog, /api/hamqth, /api/wrl",
            ),
        }],
    },
    Screen {
        key: "qso",
        file: "QsoDetail.tsx",
        route: "/qso/:id",
        panels: &[
            Panel {
                panel: "Contact, station, confirmations, fields",
                source: Source::Real(
                    "/api/qsos/:id, /api/qsos?call=, PUT /api/logentry/:id, /api/logentry/neighbors/:id",
                ),
            },
            Panel {
                panel: "Lookup, resolved DXCC entity",
                source: Source::Real("/api/lookup/:call (QRZ, FCC license data, callook, cty)"),
            },
            Panel {
                panel: "Paper card",
                source: Source::Real("/api/qsl/desk/station, /api/qsl/desk/received"),
            },
            Panel {
                panel: "Do they send cards, and the mark",
                source: Source::Real("/api/qsl/desk/station, /api/qsl/desk/mark"),
            },
        ],
    },
    Screen {
        key: "qsl",
        file: "Qsl.tsx",
        route: "/qsl",
        panels: &[
            Panel {
                panel: "LoTW confirmations and counts",
                source: Source::Real("/api/qsos?confirmed=true&sort=qsl, /api/status"),
            },
            Panel {
                panel: "QSOs, To write, copy sheet, To mail, Waiting, Received, checks and marks, pictures, paper awards, settings",
                source: Source::Real("/api/qsl/desk (this server only)"),
            },
            Panel {
                panel: "Manager and notes on a card, labels, return address, older scans",
                source: Source::Real("/api/qsl (cards, scans, labels, settings)"),
            },
        ],
    },
    Screen {
        key: "awards",
        file: "Awards.tsx",
        route: "/awards",
        panels: &[
            Panel {
                panel: "Behind a state, entity, zone or grid",
                source: Source::Real(
                    "/api/awards/detail (contacts that count, live spots that would fill it)",
                ),
            },
            Panel {
                panel: "Missing entities",
                source: Source::Real("/api/awards/missing (cty country list less what is worked)"),
            },
            Panel {
                panel: "DXCC, WAS, by band, entities",
                source: Source::Real(
                    "/api/awards (DXCC field, else the cty resolver; confirmed = LoTW, QRZ or either, as picked)",
                ),
            },
            Panel {
                panel: "VUCC, WAZ",
                source: Source::Real("/api/awards (GRIDSQUARE 6m and up, CQZ else resolver)"),
            },
        ],
    },
    Screen {
        key: "rigs",
        file: "Rigs.tsx",
        route: "/rigs",
        panels: &[
            Panel {
                panel: "Rig list, detail, presets, add / edit / remove / make active",
                source: Source::Real("/api/rigs, /api/rigs/antennas (rig inventory)"),
            },
            Panel {
                panel: "Live frequency, mode, S meter, power, SWR, tune",
                source: Source::Real(
                    "/api/rigs/stream, POST /api/rigs/:id/set (rigctld on the shack Pi)",
                ),
            },
        ],
    },
    Screen {
        key: "memories",
        file: "Memories.tsx",
        route: "/memories",
        panels: &[
            Panel {
                panel: "Channel library, per-radio channel plans, CHIRP CSV import / export",
                source: Source::Real("/api/rigs/memories, /api/rigs/memories.csv"),
            },
            Panel {
                panel: "Read from / write to the radio",
                source: Source::Real(
                    "/api/rigs/:id/radio (memories over rigctld: set_mem, vfo_op FROM_VFO / TO_VFO)",
                ),
            },
        ],
    },
    Screen {
        key: "scanner",
        file: "Scanner.tsx",
        route: "/scanner",
        panels: &[Panel {
            panel: "Scan setup, now hearing, activity log",
            source: Source::Real("/api/scanner (steps a rig over rigctld)"),
        }],
    },
    Screen {
        key: "noise",
        file: "Noise.tsx",
        route: "/noise",
        panels: &[
            Panel {
                panel: "Quick check: the hot spots of the house noise, per thing switched",
                source: Source::Real(
                    "/api/noise (quick), POST /api/noise/quick (the hot spots from two full scans, receive only)",
                ),
            },
            Panel {
                panel: "Listening now: receive audio noise, a value a second",
                source: Source::Real(
                    "/api/noise/audio (the radio's receive audio, from the station app)",
                ),
            },
            Panel {
                panel: "Across HF: scan, chart, floor per band",
                source: Source::Real(
                    "/api/noise, /api/noise/scans/:id, POST /api/noise/scan (steps the active rig over rigctld, receive only; S-meter and receive audio)",
                ),
            },
            Panel {
                panel: "While you operate: floor per band and antenna setup, over time",
                source: Source::Real(
                    "/api/noise (S-meter read in the quiet end of FT8 / FT4 periods)",
                ),
            },
        ],
    },
    Screen {
        key: "lab",
        file: "AntennaLab.tsx",
        route: "/antenna-lab",
        panels: &[
            Panel {
                panel: "Antennas (add / edit / delete)",
                source: Source::Real("/api/rigs/antennas"),
            },
            Panel {
                panel: "NanoVNA: calibrate, measure, live SWR, scans and comparisons",
                source: Source::Real(
                    "/api/vna/* (the NanoVNA on the shack PC, through the station app)",
                ),
            },
        ],
    },
    Screen {
        key: "perf",
        file: "Performance.tsx",
        route: "/performance",
        panels: &[
            Panel {
                panel: "Compare, trend (against the neighbors)",
                source: Source::Real(
                    "/api/perf/compare, /api/perf/daily (PSK Reporter, wspr.live, WSJT-X decodes, transmissions)",
                ),
            },
            Panel {
                panel: "Antenna variants",
                source: Source::Real("/api/perf/variants"),
            },
            Panel {
                panel: "Always collecting",
                source: Source::Real("/api/perf/status"),
            },
        ],
    },
    Screen {
        key: "stations",
        file: "Stations.tsx",
        route: "/stations",
        panels: &[
            Panel {
                panel: "Configured profiles, counts, certificate",
                source: Source::Real("/api/stations, /api/status"),
            },
            Panel {
                panel: "New, edit, archive profiles; portable and mobile; position",
                source: Source::Real(
                    "POST/PUT/DELETE /api/stations, PUT /api/stations/:id/position (stations.yaml)",
                ),
            },
        ],
    },
    Screen {
        key: "spots",
        file: "Spots.tsx",
        route: "/spots",
        panels: &[
            Panel {
                panel: "Live spots, filters, sources, band activity",
                source: Source::Real(
                    "/api/spots, /api/spots/bands, /api/spots/status (DX cluster, POTA, RBN, HamAlert)",
                ),
            },
            Panel {
                panel: "Needed, new, not confirmed",
                source: Source::Real(
                    "/api/spots awards (counted as on the Awards page; the state from POTA or the lookup cache)",
                ),
            },
            Panel {
                panel: "Tune, Work",
                source: Source::Real("POST /api/rigs/active (rigctld), then the log form"),
            },
            Panel {
                panel: "Alerts",
                source: Source::Real("/api/spots?award=DXCC,WAS&status=new (browser notification)"),
            },
            Panel {
                panel: "Who hears me",
                source: Source::Real("/api/spots/heard (RBN skimmers, needs W1GIV_RBN=1)"),
            },
            Panel {
                panel: "Solar, band conditions",
                source: Source::Real("/api/solar (N0NBH, hamqsl.com)"),
            },
        ],
    },
    Screen {
        key: "sats",
        file: "Satellites.tsx",
        route: "/satellites",
        panels: &[
            Panel {
                panel: "Passes, countdown",
                source: Source::Real("/api/sats/passes?track=0 (CelesTrak elements, SGP4)"),
            },
            Panel {
                panel: "Sky plot",
                source: Source::Real("/api/sats/passes/track (the picked pass)"),
            },
            Panel {
                panel: "Log a satellite contact",
                source: Source::Real("POST /api/qsos"),
            },
            Panel {
                panel: "Uplink, downlink, Doppler",
                source: Source::Real(
                    "/api/sats (SatNOGS DB transmitters), range rate from the pass track",
                ),
            },
            Panel {
                panel: "Remind me before a pass",
                source: Source::Real(
                    "/api/reminders/settings, POST /api/reminders/sats (browser notification)",
                ),
            },
            Panel {
                panel: "Arm Doppler tracking",
                source: Source::Real("/api/sats/track (retunes the rig over rigctld, AOS to LOS)"),
            },
        ],
    },
    Screen {
        key: "rules",
        file: "Rules.tsx",
        route: "/rules",
        panels: &[
            Panel {
                panel: "Section list by subpart, section text, current-as-of date",
                source: Source::Real(
                    "/api/part97, /api/part97/section/:num (47 CFR Part 97 from the eCFR, cached weekly)",
                ),
            },
            Panel {
                panel: "Search",
                source: Source::Real("/api/part97/search?q="),
            },
            Panel {
                panel: "Station note",
                source: Source::Real("/api/part97/section/:num (src/features/part97-notes.ts)"),
            },
        ],
    },
    Screen {
        key: "nets",
        file: "Nets.tsx",
        route: "/nets",
        panels: &[
            Panel {
                panel: "Up next: the next nets in the directory and your own, Tune (a memory channel that holds the net when the active rig has one)",
                source: Source::Real(
                    "/api/nets/next?all=1, /api/rigs/memories, POST /api/rigs/active/memory",
                ),
            },
            Panel {
                panel: "Week and month calendar, detail card, check-in",
                source: Source::Real(
                    "/api/nets/calendar, POST /api/nets/checkins (net directory sheet, your nets, hamfests, satellite passes you set a reminder for)",
                ),
            },
            Panel {
                panel: "Tune, Log",
                source: Source::Real(
                    "POST /api/rigs/active/set, or /api/rigs/active/memory when a memory channel holds the net (rigctld), then the log form",
                ),
            },
            Panel {
                panel: "New net, New sked, Skeds, Your nets",
                source: Source::Real("/api/nets/mine (POST, PUT, DELETE)"),
            },
            Panel {
                panel: "Browse directory",
                source: Source::Real(
                    "/api/nets/directory, POST/DELETE /api/nets/directory/:key/follow",
                ),
            },
            Panel {
                panel: "Upcoming hamfests",
                source: Source::Real("/api/hamfests?upcoming=1 (hamfest sheet)"),
            },
            Panel {
                panel: "Reminders (your nets, followed nets)",
                source: Source::Real("/api/reminders (browser notification)"),
            },
        ],
    },
    Screen {
        key: "setup",
        file: "Setup.tsx",
        route: "/setup",
        panels: &[
            Panel {
                panel: "Steps done and left",
                source: Source::Real("/api/setup"),
            },
            Panel {
                panel: "Station profile",
                source: Source::Real("POST /api/stations"),
            },
            Panel {
                panel: "LoTW, QRZ, Club Log, HamQTH and World Radio League logins, LoTW login test",
                source: Source::Real("/api/settings, POST /api/settings/test/lotw"),
            },
            Panel {
                panel: "Certificate: install a .p12 or .tq6, request a .tq5",
                source: Source::Real(
                    "POST /api/setup/certificate/upload, POST /api/setup/certificate/request",
                ),
            },
            Panel {
                panel: "Pair the station computer",
                source: Source::Real("POST /api/station/pair-code"),
            },
        ],
    },
    Screen {
        key: "settings",
        file: "Settings.tsx",
        route: "/settings",
        panels: &[
            Panel {
                panel: "Settings by group, environment values locked",
                source: Source::Real("/api/settings (GET, PUT)"),
            },
            Panel {
                panel: "QRZ Logbook key per profile",
                source: Source::Real("PUT /api/settings (QRZ_LOGBOOK:<station>), /api/setup"),
            },
            Panel {
                panel: "Restart to apply",
                source: Source::Real("POST /api/restart"),
            },
            Panel {
                panel: "Version, release notes, source",
                source: Source::Real("/api/version"),
            },
        ],
    },
    Screen {
        key: "station",
        file: "Station.tsx",
        route: "/station",
        panels: &[
            Panel {
                panel: "Paired station computers, what each found, job states, version",
                source: Source::Real("/api/station/agents (from each station app's report)"),
            },
            Panel {
                panel: "Radio, sound devices, jobs, updates",
                source: Source::Real("PUT /api/station/agents/:id"),
            },
            Panel {
                panel: "CI-V bus: its port, its radios and whether each answers",
                source: Source::Real(
                    "PUT /api/station/agents/:id (each station app's report: civ)",
                ),
            },
            Panel {
                panel: "Pair a station computer",
                source: Source::Real("POST /api/station/pair-code"),
            },
        ],
    },
];
