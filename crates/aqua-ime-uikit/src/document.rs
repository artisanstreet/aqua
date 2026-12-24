use aqua_ime_appkit::model::Session;
use aqua_protocol::Utf16Range;

#[derive(Clone, Copy, Debug, Default)]
pub struct Excerpt(Utf16Range);

impl Excerpt {
    pub fn of(session: &Session) -> Self {
        match session.document() {
            Some(document) => {
                let units = u32::try_from(document.text.encode_utf16().count())
                    .expect("invariant: the visible UTF-16 window fits the document");
                let start = document.window_start;
                let marked = session
                    .marked_range()
                    .filter(|marked| (start..=start + units).contains(&marked.start))
                    .map_or(0, Utf16Range::len);
                Self(Utf16Range::new(start, start + units + marked))
            }
            None => Self::default(),
        }
    }

    pub fn length(self) -> usize {
        self.0.len() as usize
    }

    pub fn local(self, absolute: u32) -> usize {
        (absolute.clamp(self.0.start, self.0.end) - self.0.start) as usize
    }

    pub fn absolute(self, local: usize) -> u32 {
        self.0.start + local.min(self.length()) as u32
    }

    pub fn range(self, start: usize, end: usize) -> Utf16Range {
        Utf16Range::new(self.absolute(start), self.absolute(end))
    }
}
