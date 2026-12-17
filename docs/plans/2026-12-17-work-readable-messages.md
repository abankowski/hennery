# Readable Work messages

Keep the existing ticket layout and free-text answer flow. Render agent questions,
results (including older delivery records and the legacy fallback), criterion
evidence and attempt checkpoints with the session Markdown renderer. It treats
raw HTML as text, sanitizes generated elements, rejects unsafe link protocols and
turns images into links without loading them.

Use a Work-specific typography wrapper with bounded reading width, visible list
markers, paragraph spacing, wrapping links and inline code, and horizontally
scrolling fenced code and tables. Grid cards must allow their content to shrink
on phones. Preserve source strings in editors and requests; no data migration or
content rewriting is involved. Existing unformatted lines retain line breaks
through the shared renderer's remark-breaks support.

Workers receive guidance to write concise paragraphs, useful lists, descriptive
links and code for technical details. Message structure follows the content;
there is no fixed response template. Existing running workers retain their
original startup instruction until a new attempt starts.

Validation covers safe rendering, original evidence in editor/save requests,
recorded and older results, attempt checkpoints, and browser layout at 390 and
1440 pixels before and after evidence editing. The browser test can use an
isolated collector or HENNERY_WEB_TEST_ORIGIN for the same UI served by Vite.

Apply the same rendering to imported descriptions, request and authority text,
criteria, checklist labels, previous answers, history and rule instructions.
PR descriptions can use reference links and GFM checklists. Generator comments
stay in the editable source and are omitted from the rendered Work view.
Linked pull requests show the repository and number, with separate review, CI
and merge facts and a link to the observed commit. Unknown observation formats
keep their original text. Board summaries can link outside the ticket row link.
