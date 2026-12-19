---
description: Upgrade W1GIV, go back to an earlier release, and back up and restore its data.
---

# Upgrading and backups

## Upgrade

Releases are on [GitHub](https://github.com/gemivnet/W1GIV/releases), each with its changes. The server never
updates itself: you choose when. Pick a quiet moment, since a restart interrupts a contact under way.

```sh
cd w1giv
sed -i 's/^W1GIV_VERSION=.*/W1GIV_VERSION=1.2.0/' .env
docker compose pull && docker compose up -d
docker compose exec w1giv w1giv status
```

Settings, About shows the version running. The station computers follow on their own, at their next idle moment
([Windows](station/windows.md#updates), [Linux](station/linux.md#updates)).

## When a release changes the database

The log records which database layout it has. When a newer release changes it, the server first copies the whole
log to `backups/pre-v<new version>-schema<old>.sqlite` in the data folder, then changes it. Those copies are never
deleted by W1GIV.

## Going back

Set the older `W1GIV_VERSION` and `docker compose up -d`. If the newer release had changed the database, the older one
refuses to start and names the backup to restore: stop the server, copy that backup over `w1giv.sqlite`, start it.
Anything logged since the upgrade is then only in LoTW, QRZ, Club Log, HamQTH and World Radio League, and comes back with the next sync, except
what had not been uploaded anywhere yet.

## Backups

Everything is in the data volume: the log (`w1giv.sqlite`), `stations.yaml`, your settings and `secret.key`, the LoTW
certificate (`tqsl/`) and its `.p12` backups. Back up the whole volume, with the server stopped or with SQLite's own
backup:

```sh
docker compose exec w1giv sh -c 'cd /data && node -e "new (require(\"node:sqlite\").DatabaseSync)(\"w1giv.sqlite\").exec(\"VACUUM INTO \x27w1giv-backup.sqlite\x27\")"'
docker run --rm -v w1giv_w1giv-data:/data -v "$PWD":/out busybox tar czf /out/w1giv-data.tgz -C /data .
```

The second line writes the whole volume to `w1giv-data.tgz`. The archive holds your LoTW signing key and your saved
passwords: keep it somewhere private ([Security](security.md)).

## Restore on a new server

Put `compose.yaml` and `.env` in place, create the volume by starting once (`docker compose up -d`, then
`docker compose down`), unpack the archive into it, and start again:

```sh
docker run --rm -v w1giv_w1giv-data:/data -v "$PWD":/in busybox tar xzf /in/w1giv-data.tgz -C /data
docker compose up -d
```
