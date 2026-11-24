//! Spec p6/09 C8: the parse vectors of each format, the zip-bomb caps and the far-corner cell.

use std::io::Write;

use serde_json::{Value, json};

use super::{Format, Limits, ParseError, Parsed, parse};

const LIMITS: Limits = Limits {
    max_rows: 10_000,
    max_columns: 200,
    xlsx_max_uncompressed_bytes: 1024 * 1024,
    xlsx_max_entries: 100,
};

fn s(text: &str) -> Option<Value> {
    Some(Value::String(text.to_owned()))
}

fn csv_with(text: &[u8], delimiter: u8) -> Result<Parsed, ParseError> {
    parse(Format::Csv, text, delimiter, LIMITS)
}

fn csv_ok(text: &str) -> Parsed {
    csv_with(text.as_bytes(), b',').unwrap_or_else(|error| panic!("{text:?}: {error:?}"))
}

#[test]
fn csv_vectors() {
    // RFC 4180 quoting: the delimiter, doubled quotes and a line break inside a quoted field.
    let parsed = csv_ok("title,code\n\"a, b\",\"say \"\"hi\"\"\"\n\"line\none\",x\n");
    assert_eq!(parsed.columns, ["title", "code"]);
    assert_eq!(
        parsed.rows,
        vec![vec![s("a, b"), s("say \"hi\"")], vec![s("line\none"), s("x")]]
    );

    // One leading BOM dropped; `\r\n` line ends; a trailing empty line ignored.
    let parsed = csv_ok("\u{feff}title,code\r\na,b\r\n\r\n");
    assert_eq!(parsed.columns, ["title", "code"]);
    assert_eq!(parsed.rows, vec![vec![s("a"), s("b")]]);

    // An empty cell is absent, never an empty string.
    assert_eq!(csv_ok("title,code\n,b\n").rows, vec![vec![None, s("b")]]);

    // Every delimiter C5 admits.
    for &delimiter in b",;\t|" {
        let d = delimiter as char;
        let text = format!("title{d}code\na{d}b\n");
        let parsed = csv_with(text.as_bytes(), delimiter).unwrap_or_else(|error| panic!("{d:?}: {error:?}"));
        assert_eq!(parsed.rows, vec![vec![s("a"), s("b")]], "{d:?}");
    }

    // A short record names its data row.
    assert_eq!(
        csv_with(b"title,code\na,b\nc\n", b','),
        Err(ParseError::Invalid {
            row: Some(2),
            reason: "cell-count"
        })
    );
    // Invalid UTF-8.
    assert_eq!(
        csv_with(b"title\n\xff\n", b','),
        Err(ParseError::Invalid {
            row: None,
            reason: "utf-8"
        })
    );
    // No `#` comment lines: a `#` line is a data row.
    assert_eq!(csv_ok("title\n#x\n").rows, vec![vec![s("#x")]]);
    // A header only, or nothing at all, is empty.
    assert_eq!(csv_with(b"title,code\n", b','), Err(ParseError::Empty));
    assert_eq!(csv_with(b"", b','), Err(ParseError::Empty));
    // Header rules.
    assert_eq!(
        csv_with(b"title,title\na,b\n", b','),
        Err(ParseError::ColumnDuplicate { column: "title".into() })
    );
    assert_eq!(
        csv_with(b"title,\na,b\n", b','),
        Err(ParseError::Invalid {
            row: None,
            reason: "empty-column"
        })
    );
    let long = format!("{}\nx\n", "c".repeat(256));
    assert_eq!(
        csv_with(long.as_bytes(), b','),
        Err(ParseError::Invalid {
            row: None,
            reason: "column-too-long"
        })
    );
}

#[test]
fn row_and_column_limits() {
    let limits = Limits {
        max_rows: 2,
        max_columns: 2,
        ..LIMITS
    };
    assert!(parse(Format::Csv, b"a\n1\n2\n", b',', limits).is_ok());
    assert_eq!(
        parse(Format::Csv, b"a\n1\n2\n3\n", b',', limits),
        Err(ParseError::TooManyRows { limit: 2 })
    );
    assert_eq!(
        parse(Format::Csv, b"a,b,c\n1,2,3\n", b',', limits),
        Err(ParseError::Invalid {
            row: None,
            reason: "too-many-columns"
        })
    );
    assert!(parse(Format::Json, br#"[{"a":1},{"a":2}]"#, b',', limits).is_ok());
    assert_eq!(
        parse(Format::Json, br#"[{"a":1},{"a":2},{"a":3}]"#, b',', limits),
        Err(ParseError::TooManyRows { limit: 2 })
    );
    assert_eq!(
        parse(Format::Json, br#"[{"a":1,"b":2,"c":3}]"#, b',', limits),
        Err(ParseError::Invalid {
            row: None,
            reason: "too-many-columns"
        })
    );
}

fn json_ok(text: &str) -> Parsed {
    parse(Format::Json, text.as_bytes(), b',', LIMITS).unwrap_or_else(|error| panic!("{text}: {error:?}"))
}

fn json_err(text: &str) -> ParseError {
    match parse(Format::Json, text.as_bytes(), b',', LIMITS) {
        Ok(parsed) => panic!("{text}: parsed {parsed:?}"),
        Err(error) => error,
    }
}

#[test]
fn json_vectors() {
    // The columns are the union of member names in first-seen order; absent is None, null clears.
    let parsed = json_ok(r#"[{"b":1,"a":"x"},{"c":true,"a":null},{}]"#);
    assert_eq!(parsed.columns, ["b", "a", "c"]);
    assert_eq!(
        parsed.rows,
        vec![
            vec![Some(json!(1)), s("x"), None],
            vec![None, Some(Value::Null), Some(json!(true))],
            vec![None, None, None],
        ]
    );
    // Number forms keep their JSON type; an array of strings is a multi-picklist.
    let parsed = json_ok(r#"[{"n":-1.5e2,"i":12,"m":["a","b"]}]"#);
    // The workspace's serde_json keeps a number's text (`arbitrary_precision`): compare values.
    let row = &parsed.rows[0];
    assert_eq!(row[0].as_ref().and_then(Value::as_f64), Some(-150.0));
    assert_eq!(row[1], Some(json!(12)));
    assert_eq!(row[2], Some(json!(["a", "b"])));

    // A non-array top level, a nested object, an array of numbers, a non-object element.
    assert_eq!(
        json_err(r#"{"a":1}"#),
        ParseError::Invalid {
            row: None,
            reason: "json"
        }
    );
    assert_eq!(
        json_err(r#"[{"a":1},{"a":{"b":1}}]"#),
        ParseError::Invalid {
            row: Some(2),
            reason: "element"
        }
    );
    assert_eq!(
        json_err(r#"[{"a":[1]}]"#),
        ParseError::Invalid {
            row: Some(1),
            reason: "element"
        }
    );
    assert_eq!(
        json_err(r#"[{"a":1}, 3]"#),
        ParseError::Invalid {
            row: Some(2),
            reason: "element"
        }
    );
    // I-JSON: a duplicate member name; trailing content after the array.
    assert_eq!(
        json_err(r#"[{"a":1,"a":2}]"#),
        ParseError::Invalid {
            row: Some(1),
            reason: "element"
        }
    );
    assert_eq!(
        json_err(r#"[{"a":1}] x"#),
        ParseError::Invalid {
            row: None,
            reason: "json"
        }
    );
    assert_eq!(json_err("[]"), ParseError::Empty);
}

#[test]
fn json_is_streamed() {
    // A 10 MiB array parses element by element. The memory bound is the cells kept, not a
    // `Value` tree of the whole file: each element is checked and stored as its cells.
    let element = format!(r#"{{"title":"{}"}}"#, "x".repeat(1000));
    let count = 10 * 1024 * 1024 / element.len();
    let text = format!("[{}]", vec![element.as_str(); count].join(","));
    let limits = Limits {
        max_rows: 100_000,
        ..LIMITS
    };
    let parsed = parse(Format::Json, text.as_bytes(), b',', limits).unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(parsed.rows.len(), count);

    // A non-array top level is refused at its first byte: the rest is never read.
    let mut object = String::from("{");
    object.push_str(&"\"a\":1,".repeat(100_000));
    assert_eq!(
        parse(Format::Json, object.as_bytes(), b',', LIMITS),
        Err(ParseError::Invalid {
            row: None,
            reason: "json"
        })
    );
}

// ---------------------------------------------------------------------------------------------
// .xlsx: workbooks are built here from their XML parts, so each vector is exact.

/// One worksheet cell: `(reference, xml of the <c> element's attributes and children)`.
fn sheet(cells: &[&str]) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>{}</sheetData></worksheet>"#,
        cells.concat()
    )
}

fn inline(reference: &str, text: &str) -> String {
    format!(r#"<c r="{reference}" t="inlineStr"><is><t>{text}</t></is></c>"#)
}

fn number_cell(reference: &str, value: &str) -> String {
    format!(r#"<c r="{reference}"><v>{value}</v></c>"#)
}

/// The parts of a one-sheet workbook; `extra` adds or replaces parts.
fn workbook(sheet_xml: &str, extra: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut parts: Vec<(String, Vec<u8>)> = vec![
        (
            "[Content_Types].xml".into(),
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/><Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/></Types>"#.to_vec(),
        ),
        (
            "_rels/.rels".into(),
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#.to_vec(),
        ),
        (
            "xl/workbook.xml".into(),
            br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Rows" sheetId="1" r:id="rId1"/><sheet name="Other" sheetId="2" r:id="rId3"/></sheets></workbook>"#.to_vec(),
        ),
        (
            "xl/_rels/workbook.xml.rels".into(),
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#.to_vec(),
        ),
        (
            // Style 1 is a date (numFmt 14), style 2 a date-time (numFmt 22).
            "xl/styles.xml".into(),
            br#"<?xml version="1.0" encoding="UTF-8"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/><xf numFmtId="22" applyNumberFormat="1"/></cellXfs></styleSheet>"#.to_vec(),
        ),
        ("xl/worksheets/sheet1.xml".into(), sheet_xml.as_bytes().to_vec()),
        ("xl/worksheets/sheet2.xml".into(), sheet(&[&inline("A1", "other")]).into_bytes()),
    ];
    for (name, bytes) in extra {
        parts.retain(|(existing, _)| existing != name);
        parts.push(((*name).to_owned(), bytes.clone()));
    }
    zip_of(&parts)
}

fn zip_of(parts: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut out);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in parts {
            writer
                .start_file(name.as_str(), options)
                .unwrap_or_else(|error| panic!("{error}"));
            writer.write_all(bytes).unwrap_or_else(|error| panic!("{error}"));
        }
        writer.finish().unwrap_or_else(|error| panic!("{error}"));
    }
    out.into_inner()
}

fn xlsx_with(bytes: &[u8], limits: Limits) -> Result<Parsed, ParseError> {
    parse(Format::Xlsx, bytes, b',', limits)
}

#[test]
fn xlsx_vectors() {
    let book = workbook(
        &sheet(&[
            r#"<row r="1">"#,
            &inline("A1", "title"),
            &inline("B1", "amount"),
            &inline("C1", "due"),
            &inline("D1", "at"),
            &inline("E1", "done"),
            "</row>",
            r#"<row r="2">"#,
            &inline("A2", "first"),
            &number_cell("B2", "1.0"),
            r#"<c r="C2" s="1"><v>46349</v></c>"#,
            r#"<c r="D2" s="2"><v>46349.5</v></c>"#,
            r#"<c r="E2" t="b"><v>1</v></c>"#,
            "</row>",
            // A formula's cached result is the value.
            r#"<row r="3">"#,
            &inline("A3", "second"),
            r#"<c r="B3"><f>1+1.5</f><v>2.5</v></c>"#,
            "</row>",
            // Trailing empty rows: present in the XML, no value.
            r#"<row r="4"><c r="A4"/></row><row r="5"/>"#,
        ]),
        &[],
    );
    let parsed = xlsx_with(&book, LIMITS).unwrap_or_else(|error| panic!("{error:?}"));
    assert_eq!(parsed.columns, ["title", "amount", "due", "at", "done"]);
    assert_eq!(
        parsed.rows,
        vec![
            vec![
                s("first"),
                Some(json!(1)),
                s("2026-11-23"),
                s("2026-11-23T12:00:00Z"),
                Some(json!(true))
            ],
            vec![s("second"), Some(json!(2.5)), None, None, None],
        ]
    );

    // An error cell names its data row.
    let book = workbook(
        &sheet(&[&inline("A1", "title"), r#"<c r="A2" t="e"><v>#DIV/0!</v></c>"#]),
        &[],
    );
    assert_eq!(
        xlsx_with(&book, LIMITS),
        Err(ParseError::Invalid {
            row: Some(1),
            reason: "error-cell"
        })
    );

    // A header only is empty; a value under no header is refused.
    let book = workbook(&sheet(&[&inline("A1", "title")]), &[]);
    assert_eq!(xlsx_with(&book, LIMITS), Err(ParseError::Empty));
    let book = workbook(&sheet(&[&inline("A1", "title"), &inline("B2", "stray")]), &[]);
    assert_eq!(
        xlsx_with(&book, LIMITS),
        Err(ParseError::Invalid {
            row: Some(1),
            reason: "empty-column"
        })
    );

    // Not a zip at all.
    assert_eq!(
        xlsx_with(b"title\n1\n", LIMITS),
        Err(ParseError::Invalid {
            row: None,
            reason: "xlsx"
        })
    );
}

#[test]
fn xlsx_bomb_is_refused_while_inflating() {
    let too_large = Err(ParseError::Invalid {
        row: None,
        reason: "too-large",
    });
    let limits = Limits {
        xlsx_max_uncompressed_bytes: 64 * 1024,
        xlsx_max_entries: 12,
        ..LIMITS
    };
    let base = sheet(&[&inline("A1", "title"), &inline("A2", "x")]);
    assert!(xlsx_with(&workbook(&base, &[]), limits).is_ok());

    // One entry that inflates past the cap.
    let bomb = vec![b' '; 65 * 1024];
    assert_eq!(
        xlsx_with(&workbook(&base, &[("xl/bomb.xml", bomb.clone())]), limits),
        too_large
    );

    // An entry whose headers declare a small size: the declared sizes are rewritten to 1 byte in
    // both the local header and the central directory; only bytes inflated count.
    let mut lying = workbook(&base, &[("xl/bomb.xml", bomb)]);
    declare_size(&mut lying, "xl/bomb.xml", 1);
    // The zip reader stops at the declared size and fails the entry's CRC, so the lie is refused
    // as a bad archive before calamine reads a byte; never accepted.
    assert_eq!(
        xlsx_with(&lying, limits),
        Err(ParseError::Invalid {
            row: None,
            reason: "xlsx"
        })
    );

    // The total across entries, each under the cap.
    let half = vec![b' '; 40 * 1024];
    assert_eq!(
        xlsx_with(
            &workbook(&base, &[("xl/a.xml", half.clone()), ("xl/b.xml", half)]),
            limits
        ),
        too_large
    );

    // More entries than bulk.xlsx.max-entries.
    let many: Vec<(String, Vec<u8>)> = (0..6).map(|n| (format!("xl/extra{n}.xml"), b"<x/>".to_vec())).collect();
    let many: Vec<(&str, Vec<u8>)> = many
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.clone()))
        .collect();
    assert_eq!(xlsx_with(&workbook(&base, &many), limits), too_large);

    // A shared-strings table past the cap, and one whose declared uniqueCount its bytes cannot hold.
    let mut strings =
        String::from(r#"<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#);
    strings.push_str(&"<si><t>xxxxxxxxxx</t></si>".repeat(3000));
    strings.push_str("</sst>");
    assert_eq!(
        xlsx_with(
            &workbook(&base, &[("xl/sharedStrings.xml", strings.into_bytes())]),
            limits
        ),
        too_large
    );
    let lying_count = br#"<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" count="1" uniqueCount="4000000000"><si><t>title</t></si></sst>"#;
    assert_eq!(
        xlsx_with(
            &workbook(&base, &[("xl/sharedStrings.xml", lying_count.to_vec())]),
            limits
        ),
        too_large
    );
}

/// Rewrites the uncompressed size `name`'s local header and central-directory entry declare.
fn declare_size(zip: &mut [u8], name: &str, size: u32) {
    let name = name.as_bytes();
    let size = size.to_le_bytes();
    let mut at = 0;
    let mut rewritten = 0;
    while at + 46 <= zip.len() {
        if zip[at..at + 4] == [0x50, 0x4b, 0x03, 0x04] {
            let length = u16::from_le_bytes([zip[at + 26], zip[at + 27]]) as usize;
            if zip.get(at + 30..at + 30 + length) == Some(name) {
                zip[at + 22..at + 26].copy_from_slice(&size);
                rewritten += 1;
            }
        } else if zip[at..at + 4] == [0x50, 0x4b, 0x01, 0x02] {
            let length = u16::from_le_bytes([zip[at + 28], zip[at + 29]]) as usize;
            if zip.get(at + 46..at + 46 + length) == Some(name) {
                zip[at + 24..at + 28].copy_from_slice(&size);
                rewritten += 1;
            }
        }
        at += 1;
    }
    assert_eq!(rewritten, 2, "the local header and the central directory entry");
}

#[test]
fn xlsx_far_corner_is_refused_before_allocating() {
    let too_large = Err(ParseError::Invalid {
        row: None,
        reason: "too-large",
    });
    // One cell at the sheet's last position: refused by its position, before any row or column
    // storage up to it exists (`rows` and `header` grow only for admitted positions).
    let far = workbook(&sheet(&[&inline("A1", "title"), &inline("XFD1048576", "x")]), &[]);
    let before = super::alloc_probe::allocated();
    assert_eq!(xlsx_with(&far, LIMITS), too_large);
    let used = super::alloc_probe::allocated().saturating_sub(before);
    // The archive check's buffer and calamine's reader buffers are a few hundred KiB; a dense
    // rectangle to XFD1048576 would be gigabytes.
    assert!(used < 8 * 1024 * 1024, "{used} bytes allocated");

    // One cell past bulk.max-columns, in the header row.
    let limits = Limits {
        max_columns: 3,
        ..LIMITS
    };
    let wide = workbook(&sheet(&[&inline("A1", "title"), &inline("D1", "fourth")]), &[]);
    assert_eq!(xlsx_with(&wide, limits), too_large);
    // A data row past bulk.max-rows + 1 by position.
    let limits = Limits { max_rows: 2, ..LIMITS };
    let deep = workbook(&sheet(&[&inline("A1", "title"), &inline("A9", "x")]), &[]);
    assert_eq!(xlsx_with(&deep, limits), too_large);
}
