# Backlog B captures: folder rules, values for all hats, "Use X instead"

Screenshots of the implementation on branch `ui-redesign/09-history`
(backlog B of the redesign review), from routed fixtures, each at 1280 px
light, 1280 px dark and 390 px light: `<screen>-<width>-<theme>.png`.

| Screen | What it shows | Spec (env) | Board |
| --- | --- | --- | --- |
| `agent-all` | Claude's All hats tab as a form: "For all hats" with Model set to Opus, the other rows "Same as the host"; the tab counts one value | `redesign6c-captures.spec.ts` (`HENNERY_REDESIGN6C_CAPTURES`) | AgentAll |
| `agent-hat` | Claude in Acme over the values for all hats: Model's unset choice reads "Opus (for all hats)" | same | AgentHat |
| `agent-compare` | The Compare table with its All hats column filled (Opus in bold, the hats grey) | same | AgentCompare |
| `session-failed` | A failed Codex session on studio: "Your first message is saved for a new start.", Resume, "Use Claude instead" | `redesign3-captures.spec.ts` (`HENNERY_REDESIGN3_CAPTURES`) | SessionFailed |
| `hat-folders-changed` | The hat's folders page after a 409 `rules_changed`: "These folders changed meanwhile" with "Read them again" | `redesign6-captures.spec.ts` (`HENNERY_REDESIGN6_CAPTURES`) | (no board; the review's folder-rules decision) |

Taken at `91bfd259`. Differences from the boards: the failed session is a
state bar above the composer (as since slice 3), not the full-page block,
so "Start again" is the bar's Resume; the All hats form has no MCP row,
since the MCP source choice is per hat.
