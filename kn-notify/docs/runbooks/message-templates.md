# Runbook: message templates

The mails a workspace sends are core's `message-templates`: one row per `key` and `locale`
(kn-dev specs [p2/07](../../../specs/p2/07-notify-minimal.md) and
[p8/45](../../../specs/p8/45-one-authoring-system.md) part F). Packaged rows are English; a workspace
edits them, or adds its own keys and languages, with `CUSTOMIZE_APPLICATION`.

## Designed or HTML

- A template has a `body` (blocks: text, a button, an image, a condition) or `html`, never both. A
  `body` makes both parts of the mail; with `html`, `text` is its plain part and is optional.
- To change one into the other, one `PATCH` sets the new source and the old ones `null`:
  `{"body": null, "html": "…", "text": "…"}`. There is no way back from HTML to blocks but writing the
  blocks; the row's history keeps the version before (`POST …/_revert`).
- The packaged mails became bodies in kn-notify 3.7.0. A workspace's own HTML edit of one is kept: a
  package update never overwrites an edited row. Resetting the row takes the packaged body.
- `report.delivery` and the pages `notify.unsubscribe.*` and `notify.stop.*` are HTML.

## Seeing a template before it is sent

`POST /{slug}/api/message-template-previews` with `{"template": {subject, body or html, text,
variables}, "values": {…}}` answers the subject, both parts and the values used. It makes the save's
checks and the send's rendering, with the workspace's brand and a send's limits; a variable without a
value shows a sample. For a `body` it also answers `source`, the `html` and `text` sources the blocks make. It
stores and sends nothing.

Setup's mail template editor shows this preview beside the blocks, at a phone's and a desktop's width.
Remote images load only when asked, and only from the origins in `edge.image-origins`. **Write HTML instead** starts from `source`; going back to blocks
starts empty. **Send a test** sends the saved version with the sample values on the screen.

## When a mail does not arrive

| Seen | Cause | What to do |
|---|---|---|
| `400` on save, pointer under `body/…` | The node at the pointer: an undeclared name, an address that is not `https:`, a comparison with another type | Correct that block; the codes are in kn-core `docs/errors.md` → Message templates |
| `422 TEMPLATE_RENDER_FAILED`, `meta.part` | A value of this send does not render: an optional variable used without a fallback or a condition, a line break in the subject, a mail over `notify.message.max-bytes` or `notify.render.fuel` | Preview the template with the same variables left out; give the variable a `fallback` or put its block in an `if` |
| Core's internal template read answers `503` for one key, and only that key's mails fail | The stored row no longer passes the checks (a row written by SQL, or a packaged variable made secret since) | Open the template and save it: the save names the fault. Or reset it to the package's |
| The mail has no logo | The theme's logo is no `https:` address, or its origin is not in `edge.image-origins` | Correct the theme or the setting; the preview shows the result |

No log, trace or error holds a value or a piece of a template. To see what a person was sent, preview
the template with the same values.
