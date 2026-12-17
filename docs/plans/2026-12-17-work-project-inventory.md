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

This is a local handoff on source e7e94daf43065b9bc6f38f6d6152fe25d44e7339,
separate from the 0.16.2 release and its deployment. Publication is not authorized
by this handoff. The concurrency value 8 is a regression fixture only.
