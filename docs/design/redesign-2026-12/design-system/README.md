# Hennery

Hennery is a self-hosted cockpit for coding-agent sessions. One operator watches many sessions across hosts and hats, and is interrupted only when a decision is needed. The interface is a quiet instrument panel: neutral surfaces, one accent that belongs to the current hat, and status colours that always mean the same thing.

This system was rebuilt from the code of release 0.17.0 (`web/src/styles/tokens.css`, `web/src/components/ui`). Colours, spacing, radii, fonts and icons are the values in the code. The section "What changed from the code" lists the deliberate differences.

## Principles

1. **Needs you comes first.** What waits for the operator sits at the top and is the only thing in orange (`st-wait-*`). Everything else stays neutral.
2. **One row, one decision.** A setting is a row: name and consequence on the left, control on the right. No floating checkboxes, no form without a frame.
3. **Say the consequence, then show the details.** "Can start sessions without asking you" is on the screen. Scopes, ids and protocol notes sit behind "Technical details".
4. **Choose the hat once.** Everything that depends on a hat lives on that hat's page and takes its accent.
5. **Depth from light, not from lines.** The page is a raised sheet on tinted chrome, and groups lift off it with a soft shadow. Hairlines only separate rows inside a group. Never a card inside a card.
6. **Say where you are once.** The selected rail item names the page, so lists and settings have no title bar. A breadcrumb appears only one level deeper. When the rail is collapsed the page name comes back.

## Colour

- **Surfaces.** `hn-chrome` for the rail and the edge around the page, `hn-bg` for the raised page, `hn-surface` for groups and inputs, `hn-sunken` for headers and disabled controls.
- **Text.** `hn-fg-1` for titles and content, `hn-fg-2` for labels, `hn-fg-3` for hints and metadata. All three pass 4.5:1 on every surface in both themes.
- **Accent.** `hn-accent*`, `hn-selected` and `hn-focus-*` are derived from the hat colour by `web/src/lib/accent.ts`, which checks contrast. The values here are the neutral default, used for "All hats". Never write a fixed blue.
- **Status.** Eight families, `wait run start background idle park fail warn`. Each has `-fg` and `-bg`; most have `-solid`. They never follow the hat. Always pair the colour with an icon and a word.
- **Hat tint.** Project headers and the source strip of a ticket use `hn-accent-wash` of their hat.
- **Usage.** `use-1` to `use-4` belong to usage rings and meters only.
- **Outlines.** `hn-line` separates, `hn-boundary` marks something you can operate.

## Type

Roboto carries headings, labels and prose. Inter carries input values and table cells. System mono carries paths, branches and commands.

Ten styles cover the product. `t-title` appears once per page, `t-section` heads a group, `t-label` names a row or a button, `t-body` is prose, `t-small` explains, `t-caption` is the smallest text a person has to read. `t-overline` (11 px) is only for navigation sections and table headers. Under 768 px inputs use `t-input-touch`.

## Space and shape

- 4 px base. Rows pad `space-3` by `space-4`, groups sit `space-6` apart, page sections `space-8`.
- `radius-sm` for controls, `radius-md` for callouts and list rows, `radius-lg` for groups, `radius-full` for badges and switches.
- Reading width: settings content 720 px, prose 68 characters.
- The raised page is `radius-xl`, groups 14 px.

## Depth

Four levels, never more: chrome, page (`shadow-low`), group (`shadow-card`), floating (`hn-pop-shadow` for menus, `shadow-dialog` for dialogs). A group has a shadow instead of a border. Dark mode adds a light top edge, because a shadow alone is invisible there. What waits for the operator has an orange edge and glow; nothing else glows except the selected ticket and the primary button.

## Logo

The H mark stands alone at the top of the rail, 28 px, beside the search field. The word "Hennery" is used in sentences and on the sign-in page, not as a wordmark in the app.

## Icons

Heroicons 2.2 (MIT), bundled in `web/src/components/ui/Icon.tsx`. Outline 24 drawn at 16 to 20 px in navigation and rows, solid 16 inside status badges. Icons use the text colour. Give each destination its own icon: in the code Work, Sessions and Hats share `rectangle-stack`; use `list-bullet` for Work, `chat-bubble-left-right` for Sessions and `rectangle-stack` for Hats.

## Voice

Plain English, second person, sentence case. Say what happens.

| Instead of | Write |
| --- | --- |
| Allow selected access | Allow access |
| Discard local files and remove worktree | Discard changes and remove |
| 1 retaining session(s) | Used by 1 session |
| Service acceptance does not prove the OS displayed a notification | Last push accepted 3 hours ago |

Dates are relative within a week ("3 hours ago") with the exact time in the tooltip, then "14 Nov 2026".

## Phone

Under 768 px every target is at least 44 px and inputs are 16 px. In code this is a media query; here the class `ui-touch` on a container gives the same sizes.

## What changed from the code

| Token or rule | In the code | Here | Why |
| --- | --- | --- | --- |
| `hn-boundary`, light | `#686869` | `#87878a` | Inputs looked heavier than their content. Still 3.2:1 or better on every light surface. |
| `hn-boundary`, dark | `#a8a8aa` | `#7c7f83` | Same, 3.6:1 or better. |
| Button weight | 700 | 500 | Bold labels competed with row titles. |
| Font sizes | 20 sizes in px, plus a separate rem scale in Work | 7 sizes | One scale for every screen. |
| Smallest text | 8 px | 11 px | Legibility. |
| Rail | White, with borders | Tinted, page raised | The screens looked dry and flat. |
| Groups | Border | `shadow-card` | Same. |
| Hat choice | In the rail and again above the list | One switch in the rail | The two did the same thing. |
| Ghost button | Used for most actions in Settings | Only next to a stronger button | A lone ghost button reads as plain text. |

`hn-accent*` shows the output of `accent.ts` for the default hat, not the fallback literals in `tokens.css`.

## Using it

Components are CSS classes in `components/bundle.css`, with plain HTML markup in each preview. Load `tokens.css`, then `components/bundle.css`. Set `data-theme="dark"` on a container for the dark theme.

Screens built with this system are on the canvas "Hennery: Settings, consent, Work". Not covered here: the full transcript (tool output, diffs, terminal).
