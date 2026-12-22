Status badge states where something is, with an icon, a word and a fixed colour.

Classes `ui-status ui-status-<family>`. Maps to `components/ui/Badge.tsx`; `background` is added here, Work already uses its colours.

Work states: queued `idle`, working `run`, waiting `background`, blocked `wait`, paused `park`, done `run` with a check, cancelled `park`. Use the full word in a header; in dense lists the icon alone may stand if the group heading carries the word.
