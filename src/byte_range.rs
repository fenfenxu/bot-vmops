//! Single `bytes` range shared by file-manager media preview and public
//! review-pack files. A comma means multiple ranges and is rejected.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ByteRange {
    pub(crate) start: u64,
    pub(crate) end: u64,
}

impl ByteRange {
    pub(crate) fn len(self) -> u64 {
        self.end - self.start + 1
    }

    pub(crate) fn content_range(self, size: u64) -> String {
        format!("bytes {}-{}/{size}", self.start, self.end)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RangeSelection {
    /// No usable Range header: return the full representation with 200.
    Full,
    /// One satisfiable byte range.
    Partial(ByteRange),
    /// Header was present but empty, malformed, multi-range, or past the end.
    Unsatisfiable,
}

pub(crate) fn select_range(header: Option<&str>, size: u64) -> RangeSelection {
    match header {
        None => RangeSelection::Full,
        Some(value) => match byte_range(value, size) {
            Some(range) => RangeSelection::Partial(range),
            None => RangeSelection::Unsatisfiable,
        },
    }
}

pub(crate) fn unsatisfiable_content_range(size: u64) -> String {
    format!("bytes */{size}")
}

pub(crate) fn byte_range(value: &str, size: u64) -> Option<ByteRange> {
    if size == 0 {
        return None;
    }
    let value = value.strip_prefix("bytes=")?;
    if value.contains(',') {
        return None;
    }
    if let Some(suffix) = value.strip_prefix('-') {
        let suffix = suffix.parse::<u64>().ok()?;
        if suffix == 0 {
            return None;
        }
        let length = suffix.min(size);
        return Some(ByteRange {
            start: size - length,
            end: size - 1,
        });
    }
    let (start, end) = value.split_once('-')?;
    let start = start.parse::<u64>().ok()?;
    if start >= size {
        return None;
    }
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    (start <= end).then_some(ByteRange { start, end })
}

#[cfg(test)]
mod tests {
    use super::{ByteRange, RangeSelection, byte_range, select_range};

    #[test]
    fn parses_single_byte_ranges_and_rejects_invalid_ranges() {
        assert_eq!(
            byte_range("bytes=0-1", 5),
            Some(ByteRange { start: 0, end: 1 })
        );
        assert_eq!(
            byte_range("bytes=2-", 5),
            Some(ByteRange { start: 2, end: 4 })
        );
        assert_eq!(
            byte_range("bytes=-2", 5),
            Some(ByteRange { start: 3, end: 4 })
        );
        assert_eq!(
            byte_range("bytes=-20", 5),
            Some(ByteRange { start: 0, end: 4 })
        );
        for invalid in [
            "items=0-1",
            "bytes=5-",
            "bytes=2-1",
            "bytes=-0",
            "bytes=0-1,3-4",
        ] {
            assert_eq!(byte_range(invalid, 5), None, "{invalid}");
        }
        assert_eq!(byte_range("bytes=0-", 0), None);
    }

    #[test]
    fn missing_header_is_full_and_multi_range_is_unsatisfiable() {
        assert_eq!(select_range(None, 5), RangeSelection::Full);
        assert_eq!(select_range(None, 0), RangeSelection::Full);
        assert_eq!(
            select_range(Some("bytes=0-"), 5),
            RangeSelection::Partial(ByteRange { start: 0, end: 4 })
        );
        assert_eq!(
            select_range(Some("bytes=0-1,3-4"), 5),
            RangeSelection::Unsatisfiable
        );
        assert_eq!(
            select_range(Some("bytes=0-"), 0),
            RangeSelection::Unsatisfiable
        );
        assert_eq!(
            ByteRange { start: 8, end: 11 }.content_range(17),
            "bytes 8-11/17"
        );
    }
}
