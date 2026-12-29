//! Small made-up PDFs for the form tests (spec p6/17 §6), written object by object. No official form
//! is in the repository. The build tool's tests (`host/tests/forms.rs`) read this file too.

/// The size of [`Source`]'s page, in points.
pub(crate) const PAGE: (f64, f64) = (400.0, 200.0);

/// The page's own content: a line of text and a red bar.
const CONTENT: &str = "BT /F 24 Tf 60 100 Td (Official text) Tj ET 1 0 0 rg 20 20 30 10 re f";

/// A text field at `60 140 260 160` with a script in it.
pub(crate) const SCRIPTED_WIDGET: &str = "<</Type/Annot/Subtype/Widget/FT/Tx/T(name)/Rect[60 140 260 160]/P 3 0 R\
                                          /AA<</K<</S/JavaScript/JS(app.alert\\(1\\))>>>>>>";

/// A one-page PDF: objects 1 to 5 are the catalog, the page tree, the page, its font and its
/// content; `extra` are the objects from 6 on.
pub(crate) struct Source {
    pub(crate) version: &'static str,
    /// Entries of the catalog.
    pub(crate) catalog: String,
    /// Entries of the page.
    pub(crate) page: String,
    /// Entries of the page's resources, beside its font `F`.
    pub(crate) resources: String,
    /// Operators after the page's own.
    pub(crate) content: String,
    pub(crate) extra: Vec<Vec<u8>>,
}

impl Default for Source {
    fn default() -> Self {
        Self {
            version: "1.7",
            catalog: String::new(),
            page: String::new(),
            resources: String::new(),
            content: String::new(),
            extra: Vec::new(),
        }
    }
}

impl Source {
    /// A page with a form of `fields`, each a dictionary of its own from object 6 on. The first
    /// `roots` are the form's fields, and all are on the page.
    pub(crate) fn form(roots: usize, fields: &[&str]) -> Self {
        let list = |n: usize| (0..n).map(|i| format!("{} 0 R ", i + 6)).collect::<String>();
        Self {
            catalog: format!("/AcroForm<</Fields[{}]>>", list(roots)),
            page: format!("/Annots[{}]", list(fields.len())),
            extra: fields.iter().map(|field| field.as_bytes().to_vec()).collect(),
            ..Self::default()
        }
    }

    pub(crate) fn bytes(&self) -> Vec<u8> {
        let content = format!("{CONTENT} {}", self.content);
        let mut objects = vec![
            format!("<</Type/Catalog/Pages 2 0 R{}>>", self.catalog).into_bytes(),
            b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
            format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {} {}]/Resources<</Font<</F 4 0 R>>{}>>/Contents 5 0 R{}>>",
                PAGE.0, PAGE.1, self.resources, self.page
            )
            .into_bytes(),
            b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
            stream("", content.as_bytes()),
        ];
        objects.extend(self.extra.iter().cloned());
        file(self.version, &objects, "")
    }
}

/// A stream object with the entries `dict`.
pub(crate) fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut object = format!("<<{dict}/Length {}>>stream\n", data.len()).into_bytes();
    object.extend_from_slice(data);
    object.extend_from_slice(b"\nendstream");
    object
}

/// A PDF of `objects`, numbered from 1, whose first is the catalog.
pub(crate) fn file(version: &str, objects: &[Vec<u8>], trailer: &str) -> Vec<u8> {
    let mut out = format!("%PDF-{version}\n").into_bytes();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let table = out.len();
    let size = objects.len() + 1;
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<</Size {size}/Root 1 0 R{trailer}>>\nstartxref\n{table}\n%%EOF\n").as_bytes(),
    );
    out
}

/// The page of [`Source`] encrypted (RC4, 40 bits, the standard handler's revision 2, permissions
/// -4), with the owner password `owner`. `user_password` asks for `open` to read it. The hashes and
/// the ciphertext were computed once from ISO 32000-1's algorithms 1 to 4.
pub(crate) fn encrypted(user_password: bool) -> Vec<u8> {
    let (owner, user, content) = if user_password {
        (
            "8eeb095819662a774442fb072e3d9f19e9d130ec09a4d0061e78fe920f7ab62f",
            "be0be84b1334228f4d8366b1e09fcc8e4a9348c3d4aab1dd0fd379845a1d0594",
            "6975585ffb2ab86259e826f15894e0dccfb77cbc21180e56e885aa8b0242aecd566b302856759ebe2960bc36ebe15c7db8d6f546\
             f475ba959cb10a24ccdce8fb8875747986",
        )
    } else {
        (
            "c92422687facee686e373f10b5c7d04738053152f7e2ee30e11c69ec442576ab",
            "19794f9d50ebc9182f8a72bb20274501272fe2bee8bbe219d98cb9360ba26be1",
            "cc16974adb88e590f861c5970c9df9438d8162ea01eed4f0d99adbfd36fa7fef9b01c0b6490917157769ecc480e80fd78d911c37\
             67b4f4caf175d02c31f480126ff1729105",
        )
    };
    let bytes: Vec<u8> = content
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let digit = |c: u8| char::from(c).to_digit(16).unwrap_or(0) as u8;
            digit(pair[0]) << 4 | digit(pair[1])
        })
        .collect();
    let objects = [
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 200]/Resources<</Font<</F 4 0 R>>>>/Contents 5 0 R>>".to_vec(),
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_vec(),
        stream("", &bytes),
    ];
    let id = "000102030405060708090a0b0c0d0e0f";
    file(
        "1.4",
        &objects,
        &format!("/ID[<{id}><{id}>]/Encrypt<</Filter/Standard/V 1/R 2/P -4/O<{owner}>/U<{user}>>>"),
    )
}
