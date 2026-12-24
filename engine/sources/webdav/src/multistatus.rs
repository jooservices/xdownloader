//! Reading the answer of a WebDAV server to `PROPFIND`.

use percent_encoding::percent_decode_str;
use quick_xml::{
    Reader,
    events::{BytesRef, Event},
};
use std::time::UNIX_EPOCH;
use url::Url;
use xd_core::control::Failure;
use xd_net_kit::ListedEntry;

pub(crate) fn bad_failure() -> Failure {
    Failure::new("source.bad_response")
}

/// The entries of a `207 Multi-Status` answer, with the address `base` as the place that the
/// links of the answer are counted from. The folder that was asked for is among them. An answer
/// that is not XML, or a link that makes no sense, is `source.bad_response`.
///
/// A property counts only when its `propstat` says `200`; names of the XML are compared without
/// their prefix, because servers write `d:`, `D:` or none.
///
/// # Errors
/// `source.bad_response`.
pub fn read_multistatus(xml: &str, base: &Url) -> Result<Vec<ListedEntry>, Failure> {
    let mut reader = Reader::from_str(xml);
    let mut read = Read::default();
    loop {
        match reader.read_event().map_err(|_| bad_failure())? {
            Event::Start(tag) => read.open(tag.local_name().as_ref()),
            Event::Empty(tag) => {
                read.open(tag.local_name().as_ref());
                read.close(tag.local_name().as_ref(), base)?;
            }
            Event::End(tag) => read.close(tag.local_name().as_ref(), base)?,
            Event::Text(text) => read.text.push_str(&text.xml10_content()),
            Event::GeneralRef(entity) => read.text.push(reference(&entity)?),
            Event::Eof => return Ok(read.entries),
            _ => {}
        }
    }
}

/// The character that `&name;` or `&#number;` stands for.
fn reference(entity: &BytesRef<'_>) -> Result<char, Failure> {
    if let Some(found) = entity.resolve_char_ref().map_err(|_| bad_failure())? {
        return Ok(found);
    }
    match &**entity {
        "amp" => Ok('&'),
        "lt" => Ok('<'),
        "gt" => Ok('>'),
        "quot" => Ok('"'),
        "apos" => Ok('\''),
        _ => Err(bad_failure()),
    }
}

/// Which text is being read.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Field {
    #[default]
    None,
    Href,
    Size,
    Modified,
    Status,
}

/// What one `propstat` says.
#[derive(Default)]
struct Props {
    size: Option<u64>,
    modified: Option<i64>,
    folder: bool,
    ok: bool,
}

/// What one `response` says.
#[derive(Default)]
struct Draft {
    href: String,
    props: Props,
}

#[derive(Default)]
struct Read {
    entries: Vec<ListedEntry>,
    draft: Draft,
    seen: Props,
    field: Field,
    text: String,
}

impl Read {
    fn open(&mut self, name: &str) {
        self.text.clear();
        self.field = match name {
            "response" => {
                self.draft = Draft::default();
                Field::None
            }
            "propstat" => {
                self.seen = Props::default();
                Field::None
            }
            "collection" => {
                self.seen.folder = true;
                Field::None
            }
            "href" => Field::Href,
            "getcontentlength" => Field::Size,
            "getlastmodified" => Field::Modified,
            "status" => Field::Status,
            _ => Field::None,
        };
    }

    fn close(&mut self, name: &str, base: &Url) -> Result<(), Failure> {
        self.read_field();
        match name {
            "propstat" => self.keep(),
            "response" => self.finish(base)?,
            _ => {}
        }
        Ok(())
    }

    /// The text of the element that ends here, for the field that was opened.
    fn read_field(&mut self) {
        let text = self.text.trim();
        match self.field {
            Field::Href => self.draft.href = text.to_owned(),
            Field::Size => self.seen.size = text.parse().ok(),
            Field::Modified => self.seen.modified = http_date(text),
            Field::Status => self.seen.ok = text.split(' ').nth(1) == Some("200"),
            Field::None => {}
        }
        self.field = Field::None;
        self.text.clear();
    }

    /// The properties of a `propstat` that said `200` join the ones of the response.
    fn keep(&mut self) {
        if !self.seen.ok {
            return;
        }
        let seen = std::mem::take(&mut self.seen);
        let props = &mut self.draft.props;
        props.size = seen.size.or(props.size);
        props.modified = seen.modified.or(props.modified);
        props.folder |= seen.folder;
    }

    fn finish(&mut self, base: &Url) -> Result<(), Failure> {
        let draft = std::mem::take(&mut self.draft);
        let url = base.join(&draft.href).map_err(|_| bad_failure())?;
        let decoded = percent_decode_str(url.path()).decode_utf8_lossy();
        let path = decoded.trim_end_matches('/').to_owned();
        self.entries.push(ListedEntry {
            name: path.rsplit('/').next().unwrap_or_default().to_owned(),
            path,
            folder: draft.props.folder,
            size: draft.props.size.filter(|_| !draft.props.folder),
            modified: draft.props.modified,
        });
        Ok(())
    }
}

/// `Tue, 02 Jan 2024 03:04:05 GMT` as Unix milliseconds.
fn http_date(text: &str) -> Option<i64> {
    let date = httpdate::parse_http_date(text).ok()?;
    let since = date.duration_since(UNIX_EPOCH).unwrap_or_default();
    Some(i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}
