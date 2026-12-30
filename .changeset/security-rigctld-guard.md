---
"w1giv": patch
---

The station app now stands in front of rigctld on port 4532 and passes on only rig commands, so a web page open on the radio computer cannot reach the radio, and it puts the radio back to receive if the app ends or hangs. It also stops reading a download or a server answer that grows past a limit. After the update, Windows may ask once, or need you, to allow W1GIV Station through the firewall (private networks only) before the server reaches the radio again.
