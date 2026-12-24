use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use super::{FontFamily, FontStyle, FontWeight, FontWidth};

/// Hard budget for one font's bytes (M06.9D): the same
/// 32 MiB ceiling discovery already applied per file, now
/// enforced at *load* and *registration* too, so no path
/// (lazy full load, cmap fallback to full parse, explicit
/// registration) can materialize more than this for one
/// face. Rationale: supported fonts are glyf and CFF
/// fonts and their collections. Files above the budget are
/// skipped during discovery.
/// Oversized input degrades through existing error contracts
/// (empty data -> parse error; registration rejected).
pub(crate) const MAX_FONT_BYTES: usize = 32 * 1024 * 1024;

/// Font byte storage (KPA-09A): owned bytes, or a filesystem
/// path loaded on first use (system-font discovery registers
/// paths only, so startup pays a directory walk, not file
/// reads or parses).
#[derive(Debug, Clone)]
enum Data {
    Owned(Arc<[u8]>),
    Lazy {
        path: PathBuf,
        len: usize,
        loaded: Arc<OnceLock<Arc<[u8]>>>,
    },
}

impl Data {
    fn get(&self) -> &Arc<[u8]> {
        match self {
            Data::Owned(bytes) => bytes,
            Data::Lazy { path, loaded, .. } => loaded.get_or_init(|| {
                // Bounded full load (M06.9D): metadata first,
                // then a `take(MAX + 1)` limited read so the
                // bytes actually read stay bounded even if
                // the file grows after the metadata check.
                // Oversized/unreadable loads degrade to empty
                // (existing failure sentinel: parse rejects).
                use std::io::Read;
                let bounded = (|| -> Option<Arc<[u8]>> {
                    let file = std::fs::File::open(path).ok()?;
                    if file.metadata().ok()?.len() > MAX_FONT_BYTES as u64 {
                        return None;
                    }
                    let mut buf = Vec::new();
                    file.take((MAX_FONT_BYTES + 1) as u64)
                        .read_to_end(&mut buf)
                        .ok()?;
                    if buf.len() > MAX_FONT_BYTES {
                        return None;
                    }
                    Some(Arc::from(buf))
                })();
                bounded.unwrap_or_else(|| Arc::from(&[][..]))
            }),
        }
    }
}

/// Representation of a typographic font.
#[derive(Debug, Clone)]
pub struct Font {
    family: FontFamily,
    weight: FontWeight,
    style: FontStyle,
    width: FontWidth,
    data: Data,
    face_index: u32,
}

impl Font {
    /// Creates a font from its binary data.
    pub fn new(family: FontFamily, data: impl Into<Arc<[u8]>>) -> Self {
        Self {
            family,
            weight: FontWeight::Regular,
            style: FontStyle::Normal,
            width: FontWidth::Normal,
            data: Data::Owned(data.into()),
            face_index: 0,
        }
    }

    /// Lazy font backed by a filesystem path (KPA-09A
    /// discovery): bytes are read on first `data()` access.
    pub(crate) fn from_path(family: FontFamily, path: PathBuf, len: usize) -> Self {
        Self {
            family,
            weight: FontWeight::Regular,
            style: FontStyle::Normal,
            width: FontWidth::Normal,
            face_index: 0,
            data: Data::Lazy {
                path,
                len,
                loaded: Arc::new(OnceLock::new()),
            },
        }
    }

    /// Number of faces declared by the collection, or one for a standalone
    /// font. The selected face is validated when the font is parsed.
    pub fn face_count(&self) -> u32 {
        match self.read_range(0, 12) {
            Some(header) if &header[..4] == b"ttcf" => {
                u32::from_be_bytes(header[8..12].try_into().expect("four bytes"))
            }
            Some(_) => 1,
            None => 0,
        }
    }

    pub(crate) fn with_family(mut self, family: FontFamily) -> Self {
        self.family = family;
        self
    }

    /// Select a face in a font collection. Standalone fonts use index zero.
    pub fn with_face_index(mut self, index: u32) -> Self {
        self.face_index = index;
        self
    }

    pub fn face_index(&self) -> u32 {
        self.face_index
    }

    // Configuration

    /// Sets the weight. A variable font is drawn at this
    /// weight, within the range it supports.
    pub fn with_weight(mut self, weight: FontWeight) -> Self {
        self.weight = weight;
        self
    }

    pub fn with_style(mut self, style: FontStyle) -> Self {
        self.style = style;
        self
    }

    /// Sets the width. A variable font with a width axis is
    /// drawn at this width, within the range it supports.
    pub fn with_width(mut self, width: FontWidth) -> Self {
        self.width = width;
        self
    }

    // Properties

    pub fn family(&self) -> &FontFamily {
        &self.family
    }

    pub fn weight(&self) -> FontWeight {
        self.weight
    }

    pub fn style(&self) -> FontStyle {
        self.style
    }

    pub fn width(&self) -> FontWidth {
        self.width
    }

    /// Original font data. For path-backed fonts
    /// this loads the file on first call.
    pub fn data(&self) -> &[u8] {
        self.data.get().as_ref()
    }

    /// Shared font bytes (for parsed-font caching). Loads
    /// path-backed fonts on first call.
    pub fn data_arc(&self) -> std::sync::Arc<[u8]> {
        self.data.get().clone()
    }

    /// Reads a byte range without necessarily loading the
    /// whole font (KPA-04B coverage extraction): owned fonts
    /// copy the slice; path-backed fonts `pread` the range
    /// (no full-file load). `None` on out-of-bounds or I/O
    /// failure.
    pub(crate) fn read_range(&self, offset: usize, len: usize) -> Option<Vec<u8>> {
        match &self.data {
            Data::Owned(bytes) => bytes
                .get(offset..offset.checked_add(len)?)
                .map(<[u8]>::to_vec),
            Data::Lazy { path, loaded, .. } => {
                if let Some(bytes) = loaded.get() {
                    return bytes
                        .get(offset..offset.checked_add(len)?)
                        .map(<[u8]>::to_vec);
                }
                // H-03: validate against the *opened* file
                // before allocating — the declared table
                // length comes from untrusted font bytes and
                // must never size an allocation by itself.
                // The metadata of the opened handle is the
                // authority (handles truncation/modification
                // since discovery). A single range is also
                // capped at the uniform font budget above:
                // legitimate consumers (directory, cmap
                // table) are far below it, and larger
                // requests degrade to `None` instead of
                // forcing a huge allocation. Note the cap
                // is a single-read bound; whole-font loads
                // are bounded separately in `Data::get`.
                if len > MAX_FONT_BYTES {
                    return None;
                }
                let end = offset.checked_add(len)?;
                use std::io::{Read, Seek, SeekFrom};
                let mut file = std::fs::File::open(path).ok()?;
                let file_len = file.metadata().ok()?.len();
                if u64::try_from(end).ok()? > file_len {
                    return None;
                }
                file.seek(SeekFrom::Start(offset as u64)).ok()?;
                let mut buf = Vec::new();
                // Fallible reserve: allocation failure is a
                // clean `None`, never an abort.
                buf.try_reserve_exact(len).ok()?;
                buf.resize(len, 0);
                file.read_exact(&mut buf).ok()?;
                Some(buf)
            }
        }
    }

    /// Font size in bytes.
    pub fn size_bytes(&self) -> usize {
        match &self.data {
            Data::Owned(bytes) => bytes.len(),
            Data::Lazy { len, .. } => *len,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.size_bytes() == 0
    }
}

#[cfg(test)]
mod read_range_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_font(bytes: &[u8]) -> (Font, PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "kairux-read-range-test-{}-{}.ttf",
            std::process::id(),
            n
        ));
        std::fs::write(&path, bytes).expect("write temp font");
        (
            Font::from_path(FontFamily::Roboto, path.clone(), bytes.len()),
            path,
        )
    }

    const DATA: [u8; 64] = [7u8; 64];

    #[test]
    fn lazy_range_within_file_reads_bytes() {
        let (font, path) = temp_font(&DATA);
        assert_eq!(font.read_range(2, 4).as_deref(), Some(&DATA[2..6][..]));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn lazy_range_beyond_eof_is_none_without_huge_allocation() {
        let (font, path) = temp_font(&DATA);
        // Declared lengths far beyond the 64-byte file must
        // be rejected before any allocation sized by them.
        assert_eq!(font.read_range(32, 1024), None);
        assert_eq!(font.read_range(0, 1 << 31), None);
        assert_eq!(font.read_range(0, usize::MAX), None);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn lazy_range_offset_overflow_is_none() {
        let (font, path) = temp_font(&DATA);
        assert_eq!(font.read_range(usize::MAX - 1, 16), None);
        assert_eq!(font.read_range(usize::MAX, 0), None);
        let _ = std::fs::remove_file(path);
    }

    fn sparse_oversized_file(path: &PathBuf, len: usize) {
        use std::io::{Seek, SeekFrom, Write};
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .expect("create sparse font");
        file.seek(SeekFrom::Start(len as u64 - 1))
            .expect("seek sparse end");
        file.write_all(&[1]).expect("write sparse end");
    }

    #[test]
    fn oversized_file_load_is_rejected_without_reading_it() {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "kairux-oversized-test-{}-{}.ttf",
            std::process::id(),
            n
        ));
        sparse_oversized_file(&path, MAX_FONT_BYTES + 1);
        let font = Font::from_path(FontFamily::Roboto, path.clone(), MAX_FONT_BYTES + 1);
        assert!(font.data().is_empty(), "oversized load degrades to empty");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn growth_after_registration_is_rejected_at_load() {
        let (font, path) = temp_font(&[9u8; 100]);
        // File grows past the budget after registration:
        // the load-time metadata/take bound is authoritative.
        sparse_oversized_file(&path, MAX_FONT_BYTES + 1);
        assert!(font.data().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn lazy_range_after_truncation_uses_opened_file_metadata() {
        let (font, path) = temp_font(&[9u8; 100]);
        // File shrinks after registration: the opened
        // handle's metadata is authoritative.
        std::fs::write(&path, [9u8; 10]).expect("truncate temp font");
        assert_eq!(font.read_range(0, 50), None);
        assert_eq!(font.read_range(0, 10).map(|v| v.len()), Some(10));
        let _ = std::fs::remove_file(path);
    }
}
