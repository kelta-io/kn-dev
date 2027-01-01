#let s = sys.inputs.s
#let ink = rgb(23, 28, 38)
#let muted = rgb(90, 98, 112)
#let hair = rgb(214, 218, 226)
#let sheet(width, height, margins, title, foot, pages, language, body) = {
  let parts = s.at(language).split("-")
  let region = parts.slice(1).find(one => one.len() == 2)
  set document(title: s.at(title))
  set text(font: "Noto Sans", size: 9pt, fill: ink, lang: lower(parts.at(0)), region: region, hyphenate: false)
  set par(leading: 0.55em, spacing: 0.9em)
  set page(
    width: width, height: height,
    margin: (top: margins.at(0), x: margins.at(1), bottom: margins.at(2)),
    footer: context {
      set text(size: 7pt, fill: muted)
      let words = s.at(pages).replace("{pages}", str(counter(page).final().first())).replace("{page}", str(here().page()))
      grid(columns: (1fr, auto), column-gutter: 12pt, s.at(foot), words)
    },
  )
  show heading: set block(above: 1.4em, below: 0.7em, sticky: true)
  body
}
#let head(title, brand, from, count) = {
  if brand != none { block(below: 6pt, text(size: 8pt, fill: muted, weight: "bold", s.at(brand))) }
  heading(level: 1, text(size: 17pt, s.at(title)))
  for i in range(from, from + count) { block(above: 4pt, below: 4pt, text(fill: muted, s.at(i))) }
}
#let chosen(..items) = block(above: 8pt, below: 8pt, {
  set text(size: 8pt)
  for (label, value) in items.pos() { box(inset: (right: 14pt))[#text(fill: muted, s.at(label)) #s.at(value)]; h(0pt, weak: true) }
})
#let title(at, level) = heading(level: level, text(size: (11.5pt, 10pt, 9.5pt, 9pt, 9pt).at(level - 2), s.at(at)))
#let note(at) = block(above: 5pt, below: 5pt, text(size: 7.5pt, fill: muted, s.at(at)))
#let span((at, marks)) = {
  let it = text(weight: if "bold" in marks { "bold" } else { "regular" }, s.at(at))
  if "italic" in marks { it = skew(ax: -12deg, reflow: false, it) }
  if "underline" in marks { it = underline(it) }
  if "strike" in marks { it = strike(it) }
  it
}
#let prose(style, marker, depth, ..spans) = {
  let it = spans.pos().map(span).join()
  if style == "heading" { it = strong(it) }
  if marker != none { it = grid(columns: (12pt, 1fr), s.at(marker), it) }
  let bar = if style == "quote" { (left: 1.5pt + hair) } else { none }
  block(above: 6pt, below: 6pt, inset: (left: depth * 12pt + if style == "quote" { 8pt } else { 0pt }), stroke: bar, it)
}
#let tiles(columns, width, ..items) = block(above: 12pt, below: 12pt, grid(
  columns: (width,) * columns, gutter: 8pt, inset: 8pt, stroke: 0.6pt + hair,
  ..items.pos().map(((label, value, change, size)) => grid.cell(breakable: false, {
    set par(spacing: 6pt)
    text(size: 7.5pt, fill: muted, s.at(label))
    parbreak()
    text(size: size, weight: "bold", s.at(value))
    if change != none { parbreak(); text(size: 7.5pt, fill: muted, s.at(change)) }
  })),
))
#let beside(columns, gap, ..items) = block(above: 10pt, below: 10pt, grid(columns: (1fr,) * columns, gutter: gap, ..items))
#let tiled(tone, lines, size, width, steps) = tiling(size: (size, size), {
  place(rect(width: size, height: size, fill: tone))
  place(curve(stroke: (paint: lines, thickness: width, cap: "round"), ..steps))
})
#let legend(..items) = block(above: 4pt, below: 4pt, {
  set text(size: 7.5pt)
  for (at, paint, shows, dashes) in items.pos() {
    box(inset: (right: 10pt), {
      box(width: if shows == "line" { 16pt } else { 10pt }, height: 6pt, if shows == "line" {
        place(dy: 3pt, line(length: 16pt, stroke: (paint: paint, thickness: 1.5pt, dash: dashes)))
      } else if shows == "dot" {
        place(dx: 2pt, circle(radius: 3pt, fill: paint))
      } else { rect(width: 10pt, height: 6pt, fill: paint) })
      h(4pt)
      s.at(at)
    })
    h(0pt, weak: true)
  }
})
#let drawing(alt, width, height, body) = figure(alt: s.at(alt), block(breakable: false, width: width, height: height, align(top + start, body)))
#let label(x, y, at, anchor, size, tone, bold) = {
  let wide = 2000pt
  let (from, side) = if anchor == start { (x, start) } else if anchor == end { (x - wide, end) } else { (x - wide / 2, center) }
  place(dx: from, dy: y - size, box(width: wide, height: 2 * size, align(
    horizon + side, text(size: size, fill: tone, weight: if bold { "bold" } else { "regular" }, s.at(at)),
  )))
}
#let run(from, count, bold) = range(from, from + count).map(i => if bold { strong(s.at(i)) } else { s.at(i) })
#let rows(size, widths, aligns, heads, heights, ..cells) = {
  set text(size: size)
  set block(above: 9pt, below: 9pt)
  table(
    columns: widths, rows: heights.map(((height, count)) => (height,) * count).flatten(), align: aligns, inset: (x: 4pt, y: 3pt),
    stroke: (x, y) => (bottom: 0.4pt + hair),
    table.header(..heads.map(((at, colspan, rowspan, side)) => table.cell(
      colspan: colspan, rowspan: rowspan, align: side + bottom, fill: rgb(244, 245, 248), strong(s.at(at)),
    ))),
    ..cells.pos().flatten(),
  )
}
