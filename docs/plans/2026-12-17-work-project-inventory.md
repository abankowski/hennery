# Discover existing Work projects

Project rules needs an accessible project select whose choices come from the
current hat's authoritative inventory, including runners with no tickets or
rules. Add an operator-authenticated GET /api/hats/{hat}/work/projects endpoint.
Share its owner/hat-scoped union of runners, tickets and rules with Work settings
session tools, so the two entry points use the same inventory.

Keep the current project in the URL and as a selectable option even before it
is persisted. Offer a separate explicit new-project entry form. Selecting a
project remounts its editors and settings; changing hats uses the existing
navigation/default fallback. No runner values or live project settings are
changed by this patch.
