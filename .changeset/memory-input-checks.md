---
"w1giv": patch
---

Radios and memories check what they are given. A number that is no radio frequency, offset or channel is refused instead of being saved and breaking the memory list; a list that already holds such an entry reads again, so it can be deleted. A CHIRP import for a radio that does not exist saves nothing, and a row with an offset that does not parse is listed as refused while the other rows are imported. A name that is not text is refused with a clear message. A DCS code kept only in an old entry's notes now keeps the channel receive only on a radio without DCS, and the export no longer writes the code back for it. The memory list and the virtual banks are read at one moment. A radio profile that would not read back as saved is refused, and a radio whose stored profile cannot be read keeps every channel receive only until the profile is saved again. Writing a channel that is receive only on one radio now warns that the radio can still transmit there.
