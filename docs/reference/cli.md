---
description: The w1giv command line, run inside the server container.
---

# Command line

Run it inside the container: `docker compose exec w1giv w1giv <command>`.

`w1giv serve | sync [--no-upload] | pull | upload [--dry-run] | requeue | import <files...> | status [--json] |
qsos [-s station] [-n N] | export [-s station] | stations | reassign | inbox | cert list|request|import|backup |
qrz sync [-s station] [--retry-errors] | qrz status [--json] | clublog sync [--retry-errors] [--allow-deletes] |
clublog status [--json] | hamqth sync [--retry-errors] [--allow-deletes] [--replace] | hamqth status [--json] | wrl sync [--retry-errors] [--allow-deletes] | wrl status [--json]`

