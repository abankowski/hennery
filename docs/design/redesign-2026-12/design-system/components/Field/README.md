Field is a labelled control with an optional hint or error below it.

Classes `field`, `field-label`, `text-input` / `ui-select` / `ui-textarea`, `ui-hint`, `ui-error`. Maps to `components/ui/Field.tsx`.

- Full width of its container. A bare `textarea` or `select` is a bug: this is what broke Work and the consent screen.
- Add `ui-mono` for paths and ids, `ui-num` for short numbers inside a row.
- Avoid `select multiple`. Use OptionRow with checkboxes.
