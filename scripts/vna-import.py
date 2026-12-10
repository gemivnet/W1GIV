#!/usr/bin/env python3
"""Move the desktop NanoVNA tool's saved scans into w1giv (POST /api/vna/import).

    python3 scripts/vna-import.py <tool folder> <server> key=antennaId [key=antennaId ...]
    e.g.  python3 scripts/vna-import.py ./VNA http://localhost:5029 g5rv=1 dualband=2

Reads history/<key>/<run>/run.json and data.npz (no numpy needed: .npz is a zip of .npy arrays), sends each run once
(the run id is the import key, so running it again skips what is already there), then pins each place's baseline
from baseline*.txt. Prints one line per run.
"""
from __future__ import annotations

import ast
import json
import struct
import sys
import urllib.request
import zipfile
from pathlib import Path


def read_npy(raw: bytes) -> list:
    if raw[:6] != b"\x93NUMPY":
        raise ValueError("not a .npy array")
    major = raw[6]
    hlen, off = (struct.unpack("<H", raw[8:10])[0], 10) if major == 1 else (struct.unpack("<I", raw[8:12])[0], 12)
    head = ast.literal_eval(raw[off:off + hlen].decode("latin1"))
    data = raw[off + hlen:]
    if head.get("fortran_order"):
        raise ValueError("fortran-order arrays are not supported")
    n = 1
    for d in head["shape"]:
        n *= d
    kind = head["descr"]
    if kind == "<f8":
        return list(struct.unpack(f"<{n}d", data[:8 * n]))
    if kind == "<c16":
        v = struct.unpack(f"<{2 * n}d", data[:16 * n])
        return [complex(v[2 * i], v[2 * i + 1]) for i in range(n)]
    raise ValueError(f"unsupported array type {kind}")


def load_npz(path: Path) -> dict[str, list]:
    with zipfile.ZipFile(path) as z:
        return {name[:-4]: read_npy(z.read(name)) for name in z.namelist() if name.endswith(".npy")}


def post(url: str, body: dict) -> dict:
    req = urllib.request.Request(url, data=json.dumps(body).encode(), method="POST",
                                 headers={"Content-Type": "application/json", "X-W1GIV": "1"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.loads(r.read())


def main(argv: list[str]) -> int:
    if len(argv) < 4:
        print(__doc__)
        return 2
    root, server = Path(argv[1]), argv[2].rstrip("/")
    targets = dict(a.split("=", 1) for a in argv[3:])
    for key, antenna in targets.items():
        folder = root / "history" / key
        ids: dict[str, int] = {}
        runs = sorted((p for p in folder.iterdir() if (p / "run.json").is_file()), key=lambda p: p.name)
        for run in runs:
            doc = json.loads((run / "run.json").read_text(encoding="utf-8"))
            arrays = load_npz(run / "data.npz")
            sweeps = []
            for s in doc["sweeps"]:
                k = s["key"]
                out = {"name": s["name"], "f": arrays[f"{k}_f"]}
                if f"{k}_g" in arrays:
                    out["re"] = [round(g.real, 6) for g in arrays[f"{k}_g"]]
                    out["im"] = [round(g.imag, 6) for g in arrays[f"{k}_g"]]
                else:
                    for attr, name in (("rl", "rl"), ("rl_lo", "rlLo"), ("rl_hi", "rlHi")):
                        if f"{k}_{attr}" in arrays:
                            out[name] = [round(x, 4) for x in arrays[f"{k}_{attr}"]]
                sweeps.append(out)
            source = {"scan": "tool"}.get(doc.get("source", "scan"), doc.get("source", "file"))
            body = {"taken": doc["when"], "location": doc.get("location", "shack"), "source": source, "note": doc.get("note", ""),
                    "spots": doc.get("spots", []), "meta": doc.get("meta", {}), "importKey": f"vnatool:{key}:{doc['id']}", "sweeps": sweeps}
            r = post(f"{server}/api/vna/import?antenna={antenna}", body)
            ids[doc["id"]] = r["id"]
            print(f"{key} {doc['id']}: scan {r['id']}{' (already there)' if r.get('duplicate') else ''}")
        for marker in folder.glob("baseline*.txt"):
            want = marker.read_text(encoding="utf-8").strip()
            if want in ids:
                post(f"{server}/api/vna/scans/{ids[want]}/baseline", {})
                print(f"{key}: baseline {want} -> scan {ids[want]}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
