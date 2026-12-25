# Reviewed control tables

Each JSON file here is the payload of one table: what pressing a control of an
application does. A table only counts after the publisher key of a release signed
it and it was installed in `guardrails/` beside the control helper. No release
does that yet, so every press on the screen still asks a person.

| Table | Reviewer | Date | Seen on | Decision |
| --- | --- | --- | --- | --- |
| `apple-calculator` 1 | Claude Code (an AI, not a person) | 2026-12-25 | Calculator 12.0, macOS 27.2.1 | 20 keys change only the calculation on the screen |

**How Calculator was reviewed.** The identifiers were read from the running
application. The app then pressed 7, plus, 8 and equals after a person approved
each step, and the display showed the sum. The other 16 keys were judged by their
name and were not pressed. `Delete` and `AllClear` remove digits of the current
calculation and no file or history. The button for the sidebar has no identifier, the
mode button opens a menu, and the window buttons belong to the system. They are
left out and stay with a person. The table ends before version 12.1, so an update
of Calculator needs a new review.
