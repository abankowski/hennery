# A subagent's text apart from the root's reply

Screenshots from `web/e2e/subagent-text-captures.spec.ts` (`HENNERY_SUBAGENT_CAPTURES=<dir>`), deterministic fixtures over the real embedded bundle: a Grok Build 1.0.116 session whose two background subagents (a titled "Scout" and an untitled one) stream their text, thoughts and tool calls on the root's connection. Taken on `fix/grok-child-text` at 01156ade (on `feat/usage-without-summary` 6d5688e0).

| Shot | What it shows |
| --- | --- |
| `subagent-text-1280-light.png` | Desktop, light, the turn's tail as the session opens (from the Scout's first message to the root's closing one): the root's messages stay their own around the subagents' entries; each subagent entry carries a chip with its name ("Scout" from its `subagent_update` title, "Subagent" for the untitled one); the subagents' tool calls are grouped apart from the root's. |
| `subagent-text-1280-dark.png` | The same in the dark theme: the chips use the theme's tokens, no colour of their own. |
| `subagent-text-390-light.png` | Phone (390 px), light, the tail of the turn as the session opens: the chips stay legible at that width, a long title would be cut with an ellipsis while the chip's number stays visible. |
| `subagent-text-390-dark.png` | The same tail in the dark theme. |
| `subagent-text-390-light-top.png` | Phone, light, scrolled to the top: the prompt, the root's first message, the two subagent entries ("Scout" and "Untitled subagent", both running) and the first chipped entries under them. |
| `subagent-text-390-dark-top.png` | The same top in the dark theme. |

Not shown: a subagent's question or permission request (asked as before, a collector `pending_opened`), and a live Grok session (the dispatcher runs the probe).
