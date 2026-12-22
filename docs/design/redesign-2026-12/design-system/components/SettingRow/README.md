Setting row holds one setting: name and consequence on the left, its control on the right.

`section > ui-group-head + ui-group > ui-row`. Inside a row: `ui-row-text` with `ui-row-title` and `ui-row-desc`, then `ui-row-end`.

- One line of description, and only if the name does not already say it.
- Switches and selects save at once. Number fields that belong together share a `ui-row-foot` with Save.
- `ui-row-sub` indents a row that depends on the one above; `ui-row-off` dims its title while unavailable.
- Never nest a group in a group.
