# 2.45 — Input and composite controls: toggle, slider, tags, signature, image, map, scan, wizard, split view, dashboard

> **Status:** ✅ Built (2026-11-30); §5 answered 2026-11-30. What the build changed is §9.
> **Repos:** kn-protocol, kn-core, kn-sdk-web, kn-shell, kn-files (read only), acceptance ·
> **Extractor session:** this PR's (started by the UI portability planning session, plan W4) ·
> **Implementer session:** the p2/45 implementer (a session started by the Phase 5 gate session)
> **Reference:** `kelta-io/kelta` at `0e1bb42b`. Its jobs come from:
> - the page builder's input widgets: `kelta-ui/app/src/pages/PageBuilderPage/widgets/builtins/
>   inputs/` (`CheckboxInput`, `NumberInput`, `MultiPicklistInput`, `DropdownInput`), and
>   `components/MultiPicklistSelect/`;
> - `widgets/builtins/image.tsx` (`src`, `alt`, `objectFit`, URLs checked by `runtime/urlSafety.ts`);
> - maps: `kelta-web/packages/components/src/detail/AddressMap.tsx` and `InteractiveMap.tsx`
>   (maplibre-gl, Mapbox or the OpenStreetMap static map, a geolocation field), and
>   `pages/MapSettingsPage/MapSettingsPage.tsx` (a tenant's token and style);
> - the collection wizard (Kelta Next `kn.wizard`, setup only, spec p1/07 and p2/41);
> - dashboards: `DashboardViewPage` (dropped as `analytics.dashboards`; its job is p2/43 C5's).
>
> Kelta has no signature capture, no barcode scanning and no master-detail layout. Those jobs come
> from field-work and back-office tenants (plan W4) and are designed here from the platform's
> parts: kn-files (p6/04), the view runtime (p2/29), the portability ports (ops/ui-portability).

"Spec pN/NN" names another slice, and its terms are used as defined there. This slice uses the
**shared control rules of spec p2/44 §2.A** (R1–R9 there, cited "p2/44 R*n*"): portability,
container size classes, slot `accepts`, typed `x-kn-state`, text only, copy, test ids, the builder,
errors and pending. It composes `kn.tree` (p2/42) and `kn.chart`, `kn.stat`, `kn.date-range-input`
(p2/43).

## 1. Scope

**Inventory rows**
- New: `shell.toggle-input`, `shell.slider-input`, `shell.tag-input`, `shell.signature-input`,
  `shell.image`, `shell.map`, `shell.scan-input`, `shell.wizard`, `shell.split-view`,
  `shell.dashboard`.
- Changed: `core.metadata.collection-wizard` (its setup block is renamed, C5).

**What this slice makes work.** An author places ten more controls on any view, from data alone,
and the same view renders on every host. It has four parts:

1. **Three value inputs** (`kn.toggle-input`, `kn.slider-input`, `kn.tag-input`). Each writes one
   view state entry, or one field inside a record form.
2. **Four device-facing controls** (`kn.signature-input`, `kn.image`, `kn.map`, `kn.scan-input`).
   Each reaches the device only through a host port (§2.A), so SwiftUI and Compose renderers can
   implement them.
3. **Three composites** (`kn.wizard`, `kn.split-view`, `kn.dashboard`). They arrange other nodes
   and talk to them only through view state.
4. **Pure models** for each control, with shared vectors (p2/44 R1).

No gate suite moves: this slice adds cases to `acceptance/ui-runtime`.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A boolean is set with one control; a number in a range with another; several picklist values with a multi-select that shows the chosen values as removable chips. | `inputs/CheckboxInput.tsx`, `NumberInput.tsx`, `MultiPicklistInput.tsx`, `MultiPicklistSelect.tsx` |
| K2 | An image shows from a URL with alt text and a fit; an unsafe URL shows nothing. | `image.tsx`, `urlSafety.ts` |
| K3 | A record's geolocation shows on a map. The provider, token and style are a tenant's settings, and a failed tile load falls back to a placeholder. | `AddressMap.tsx`, `MapSettingsPage.tsx`; Kelta Next `ui.map.*` (p2/05) |
| K4 | A wizard walks steps; Next waits for the step's checks; Back keeps what was entered; the last step submits; a refused submit shows each error at its input. | `kn.wizard` (p2/41), `CollectionWizard` |
| K5 | A page of KPI tiles and charts over one range (p2/43 K1–K7). | p2/43 |

New rules (this slice).

### A. Host ports this slice adds

Ports are interfaces the host implements (ops/ui-portability §F–§I). Logic modules call them;
no logic module names a browser API.

| # | Rule |
|---|---|
| R1 | **`Scanner`** (optional): `scan({formats, prompt}) → {format, text} \| cancelled`, where `formats` is a subset of `qr`, `ean-13`, `ean-8`, `upc-a`, `upc-e`, `code-128`, `code-39`, `itf`, `data-matrix`, `pdf417`. A host that cannot scan does not offer it, and `available()` says so before any prompt. Web: the `BarcodeDetector` API over `getUserMedia` in a dialog, where both exist; otherwise unavailable (§5 Q1). Apple: VisionKit `DataScannerViewController`. Android: Google code scanner (ML Kit, no camera permission) or CameraX + ML Kit. |
| R2 | **`Location`** (optional): `current({accuracy: coarse \| fine, timeoutMs}) → {latitude, longitude, accuracyMeters} \| denied \| unavailable \| timeout`. It asks the platform's permission at the call, never at page load, and gives up after `timeoutMs` (default 10 s; rule 8). Web: `navigator.geolocation`; Apple: Core Location; Android: Fused Location Provider. |
| R3 | **`Ink`**: `render({strokes} \| {text}, {width, height, scale}) → PNG bytes`. Strokes are the pure model of R18; text is drawn in the platform's system font. Web: an `OffscreenCanvas` (or a detached canvas) and `convertToBlob`; Apple: `UIGraphicsImageRenderer`; Android: `Bitmap` + `Canvas`. *Built:* the core asks with the effect `ink.render` (`core-effect.v1` `$defs/ink`: strokes or text, the pad's points, a scale of at most 2, a hex background) and is answered like a pick, `{files: [{file, name, size, type, sha256}]}`, so no byte enters the core; a host offers it with the context capability `ink`. The web port is `@kn/ui-core` `src/host/ink.ts`, inside `src/host/**`, already a security path. |
| R4 | **`Files.upload`** joins the `Files` port (ops/ui-portability R33): `upload({url, headers, bytes, timeoutMs}) → {status}` sends one `PUT` to a presigned upload link (p6/04 → Create). The link's origin must be one of `edge.connect-origins` on the web (p6/04 C16); the API client never sends to it, since it sends only to its own origin (ops/ui-portability R24). Native hosts use their HTTP stack. *Built:* the core's `upload` effect and the web host's `upload` (`@kn/ui-core` `src/host/`, p4/16 G7) already did this job; the signature reuses them unchanged, and `blocks/src/web/files.ts` is not added. |

### B. Value inputs (`kn.toggle-input`, `kn.slider-input`, `kn.tag-input`)

| # | Rule |
|---|---|
| R5 | **Where the value goes.** Each input has exactly one of: <ul><li>`state`: a view state entry (`x-kn-state`, p2/44 R4): `boolean` for the toggle, `integer` for the slider, `string-array` for tags;</li><li>`field`: a field of the enclosing `kn.record-form`'s collection, of a type the input accepts (toggle: `BOOLEAN`; slider: `INTEGER`, `LONG`, `DOUBLE`, `PERCENT`, `CURRENCY`; tags: `MULTI_PICKLIST`, `ARRAY` of strings). Inside a form it is a field control: field security, client rules, `required` and the save's errors apply as for `kn.record-control` (p2/34).</li></ul> Both or neither, a `field` outside a form, or a wrong type is `VIEW_PROP_INVALID` at the prop (the field case once the collection resolves). Common props: `label` (text or `$message`, required), `description`, `disabled` (binding). |
| R6 | **`kn.toggle-input`** 1.0.0: `onLabel` and `offLabel` (optional text shown beside the switch). With a nullable entry or field, null shows as off and the first change writes `true`. **Accessibility:** WAI-ARIA switch: a `button` with `role="switch"` and `aria-checked`, Space and Enter toggle, named by `label`. Size classes: the same everywhere; at compact the label sits on the leading side, the switch trailing. Test ids: `kn-toggle-input` (with `data-checked`). Renderers: **apple** `Toggle`; **android** Material 3 `Switch` in a `ListItem`. |
| R7 | **`kn.slider-input`** 1.0.0: `min`, `max` (required numbers), `step` (default 1), `marks` (optional, up to 11 `{value, label}`), `format` (p2/43 R33), `showInput` (default `true`: a number field beside the slider). With `state`, `min`, `max` and `step` must be integers (state has no `number`, p2/29). **The model** is a pure function, `sliderValue(raw, min, max, step) → value`, exact in decimal (p2/43 `decimal.ts`): clamped to the range and snapped to the nearest step from `min`, half up. Built in the UI core (p2/46: every model is the core's): kn-ui-core `models/slider.rs` over its exact decimals, the keys' draft and the 300 ms pause in `models/value_input.rs`. |
| R8 | Slider **accessibility:** WAI-ARIA slider: `role="slider"`, `aria-valuemin`, `aria-valuemax`, `aria-valuenow`, `aria-valuetext` from `format`, named by `label`. Right and Up add a step, Left and Down remove one (mirrored in RTL), Page Up and Page Down move a tenth of the range, Home and End go to the ends. A drag writes the state once, on release, not on every move; the keyboard writes on each key after a 300 ms pause. Size classes: at compact `showInput` moves under the slider and the touch target is at least 44 points. Test ids: `kn-slider-input`, `kn-slider-input-thumb`, `kn-slider-input-number`. Renderers: **apple** `Slider` with `step`; **android** Material 3 `Slider` with `steps`. |
| R9 | **`kn.tag-input`** 1.0.0: options come from exactly one of <ul><li>`options` (1–200 `{value, label}`);</li><li>the field's picklist (with `field` on a `MULTI_PICKLIST`, active options in order);</li><li>`collection` with `displayFields` (record ids, searched as `kn.record-input` searches, p6/06 C17);</li><li>`free: true` (any text, 1–100 characters after trimming, only with `state` or an `ARRAY` field).</li></ul> `maxItems` (default the entry's or field's limit, at most 100), `placeholder`. Values keep the order chosen; a duplicate is not added. |
| R10 | Tag **accessibility:** a WAI-ARIA combobox with a listbox popup marked `aria-multiselectable="true"`; chosen options show `aria-selected`. The chosen values are a list of chips before the input, each with a remove button named "Remove <label>" (`kn.tag-input.remove`). Backspace in an empty input focuses the last chip; Delete or Backspace on a chip removes it; reaching `maxItems` says so in text (`kn.tag-input.max`). Removal and addition are announced in a polite live region. A value the options no longer hold (an inactive option, an unreadable record) shows its raw value and stays until removed. |
| R11 | Tag **size classes:** <ul><li>compact: chips wrap above the input; choosing opens a full-height sheet (web: a dialog) with a search field and a checklist.</li><li>medium and expanded: an inline popup listbox.</li></ul> Test ids: `kn-tag-input`, `kn-tag-input-chip` (with `data-value`), `kn-tag-input-option` (with `data-value`). Renderers: **apple** a `List` with selection in a sheet, chips as a flow layout; **android** Material 3 `InputChip`s in a `FlowRow` and an `ExposedDropdownMenuBox` or a `ModalBottomSheet`. |

### C. `kn.signature-input`

| # | Rule |
|---|---|
| R12 | `kn.signature-input` 1.0.0 captures a signature as an image file in kn-files, attached to a record (p6/04). Props: `label` (required), `consent` (text or `$message`: a statement shown above the pad, such as what the signer agrees to), `field` (optional: a `JSON` field of the record that receives the signature's reference, R16), `typed` (default `true`: offer "Type your name"), `record` (optional `{collection, id}`, each bindable; default the nearest `kn.record-detail` or `kn.record-form`), `minInk` (0.01–2, default 0.15, R14). It works only on a stored record: in a create form, the pad shows after the first save (`kn.signature-input.save-first`). |
| R13 | **Who may sign.** Signing needs what an attachment needs: update access to the record (p6/04 R2). Without it the control shows the current signature read-only, or nothing. A caller who can read the record sees the stored signature through the attachment's download link (p6/04 → Download). |
| R14 | **Capture.** The pad records strokes into the pure stroke model (R18). **Clear** empties it. **Sign** is enabled when the model has at least `minInk` (default 0.15 of the pad's width in total stroke length) or, in typed mode, a name of 1–100 characters. Sign then: <ol><li>renders a PNG through `Ink.render` (R3) at 2× the pad's size, at most 1200 × 400 pixels, on a white background;</li><li>creates the attachment: `POST /{slug}/modules/kn-files/attachments` (p6/04 → Routes: module routes are under `/{slug}/modules/`, not `/api/`; the manifest's `moduleRoutes` keys `attachments` and `completions` must be listed, or the pad does not show) with `collection`, `record`, `name` `signature-<node id>-<UTC timestamp>.png`, `size`, `declaredType` `image/png` and `sha256`;</li><li>sends the bytes with `Files.upload` (R4) to the returned link;</li><li>completes it: `POST /attachments/{id}/completions`.</li></ol> Each step has its own error copy; a failure keeps the strokes, so Sign can be retried. An attachment left `PENDING` by a failure is cleaned up by kn-files' own lifecycle (p6/04 → Lifecycle). |
| R15 | **What proves the signature** is kn-files' own record: the attachment's `createdBy`, `storedAt` and `sha256`, and its audit events `files.attachment.created` and `.stored` (p6/04 → Events). The control writes no time or signer of its own, so nothing a client sends can claim them. The control shows "Signed by <name> on <date>" from the attachment. |
| R16 | With `field`, after completion the control writes `{"attachment": <id>, "sha256": <hex>, "method": "drawn" \| "typed"}` to that field with one `PATCH` and the record's `If-Match` (p2/34): a `409` shows the conflict dialog and keeps the attachment, so a reload and a second write link it. Without `field`, the newest attachment named `signature-<node id>-*` on the record is the current signature (read through `GET /attachments?filter[collection]=…&filter[record]=…`). A new signature never deletes the old one: history stays in kn-files. |
| R17 | **Accessibility:** a pointer pad cannot be used by everyone, so `typed` defaults to `true`. The pad is `role="img"` named by `label`, with Clear and Sign as ordinary buttons. Typed mode is a text field labelled "Type your full name" whose rendered image is shown as a preview. The consent text is the pad's accessible description. Pointer, touch and stylus all draw; scrolling is suppressed only inside the pad. |
| R18 | **The stroke model** is a pure function set in the Rust core, `kn-ui-core/crates/kn-ui-core/src/models/signature.rs` (p2/46 R48: every model is the core's; this row first named `@kn/blocks/src/signature/model.ts`): points are normalized to 0–1 of the pad; `addPoint` drops points closer than 0.002 to the last; `inkLength` sums the segments; `simplify` keeps the shape within 0.001 (Ramer–Douglas–Peucker). Vectors: `kn-protocol/ui/conformance/signature/strokes.json`. The renderer thins a stroke in progress at 0.002 and sends it whole (`stroke {points, width, height}`, at most 1,000 points); the core re-checks, rounds to 1e-4, simplifies and keeps at most 100 strokes. |
| R19 | **Size classes:** compact uses the full width at a 3:1 aspect, and offers rotating to landscape where the host can; medium and expanded cap the pad at 600 × 200 points. Test ids: `kn-signature-input`, `kn-signature-pad`, `kn-signature-clear`, `kn-signature-sign`, `kn-signature-typed`, `kn-signature-current` (built also: `kn-signature-name`, `kn-signature-view`, `kn-signature-error`, `kn-signature-status`). The web has no rotate offer: a browser cannot rotate on request, so compact is the full width at 3:1. Renderers: **apple** PencilKit `PKCanvasView` with its strokes mapped to the model; **android** a Compose `Canvas` with `pointerInput`. |

### D. `kn.image`

| # | Rule |
|---|---|
| R20 | `kn.image` 1.0.0 shows one image from exactly one of: <ul><li>`attachment`: a binding to a kn-files attachment id (such as a signature's, or an attachment field's), shown through a download link (p6/04 → Download) when its `contentType` is `image/png`, `image/jpeg`, `image/gif`, `image/webp` or `image/heic` (other types show the fallback);</li><li>`url`: a binding or literal; only `https:` URLs (no userinfo, at most 2048 characters) load.</li></ul> Props: `alt` (text, `$message` or binding; required unless `decorative: true`), `fit` (`cover` default, `contain`), `aspect` (`1:1`, `4:3`, `3:2`, `16:9`, `auto`), `size` (`sm`, `md`, `lg`, `full`), `radius` (theme scale token, ops/ui-portability R35), `zoom` (default `false`: choosing the image opens it at full size in a dialog). |
| R21 | **What may load is decided by the CSP**, not by the block: the web shell's `img-src` holds `'self' data:` and `edge.image-origins` (kn-edge `headers.rs`). The block adds the `https:` check, `referrerpolicy="no-referrer"`, `loading="lazy"` and `decoding="async"`. A load error shows the fallback (an icon and the alt text) at the same size: no layout shift. A download link is fetched when the image scrolls near view and again when it expires (`expiresAt`). Native hosts apply the same origin list from the client settings. *Built:* the seeded `shell` profile already has `img-src 'self' data: {imageOrigins}`, so kn-edge is unchanged; an attachment's store origin must be in `edge.image-origins`. The `https:` check is the core's (`egress::image_url`): an http URL never reaches an `img`. Each link is a kn-files audit event, so the core marks a link `expired` at its `expiresAt` and asks for a new one only on the next show (the image scrolled back, a zoom, a load error), not on the timer alone (§10). |
| R22 | **Accessibility:** an `img` with `alt`; `decorative: true` gives `alt=""` and no role. With `zoom`, the image is a button named "View <alt> full size" opening a WAI-ARIA dialog. Size classes: `size` is a maximum; at compact `md` and `lg` become `full` width. Test ids: `kn-image` (with `data-state` `loading`, `loaded` or `fallback`), `kn-image-zoom`. Renderers: **apple** `AsyncImage`; **android** Coil's `AsyncImage` (the one image library, a new pick). |

### E. `kn.map`

| # | Rule |
|---|---|
| R23 | `kn.map` 1.0.0 shows points. Its data is one of: <ul><li>`source` with `rows`, and per row the paths `location` (a `GEOLOCATION` value `{latitude, longitude}`), `label` (required), `key` (default `["id"]`);</li><li>`field`: a `GEOLOCATION` field of the record in context, one point.</li></ul> Props: `selectState` (optional `x-kn-state: string`: choosing a point writes its key; a key written by another control centres the map on it), `maxPoints` (default 500, at most 2000), `height` (`sm`, `md`, `lg`), `locate` (default `false`: a "Show my location" button through `Location`, R2). |
| R24 | **Tiles are settings** (rule 1). New settings beside the existing `ui.map.*` (p2/05): <ul><li>`ui.map.tile-url`: an `https://` URL template with `{z}`, `{x}`, `{y}` and optionally `{style}`, `{token}` (filled from `ui.map.style` and `ui.map.access-token`), `{scale}`; default `null`;</li><li>`ui.map.attribution`: the text the provider requires, required when `tile-url` is set (`400` at its pointer otherwise);</li><li>`ui.map.max-zoom` (1–22, default 19).</li></ul> Each is scopes platform and tenant, exposure `client`. The template's origin must be in `edge.image-origins`, as `ui.map.image-url`'s must. With no `tile-url`, the map is not drawn: the points list (R26) shows alone, with each point's coordinates and an "Open in maps" link through `openExternal` (`geo:` on native hosts, the platform maps URL on the web). |
| R25 | **The map model** is pure, in the shared core (`kn-ui-core/src/models/map.rs`, not `@kn/blocks/src/map/model.ts`: §10): Web Mercator projection, `fitBounds(points, size) → {centre, zoom}` (one point: `ui.map.zoom`, default 14), the tiles a viewport needs (`tilesFor(view) → {z, x, y}[]`, at most 64), and grid clustering above 50 points in view (a cluster shows its count; choosing it zooms in). Vectors: `kn-protocol/ui/conformance/map/`. The web renderer draws positioned `img` tiles and SVG markers from the model, with no map library (as p2/43 C8 chose for charts); pan is pointer drag, zoom is wheel, pinch and the +/− buttons. *Built:* the renderer reports its area's size (`viewport {width, height, scale}`), a drag's or arrow's distance (`pan {dx, dy}`) and a zoom (`zoom {by, x?, y?}`) as events; the core keeps the view as node state and answers tiles, markers and clusters in area pixels. |
| R26 | **Accessibility:** the map is a supplement, never the only way to the data. The points are always in a list (`kn-map-list`, the rows' labels as buttons), visually collapsible beside or under the map; choosing a list entry centres the map and writes `selectState`. The map area is one tab stop (`role="application"` with `aria-roledescription` "map", named by the node), where arrows pan and `+`/`-` zoom; markers are not separate tab stops. The attribution is visible text. |
| R27 | **Limits and errors:** past `maxPoints`, the first `maxPoints` rows show and a caption says how many were left out (`kn.map.truncated`). Rows without a valid location are counted in the caption, not drawn. A tile that fails shows a blank cell; when all fail, the list shows alone with `kn.map.unavailable`. `Location` denied or timed out shows its copy and changes nothing. |
| R28 | **Size classes:** compact shows the map at full width with the list as a sheet behind a "List" toggle; medium stacks the list under the map; expanded puts the list beside the map (one third). Test ids: `kn-map`, `kn-map-marker` (with `data-key`), `kn-map-list`, `kn-map-attribution`, `kn-map-locate`. Renderers: **apple** and **android** MapLibre Native over the same `tile-url`, so every host shows the same provider and attribution (Apple MapKit and Google Maps would each bring their own tiles and terms). |

### F. `kn.scan-input`

| # | Rule |
|---|---|
| R29 | `kn.scan-input` 1.0.0 reads a barcode or QR code into text. Props: `state` (`x-kn-state: string`) or `field` (a `STRING` field in a record form), as R5; `label` (required), `formats` (default `["qr", "code-128", "ean-13"]`), `pattern` (optional regular expression the text must match, at most 200 characters, in the dialect of a field's validation `pattern`, p2/05), `manual` (default `true`: a text field beside the scan button). |
| R30 | Choosing **Scan** (`kn-scan-input-scan`) calls `Scanner.scan` (R1). A result is trimmed, checked against `pattern` (a mismatch shows `kn.scan-input.mismatch` and writes nothing), written to the state or field in one commit, and fires the `scan` event, so an action can run (a `query` source bound to the state finds the matching record; a `setState` clears it for the next scan). Cancelling writes nothing. Where `Scanner` is unavailable, the scan button is not shown and the manual field is the input; with `manual: false` and no scanner, the control shows `kn.scan-input.unavailable`. |
| R31 | **Accessibility:** the scan button is named "Scan <label>"; the manual field is labelled by `label`; a result is announced in a polite live region ("Scanned: <text>"). The camera dialog on the web is a WAI-ARIA dialog with a Cancel button and a text alternative for the viewfinder. **Size classes:** compact puts the scan button first and full width (the phone is the main host); medium and expanded put the manual field first. Test ids: `kn-scan-input`, `kn-scan-input-scan`, `kn-scan-input-manual`. Renderers: as R1. |

### G. `kn.wizard` (runtime) and `kn.wizard-step`

| # | Rule |
|---|---|
| R32 | `kn.wizard` 2.0.0 is a runtime block (`surface: runtime`), and `kn.wizard-step` 2.0.0 its step. Props: `label` (required), `submitLabel` (default `kn.wizard.submit`). Placed inside a `kn.record-form` (in a section's children), the wizard is **over that form**: its steps hold the form's controls, and Submit saves the form. Slot `steps` (`accepts: ["kn.wizard-step"]`, 2–12). A step: `key`, `title` (text or `$message`), `description`, and an optional `valid` binding (a boolean: a `$state`, a `$source` path or a `$formula`). Slot `children`. A step whose `visible` rule is false is skipped and not counted. |
| R33 | **Next** checks the step, and moves on only when every check passes: <ul><li>every required input inside the step (`required` on a view input, or a required field of the form) has a value;</li><li>over a form, the client rules of the step's fields (p2/34) show no error;</li><li>`valid`, when given, is `true`.</li></ul> A failed check shows each error at its input and moves focus to the first. **Back** never checks and keeps every value. Values live in view state or the form's draft, both page-local, so leaving the page loses them (§5 Q3). |
| R34 | On the last step, **Submit** fires the event `submit`, whose actions run in order (p2/29: `submitForm` naming the enclosing form for a wizard over one, `invoke`, `setState`, `navigate`). While an action runs, Submit is busy and the steps are locked. A refused `submitForm` returns to the first step holding an error, with each error at its input (K4). Success fires `done` (such as `navigate` to the new record). |
| R35 | **The step model** is pure, `wizard_state(steps, visible, current, checks) → {index, count, key, previous, next, canNext, canSubmit, firstInvalid}` in the UI core (`kn-ui-core` `models/wizard.rs`, p2/46: every renderer shares it), with vectors in `kn-protocol/ui/conformance/wizard/state.json`. Only the current step is mounted; the other steps' inputs keep their values in state or the form draft. |
| R36 | **Accessibility:** the step indicator is a `nav` with an ordered list and `aria-current="step"` (as `kn.stepper`). On a step change, focus moves to the new step's heading, and a polite live region says "Step 2 of 4: <title>". Enter in a text input does not submit the wizard. **Size classes:** compact shows "Step 2 of 4" with a `kn.progress` bar instead of the full indicator, and keeps Back and Next in a footer that stays in view; medium and expanded show the indicator above the step. Test ids: `kn-wizard`, `kn-wizard-step` (with `data-key`), `kn-wizard-next`, `kn-wizard-back`, `kn-wizard-submit`, `kn-wizard-indicator`. Renderers: **apple** a `NavigationStack`-free paged view with a toolbar; **android** a `Scaffold` with a bottom bar. |

### H. `kn.split-view`

| # | Rule |
|---|---|
| R37 | `kn.split-view` 1.0.0 shows a primary pane (a list or a tree) and a detail pane for the chosen item. Props: `selectionState` (required, `x-kn-state: string`), `primaryLabel` and `detailLabel` (text or `$message`, the panes' accessible names), `ratio` (the primary pane's share at expanded, 0.2–0.6, default 0.35), `resizable` (default `true`), `emptyTitle` (shown in the detail pane with nothing chosen). Slots `primary` and `detail`. The panes talk only through `selectionState`: the primary writes it, the detail binds it. |
| R38 | **Composition.** <ul><li>`kn.tree` (p2/42) writes it through its `select` event and a `setState` action, or its own state prop.</li><li>`kn.record-list` gains `selectState` (optional, `x-kn-state: string`; its next minor after p2/42's 1.8.0): choosing a row writes the row's id there instead of navigating, and the chosen row shows `aria-selected`.</li><li>The detail pane holds, for example, `kn.record-detail` with `id: {"$state": "<entry>"}`.</li></ul> A detail source bound to a null selection does not read (p2/29 activation), so an empty detail makes no request. A choice that would drop unsaved input in the detail asks first (kn-dev spec p8/30 R14). |
| R39 | **Size classes** (by the split view's own width, p2/44 R2): <ul><li>compact: one pane at a time. With no selection, the primary shows; with one, the detail shows with a Back button (`kn-split-view-back`) that writes `null`. The host's back gesture (Android back, the iOS edge swipe, the browser's Back on the web through a history entry the split view pushes) does the same before it leaves the page.</li><li>medium: both panes, the primary at 0.4, not resizable.</li><li>expanded: both panes at `ratio`; with `resizable`, a divider resizes the primary between 0.2 and 0.6, and the ratio is stored per user through `UserPrefs` in a new value `ui.layout.split` (an object from `<view>/<node>` to a ratio; scope user, visibility `client`, `userEditable`, default `{}`; the newest 500 kept).</li></ul> |
| R40 | **Accessibility:** each pane is a `region` named by its label. The divider is the WAI-ARIA window splitter: `role="separator"`, `aria-orientation="vertical"`, `aria-valuenow` (the primary's percent), `aria-valuemin` 20, `aria-valuemax` 60, focusable; Left and Right move it by 5 points of percent, Home and End go to the ends, Enter collapses and restores the primary. In compact, choosing an item moves focus to the detail's heading, and Back returns focus to the chosen item. Test ids: `kn-split-view`, `kn-split-view-primary`, `kn-split-view-detail`, `kn-split-view-divider`, `kn-split-view-back`. Renderers: **apple** two panes by the split view's own width with this rule's compact collapse (built by kn-dev spec p8/30 R18, which says why not `NavigationSplitView`); **android** `ListDetailPaneScaffold` (Material 3 adaptive). |

### I. `kn.dashboard` and `kn.dashboard-tile`

| # | Rule |
|---|---|
| R41 | `kn.dashboard` 1.0.0 arranges tiles in a grid. Props: `title` (text or `$message`), `columns` at expanded (`4` default, or `3`, `6`). Slots `toolbar` (such as a `kn.date-range-input`, p2/43 R27) and `tiles` (`accepts: ["kn.dashboard-tile"]`, 1–48). `kn.dashboard-tile` 1.0.0 props: `title` (text or `$message`; required unless its child names itself, such as a `kn.chart`'s `title`), `span` (1 to `columns`, default 1), `rows` (1–4, default 1: the tile's height in grid rows). Slot `child` (exactly one; `accepts: ["kn.stat", "kn.chart", "kn.progress", "kn.timeline", "kn.record-list", "kn.map", "kn.alert", "kn.card"]`). |
| R42 | **The layout model** is pure, `dashboard_layout(tiles, columns, sizeClass) → placements[{key, column, row, span, rows}]` in the UI core (`kn-ui-core` `models/dashboard.rs`, p2/46): tiles flow in their slot order, left to right, each placed at the first row where its span fits (dense packing is not used, so reading order equals visual order). Compact uses 2 columns for tiles whose child is a `kn.stat` and 1 for others, every span clamped; medium uses 2 columns, spans halved and rounded up; expanded uses `columns`. Vectors: `kn-protocol/ui/conformance/dashboard/`. |
| R43 | **Data stays the children's.** The dashboard reads nothing itself: each tile's child reads its own sources, so tiles load in parallel, one tile's error stays in that tile (p2/44 R9), and a `toolbar` date range drives every tile through state (p2/43 R32). A tile's pending skeleton has its final size (no layout shift). |
| R44 | **Accessibility:** the dashboard is a `region` named by `title`; each tile is a `section` named by its title; DOM order equals the layout's reading order (R42), so no CSS reorders content. Size classes: R42. Test ids: `kn-dashboard`, `kn-dashboard-tile` (with `data-key`, `data-span`). Renderers: **apple** a `LazyVGrid` with adaptive columns from the model; **android** a `LazyVerticalGrid` with `GridItemSpan` from the model. The builder resizes a tile by editing `span` and `rows` in the inspector; it adds no drag-resize handle (p2/44 R8). |

### J. Budget

| # | Rule |
|---|---|
| R45 | The ten web renderers add no runtime dependency (no map, signature, scanner or chart library), and the end-user budget B5 (p2/09a, `kn-shell/scripts/check-bundles.mjs`) still holds; the map, signature and scan renderers are lazy chunks loaded on first use. A map of 2,000 points clusters and lays out under 16 ms on the CI runner (`kn-ui-core/benches/core.rs` → `map_points`, not `map.bench.ts`: §10). A dashboard of 12 tiles over one date range makes one request per tile source on load and on each range change, and none twice. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Inputs write state or a field, one control per job** (R5), instead of one widget per field type plus a separate page variable. | yes (view authors) | The same control works on a page and in a form, so a toggle is not built twice. |
| C2 | **A signature is a kn-files attachment** whose who and when are kn-files' audit (R14–R16), not a base64 string in a field. | yes | A signature is evidence: the server, not the client, records the signer and the time, and the bytes are hashed and kept. |
| C3 | **Typed signatures** (R17) beside drawn ones. | yes | WCAG 2.1.1: a pointer-only control excludes keyboard and many assistive technology users. |
| C4 | **Map tiles from a URL template setting, no map library on the web, MapLibre Native on phones** (R24, R25, R28). Today: maplibre-gl on the web, Mapbox or OpenStreetMap by a build-time variable or a tenant JSON blob. | yes | Rule 1 (the provider is an operator's choice), one provider and attribution on every host, and a small slippy map needs only tile math. maplibre-gl is about 200 KB compressed. |
| C5 | **The setup collection wizard is renamed** `kn.collection-wizard` and `kn.collection-wizard-step` 1.0.0 (`surface: authoring`, unchanged behaviour), so `kn.wizard` 2.0.0 can be the generic runtime wizard. The seeded setup view and any tenant copy naming `kn.wizard@1` are rewritten by the seeded data migration of this slice (an `upgrade.ts` step, p2/35), with no behaviour change. | yes (view authors) | ops/ui-portability R5: a change of `surface` is a major, and a key's job should match its name. |
| C6 | **A split view never navigates**: selection is state, and the compact back gesture clears it (R39). | yes | One page works as master-detail on a wide screen and as a push-and-back flow on a phone, from one definition. |
| C7 | **Dashboards are views** (p2/43 C5), with `kn.dashboard` only arranging tiles. | yes | Dashboards stay config: plan/apply, export, broadcast, and portable. |
| C8 | **New ports** `Scanner`, `Location`, `Ink` and `Files.upload` (R1–R4). | no | ops/ui-portability: device access only through ports a native host implements. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Mapbox Static Images and the OSM `staticmap` fallback in a map block | The static image on a geolocation field stays p2/05's (`ui.map.image-url`); `kn.map` is the interactive job. | `AddressMap.tsx` |
| Geocoding (an address to coordinates) and routing | Not done today; a later provider setting and a flow step. | — |
| A JavaScript barcode decoder for browsers without `BarcodeDetector` | §5 Q1 | — |
| Legal e-signature (signing a rendered document, signer identity checks, certificates) | `documents.e-signature` is `later` (p6/12 Q3). This slice captures a signature on a record only. | inventory `documents.e-signature` |
| User-arranged dashboards (each user moves and hides tiles) | §5 Q2 | — |
| Wizard drafts kept across page loads | §5 Q3 | `kn.wizard` 1.0.0 kept a setup draft |
| `appointmentScheduler`, `chatPanel`, `videoVisit` widgets | Already excluded from the page builder row (`!ui-registry:page-widgets:*`). | `inventory/features.yaml` `core.ui-meta.page-builder` |

## 5. Open questions

For Craig. Each with the extractor's recommendation. **Answered 2026-11-30: Craig accepted all
four recommendations** (each answer follows its question).

1. **Is camera scanning on the web in scope?** `BarcodeDetector` exists in Chromium on Android,
   ChromeOS and macOS, but not in Safari or Firefox; a JavaScript decoder (zxing-js, about 100 KB
   compressed) would cover them. **Recommendation:** native apps scan (R1); the web scans where
   `BarcodeDetector` exists and offers manual entry everywhere (R30). No decoder library now:
   phones are the scanning host, and a desktop user rarely has a camera pointed at a label.
   **Answer (Craig, 2026-11-30):** as recommended. Native apps scan; the web scans only where
   `BarcodeDetector` exists, offers manual entry everywhere, and adds no decoder library.
2. **Should users arrange their own dashboards?** **Recommendation:** no, not in this slice. A
   dashboard is a view; a user who may customize views copies it. Per-user tile order would be a
   `UserPrefs` value over tile keys later, with no contract change.
   **Answer (Craig, 2026-11-30):** as recommended: no per-user dashboard layout; a user copies the
   view instead.
3. **Should a runtime wizard keep its draft when the user leaves the page?** View state is
   page-local (p2/29; p2/43 Q2). **Recommendation:** not in this slice. A generic "keep view
   state" (per user, through `UserPrefs`) belongs to the view runtime, with p2/43 Q2's URL state.
   **Answer (Craig, 2026-11-30):** as recommended: a wizard keeps no draft across pages; that
   belongs to a later generic view-state feature.
4. **The default map provider.** R24 seeds no tile provider, so a fresh install shows the points
   list until an operator sets one. OpenStreetMap's public tiles forbid heavy use by apps.
   **Recommendation:** no default; the operator docs name the setting and two example providers.
   **Answer (Craig, 2026-11-30):** as recommended: no default tile provider; the operator docs name
   the setting and two example providers.

Design calls taken here, not questions:
- `state` or `field`, one control per value type (C1).
- Signatures as kn-files attachments with server-side proof, an optional JSON field link (C2).
- A typed signature by default (C3).
- No map library on the web; MapLibre Native on phones (C4).
- Renaming the setup wizard (C5).
- Selection as state in the split view (C6); `kn.record-list` `selectState`.
- Dashboard tiles as wrapper nodes with `span` and `rows`, flowing in slot order (R41, R42).

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R4 | `kn-ui-core/tests/device_ports.rs › a_port_is_asked_for_only_when_the_host_offers_it` (every render fixture, with and without the context's `capabilities`); `ui-core/src/host/scanner.test.ts`; the Biome guard (ops/ui-portability R16) | kn-ui-core integration; kn-sdk-web unit; lint |
| R4 | the core's `upload` effect and the web host's `upload` (p4/16 G7), unchanged: `kn.signature-input.failed-upload.json` render fixture | render fixture |
| R5 | `view-corpus.v1.json` cases `input-state-and-field`, `input-field-outside-form`, `toggle-field-wrong-type`, `slider-state-non-integer` | kn-core + kn-sdk-web unit |
| R5, R6 | `acceptance/ui-runtime/tests/controls-input.spec.ts › a toggle writes a boolean entry and a list bound to it narrows` | Kelta Next suite |
| R5, R6 | `controls-input.spec.ts › a toggle in a record form saves its field` | Kelta Next suite |
| R7 | kn-ui-core `models::slider::tests::slider_value_vectors` against `conformance/slider/value.json` (clamp, snap, decimals); render fixture `kn.slider-input.json` (keys, the pause, a drag, the number field) | kn-ui-core unit |
| R8 | `controls-input.spec.ts › slider keys move by step and page and write the entry` | Kelta Next suite |
| R9, R10 | `controls-input.spec.ts › tag input over a multi-picklist field adds chips, removes with Backspace and saves` | Kelta Next suite |
| R10, R11 | `blocks/src/tags/TagInput.test.tsx › maxItems says so; an inactive value shows raw; compact opens a sheet` | kn-sdk-web unit |
| R12–R16 | `controls-input.spec.ts › a drawn signature is stored in kn-files and linked in the field` | Kelta Next suite (Phase 6 stack with kn-files) |
| R13 | `controls-input.spec.ts › a member without edit sees the signature read-only` | Kelta Next suite |
| R14 | `SignatureInput.test.tsx › a failed upload keeps the strokes and Sign retries` | kn-sdk-web unit |
| R3 | `ui-core/src/host/ink.test.ts` (the bounds, the drawing, a handle and digest, never bytes) | kn-sdk-web unit |
| R17 | `controls-input.spec.ts › a typed signature signs with the keyboard only` | Kelta Next suite |
| R18 | `kn-ui-core` `models::signature::tests::the_stroke_vectors` against `conformance/signature/strokes.json`; the render fixtures `render/models/kn.signature-input{,.read-only,.failed-upload}.json` | Rust unit; core fixtures |
| R20, R21, R22 | `controls-input.spec.ts › an image loads https only, falls back at the same size, and has its alt` | Kelta Next suite |
| R23–R27 | `controls-input.spec.ts › a map without a tile provider shows the points list; choosing a point writes the selection` | Kelta Next suite |
| R24 | `controls-input.spec.ts › ui.map.tile-url needs ui.map.attribution` | Kelta Next suite |
| R25 | `kn-ui-core` `models::map::tests` against `conformance/map/*.json` (fit, tiles, clusters, antimeridian); render fixtures `models/kn.map.json`, `models/kn.map.list.json` | kn-ui-core unit |
| R26, R28 | `Map.test.tsx › with tiles the map is one tab stop; arrows pan; the list is always present` | kn-sdk-web unit |
| R29, R30, R31 | `controls-input.spec.ts › scan input without a scanner offers manual entry, checks the pattern and fires scan` | Kelta Next suite |
| R30 | `ScanInput.test.tsx › a scanned result is written once and announced` (fake `Scanner`) | kn-sdk-web unit |
| R32–R35 | `controls-input.spec.ts › a wizard over a record form checks each step, keeps values on Back and submits` | Kelta Next suite |
| R35 | kn-ui-core `models::wizard::tests::state_vectors` against `conformance/wizard/state.json`; render fixture `models/kn.wizard.json` | kn-ui-core unit |
| R36 | `Wizard.test.tsx › a step change moves focus to its heading and announces it` | kn-sdk-web unit |
| R37–R40 | `controls-input.spec.ts › a split view shows the chosen record beside the list, and one pane with Back at compact` | Kelta Next suite |
| R38 | `RecordList.node.test.tsx › selectState writes the row id instead of navigating` | kn-sdk-web unit |
| R39 | `SplitView.test.tsx › the divider stores the ratio per user and the host back clears the selection` | kn-sdk-web unit |
| R41–R44 | `controls-input.spec.ts › a dashboard flows tiles in reading order and drops to one column at compact` | Kelta Next suite |
| R42 | `blocks/src/dashboard/model.test.ts` against `conformance/dashboard/*.json` | kn-sdk-web unit |
| R43, R45 | `controls-input.spec.ts › a dashboard flows tiles …` (one read per tile source); `kn-ui-core/benches/core.rs` `map_points`; `check-bundles.mjs` (B5) | Kelta Next suite; bench; kn-shell CI |
| R42 | kn-ui-core `models::dashboard::tests::layout_vectors` against `conformance/dashboard/layout.json`; render fixture `models/kn.dashboard.json` | kn-ui-core unit |
| R43, R45 | `controls-input.spec.ts › a dashboard flows tiles …` (one read per tile source); `blocks/src/map/map.bench.ts`; `check-bundles.mjs` (B5) | Kelta Next suite; bench; kn-shell CI |
| K1–K5 | covered above (K1: R6–R11; K2: R20, R21; K3: R23, R24, R27; K4: R33, R34; K5: R41–R43) | — |
| C5 | `kn-shell/scripts/check-catalog.test.mjs › kn.wizard 2.0.0 is runtime; kn.collection-wizard is authoring`; `view-runtime/upgrade.test.ts › kn.wizard@1 becomes kn.collection-wizard@1`; `acceptance/ui/tests/admin/collection-wizard.spec.ts` stays green | kn-shell unit; kn-sdk-web unit; suite |
| C1–C4, C6–C8 | covered by R5, R12–R17, R24–R28, R37–R39, R41 and R1–R4 | — |

The black-box cases are written with this spec: `acceptance/ui-runtime/tests/controls-input.spec.ts`,
each describe `forSlice('p2/45')`. The signature cases need a stack with kn-files (Phase 6 overlays,
`stacks.md`), so their describe is `forSlice('p6/04')`: they belong to the Phase 6 gate.

## 7. Contracts touched

**New**
- `kn-protocol/ui/conformance/{slider,signature,map,wizard,dashboard}/` (vectors).
- The port types `Scanner`, `Location`, `Ink` and `Files.upload` in `@kn/blocks` (the TS surface),
  recorded for native hosts in `kn-protocol/ui/ports.md` (new: one section per port, inputs,
  outputs, timeouts and refusals).

**Changed**
- The settings catalog: `ui.map.tile-url` (with an `x-kn-check` for the template, like
  `map-image-url`), `ui.map.attribution`, `ui.map.max-zoom`, `ui.layout.split`.
- `kn-protocol/schemas/ui/view-corpus.v1.json`: the cases of §6.
- The catalog: `kn.toggle-input`, `kn.slider-input`, `kn.tag-input`, `kn.signature-input`,
  `kn.image`, `kn.map`, `kn.scan-input`, `kn.split-view`, `kn.dashboard`, `kn.dashboard-tile`
  1.0.0 and `kn.wizard`, `kn.wizard-step` 2.0.0, each `surface: runtime`, `renderers: ["web"]`,
  `placements: ["view"]`; `kn.collection-wizard`, `kn.collection-wizard-step` 1.0.0
  (`surface: authoring`, `bundle: setup`); `kn.record-list`'s `selectState` (minor). In
  `kn-sdk-web/packages/blocks/src/descriptors/`, `view-runtime/compiled.json`,
  `kn-shell/catalog/components.json`, `kn-shell/catalog/renderer-web.json` and kn-core's vendored
  catalog. The seeded setup view of the collection wizard (C5).
- `core.ui-messages`: `kn.toggle-input.*`, `kn.slider-input.*`, `kn.tag-input.*`,
  `kn.signature-input.*`, `kn.image.*`, `kn.map.*`, `kn.scan-input.*`, `kn.wizard.*`,
  `kn.split-view.*`, `kn.dashboard.*`.
- `ROADMAP.md` → Library picks: "Maps (web): none, raster tiles from the core's `models/map.rs`;
  native: MapLibre Native" and "Images (android): Coil".

**Renderers.** Each control's apple and android notes are in its §2 rows. Nothing is claimed until a
manifest ships (ops/ui-portability R14). **desktop:** the web renderer in the embedded shell (plan
W7); its `Scanner` and `Location` are the web's.

**Security paths (rule 10).** The build touches `kn-sdk-web/packages/sdk/src/http/**` only if the
upload goes through it (R4 keeps it out: `Files.upload` is a host port, not the API client), and the
signature flow calls kn-files' routes as an ordinary client. The `Files` port's web implementation
(`packages/blocks/src/web/files.ts`) sends to presigned links: add it to
`.github/security-paths.yaml` (spec p6/04) in the PR that adds it, so Craig reviews it.

## 8. Docs to update

**Specs and inventory**
- `inventory/features.yaml`: the ten new rows; `core.metadata.collection-wizard`'s notes (C5).
- ops/ui-portability → §I: the `Files.upload` member and the three new ports.
- p2/42 C5: the hierarchy page's seeded view uses `kn.split-view`.
- `ROADMAP.md` → Library picks (§7).
- This spec's status line.

**Directory docs**
- `kn-sdk-web/CLAUDE.md`: the ports, and the `slider/`, `signature/`, `map/`, `wizard/` and
  `dashboard/` models.
- `kn-shell/CLAUDE.md`: the collection wizard's new keys.
- `.claude/docs/stacks.md`: the signature cases need the Phase 6 overlays.

**Phase index**: `specs/p2/README.md` slice table, row 45.

## 9. What the build changed

**Shared.** Every model of this slice is the Rust UI core's (p2/46 R48: a control spec still in
draft lands its model in the core), so the TS `model.ts` files of §2 and §6 are kn-ui-core
modules with their vectors under `kn-protocol/ui/conformance/`; the web renderers draw the render
models and send events. The device ports are core effects offered by the context's
`capabilities`: `scanner.scan` and `location.locate` (the `device` effect, answered `{value}`) and
`ink.render` (answered like a pick), described in `core-effect.v1` and ops/ui-portability §I, so
no `kn-protocol/ui/ports.md` is added and `@kn/blocks` has no port types for them. p2/44's shared rules (§2.A: slot `accepts`, `x-kn-design`,
typed `x-kn-state`) came in as p2/44's own commit; `kn.wizard`'s `steps`, `kn.dashboard`'s
`tiles` and `kn.dashboard-tile`'s `child` declare `accepts`. The tile's child takes `kn.alert`,
`kn.card`, `kn.chart`, `kn.map`, `kn.progress`, `kn.record-list`, `kn.stat` and `kn.timeline`
(p2/44's three joined when that slice landed).

### Value inputs (R1 web, R5–R11, R29–R31)

- **Models in the core.** Each input's model, its writes and its checks are kn-ui-core's
  (`models/value_input.rs`, `slider.rs`, `tag_input.rs`); the web renderers only draw the model and
  send events. R7's `sliderValue` is a Rust test over `conformance/slider/value.json`, not
  `blocks/src/slider/model.test.ts`. Render fixtures: `conformance/render/models/kn.{toggle,slider,tag,scan}-input*.json`.
- **A wrong `state`/`field` is a model status.** Both, neither, a field outside a `kn.record-form`
  or of a type the input does not take: the server refuses the view (`VIEW_PROP_INVALID` at the
  prop, view corpus); if one arrives anyway the core's model is `{status: "invalid", prop,
  errorText}` with `kn.value-input.invalid`, not a node error. In core-views the type check is by
  formula type (`Catalog::field_type`, coarse: corpus case `toggle-field-wrong-type` is
  server-only); the core checks the exact field type.
- **Field mode** reuses `kn.record-control`'s form plumbing: the four keys are field controls of the
  form like it (its label, `description` as help, required, read-only and hidden). A change is the
  form's change, not a state write.
- **`string-array`** is p2/44's `x-kn-state` value (an array whose items are strings); the tags'
  limit is the least of the prop, the entry's `maxItems` and 100.
- **Event names.** The renderers send `change`, `key {key, rtl}`, `drag {value}`, `release`
  (slider), `search`, `toggle`, `add`, `remove` (tags), `submit {text}` and `scanStart` (scan), so
  none collides with the definition's `scan` event.
- **The toggle has no fixed copy:** `onLabel`/`offLabel` are the author's.
- **Tags over a picklist** take its active options in order; a dependent picklist's controlling
  field is not followed.
- **`pattern`** is checked with the field validation's matcher (Rust `regex`); a pattern only the
  server's fuller dialect compiles is treated as matching.
- **The `scanner.scan` effect** carries the dialog's copy from the core (`cancelLabel`,
  `viewfinderText` besides `formats` and `prompt`) and is answered `{value: {format, text}}` or
  `{value: null}`. The web's `Scanner` is `@kn/ui-core`'s `host/scanner.ts` (`webScan`,
  `scannerAvailable`); the shell offers `scanner` only where `BarcodeDetector` and
  `getUserMedia` exist.

### Signature (R3, R4, R12–R19)

- **The model is in the core.** R18 named a TS model in `@kn/blocks`; p2/46 R48 puts every model in
  the Rust core, so the stroke model, the context, the sign chain and the current signature are
  `kn-ui-core` `models/signature.rs`, and the web renderer only draws the render model
  (`render-models/kn.signature-input.v1`) and sends `stroke`, `clear`, `typed`, `name`, `sign`,
  `view` and `reload`.
- **Ink is an effect answered like a pick** (R3): the PNG stays in the host's file table and the core
  gets a handle, its size and its SHA-256, so the existing `upload` effect sends it (R4 needed no new
  code). The context capability `ink` gates the pad; the shell offers it.
- **kn-files' path** is `/{slug}/modules/kn-files/…` (R14).
- **Who signed.** kn-files' `createdBy` has no name: the control shows the caller's own
  `displayName` when the signer is the caller, else reads `GET /api/users/{id}` (first and last
  name, else the email), else shows "Signed on <date>".
- **Retry.** A failure at any step keeps the strokes, and Sign runs the chain again from the render
  under new idempotency keys. After a field `409`, Sign links the stored attachment again (no new
  file); the conflict prompt is the detail's or form's own, or the control's when it reads its own
  record.
- **R13 on the web stack (open).** The core reads edit access from the manifest's `principal`,
  and the served UI manifest has none, so the web core treats every collection as editable (as
  `kn.record-detail`'s Edit does today) and kn-files' and the record's own `403`s are what refuse.
  The read-only view is tested with a principal in the manifest; giving the web core the caller's
  permissions is a shared follow-up, not this control's.
- **Not built, by design:** the compact rotate offer (R19: a browser cannot rotate on request, so the web has none) and `blocks/src/web/files.ts` (R4: the core's `upload` effect and the web host's `upload` already do the job). Neither is a gap.

### `kn.image`, `kn.map` and the web `Location` (D, E, R2)


- **The models live in the shared core** (kn-dev spec p2/46), not in `@kn/blocks`:
  `kn-ui-core/src/models/image.rs` and `models/map.rs`, with render-model schemas
  `kn.image.v1` and `kn.map.v1`. The web renderers (`blocks/src/image/Image.tsx`,
  `blocks/src/map/Map.tsx`, a lazy chunk) only draw the model and send events.
- **The map's viewport is an event** (R25): `viewport`, `pan`, `zoom`, `select`, `cluster`,
  `locate`, `openMaps` and `tilesFailed`. The core keeps the size and view as node state; a key
  written to `selectState` elsewhere centres the map (the view remembers the key it followed).
  Coordinates are rounded (6 decimals, pixels 2) so the WASM and native builds agree.
- **`maxPoints` counts points**, not rows: the first `maxPoints` rows with a valid location are
  drawn and listed; the caption gives how many were left out (`kn.map.truncated {shown, total}`)
  and how many rows had no location (`kn.map.missing`, plural).
- **Attribution is enforced twice** (R24): the setting check `{"name": "map-tile-url",
  "sibling": "attribution"}` refuses a `ui.map.tile-url` write (`400`, code `required`, at the
  value) while `ui.map.attribution` is empty, and the core draws no tiles unless both are set (an
  attribution cleared later turns the map off, not unattributed). The check also requires `{z}`,
  `{x}` and `{y}` and admits only `{style}`, `{token}` and `{scale}` besides.
- **"Open in maps" on the web** is `https://www.openstreetmap.org/?mlat=…&mlon=…#map=16/…`
  through `openExternal`, offered only when no tiles are drawn.
- **A download link is asked for lazily** (R21): at `expiresAt` the core marks the link expired
  (a timer of at most a day); the next show, zoom or load error asks for a new one. Each link
  is a kn-files audit event, so an image never refreshes on a timer alone.
- **`Location` is the `device` effect `location.locate {accuracy, timeoutMs}`**, offered with the
  context capability `location`; the answer is `{value: {latitude, longitude, accuracyMeters}}`
  or `{value: {refused: denied | unavailable | timeout}}`. The web host's `geolocationLocate`
  (`@kn/ui-core` `host/`) caps the wait at 10 s. The shell offers `location` only where the page's
  Permissions-Policy allows geolocation: the seeded `edge.response-headers` `shell` profile says
  `geolocation=()`, so `locate` stays hidden until an operator (or a later security PR) allows
  `geolocation=(self)`.
- **Copy:** the renderer's own words are `blocks.image.*` and `blocks.map.*` (`@kn/blocks`
  `messages.ts`); what the core resolves is `kn.map.*` in `core.ui-messages`.
- **The bench** is `kn-ui-core/benches/core.rs` → `map_points` (2,000 points, the rows' answer
  and the viewport's layout, 16 ms), not `map.bench.ts`.
- **View rules** (`VIEW_PROP_INVALID`, kn-core `media_rules` and `check.ts`
  `mediaRuleProblems`): `kn.image` names exactly one of `url` and `attachment`, and `alt` unless
  `decorative`; `kn.map` names exactly one of `source` and `field`, and a source map its `rows`,
  `location` and `label`. Corpus cases `image-url-and-attachment`, `image-without-alt`,
  `map-source-without-label`, `map-without-data`.

### Wizard, split view and dashboard (G–I, C5)

- **Models in the core.** The wizard's step model, the split view's panes and percent and the
  dashboard's layout are the UI core's (R35, R42; p2/46), so a native renderer draws the same model.
  The wizard and split view keep their step, percent and collapse as block locals.
- **Messages** are `blocks.wizard.*` and `blocks.splitView.*` in `@kn/blocks` (as p2/43's
  `blocks.stat.*`), not `core.ui-messages` `kn.wizard.*` (§7).
- **Slot counts** (2–12 steps, 1–48 tiles) and the tile title "required unless the child names
  itself" are not in the props schema: slot schemas carry no counts.
- **Compact progress** is drawn by the wizard itself (a `progressbar`), not a `kn.progress` node.
- **Over a form**, the form's own Save is hidden while it holds a wizard; Submit saves it. A required
  view input or a false `valid` shows one wizard-level message (`kn-wizard-problem`) and focuses the
  input, not an error at each view input; form fields show their errors as in p2/34.
- **C5's upgrade** is `PACKAGED_UPGRADERS` in `view-runtime/upgrade.ts`, which the builder's
  Upgrade runs; the seeded setup view is rewritten in `ui-views.json`.
- **`ui.layout.split`** stores the ratio (0.2–0.6); the divider's `aria-valuenow` is its percent.
