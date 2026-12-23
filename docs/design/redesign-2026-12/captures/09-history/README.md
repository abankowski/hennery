# Slice 9 captures: conversation history

Screenshots of the implementation on branch `ui-redesign/09-history`,
taken by `web/e2e/redesign9-captures.spec.ts` (`HENNERY_REDESIGN9_CAPTURES`)
from routed fixtures, to compare with the boards `History`, `HistoryOlder`,
`HistoryStates`, `HistoryLimit`, `HistoryLimitDark`, `HistoryPhone` and
`SettingsHatHistory`. Each screen at 1280 px light, 1280 px dark and 390 px
light: `<screen>-<width>-<theme>.png`.

| Screen | What it shows | Board |
| --- | --- | --- |
| `history` | A turn of 2,410 entries opened at its end, the strip naming the turn | History |
| `history-older` | The skeleton while older entries load | HistoryOlder, HistoryStates |
| `history-error` | "Could not load older entries." with Try again | HistoryStates |
| `history-limit` | The limit card for a running turn (2,000 of 4,310 loaded) | HistoryLimit, HistoryLimitDark, HistoryPhone |
| `history-limit-finished` | The same card for a finished turn | HistoryStates |
| `history-latest` | "Latest 14 new entries" while scrolled up | HistoryStates |
| `settings-hat-history` | The hat page's Conversation history group | SettingsHatHistory |

Taken at `edd0ff06`, after the review's fixes: the strip's text and time
meet the rows' column edges at 1280 px, and the hat page's "Entries per
turn" row stacks without a gap on a phone.

Differences from the boards: times and dates follow the browser's locale
(`05:10 AM`, `December 23, 12:32 PM`), tool rows show the tool's title and
command as the transcript does today (the boards' grouped "Ran 48 commands"
rows are a later slice), and the phone's pill reads "Latest 14 new".
