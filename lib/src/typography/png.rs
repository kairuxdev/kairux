//! PNG decoder for the bitmaps embedded in color fonts:
//! every color type and bit depth, without interlacing.
//!
//! Checksums are not verified. A damaged stream gives an error
//! or wrong pixels, and the output size is bounded up front.

/// Straight RGBA pixels, eight bits per channel.
#[derive(Debug)]
pub(super) struct Image {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) rgba: Vec<u8>,
}

/// Largest side. Glyph bitmaps are at most 255 pixels.
const MAX_SIDE: usize = 1024;

const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Decodes a PNG file; `None` when it is damaged or unsupported.
pub(super) fn decode(data: &[u8]) -> Option<Image> {
    let mut rest = data.strip_prefix(SIGNATURE)?;
    let mut header = None;
    let mut palette: &[u8] = &[];
    let mut transparency: &[u8] = &[];
    let mut compressed = Vec::new();
    while rest.len() >= 8 {
        let length = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let kind = &rest[4..8];
        let body = rest.get(8..length.checked_add(8)?)?;
        match kind {
            b"IHDR" => header = Some(Header::parse(body)?),
            b"PLTE" => palette = body,
            b"tRNS" => transparency = body,
            b"IDAT" => compressed.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        // The body is followed by a checksum.
        rest = rest.get(length + 12..).unwrap_or_default();
    }
    let header = header?;
    let row = (header.width * header.channels() * header.depth).div_ceil(8);
    let raw = inflate(compressed.get(2..)?, (row + 1) * header.height)?;
    let samples = unfilter(raw, row, header.pixel_bytes())?;
    header.expand(&samples, row, palette, transparency)
}

struct Header {
    width: usize,
    height: usize,
    depth: usize,
    color: u8,
}

impl Header {
    fn parse(body: &[u8]) -> Option<Self> {
        let body: &[u8; 13] = body.try_into().ok()?;
        let side = |at: usize| {
            let side = u32::from_be_bytes(body[at..at + 4].try_into().ok()?) as usize;
            (1..=MAX_SIDE).contains(&side).then_some(side)
        };
        let (depth, color) = (body[8], body[9]);
        let valid = match color {
            0 => matches!(depth, 1 | 2 | 4 | 8 | 16),
            3 => matches!(depth, 1 | 2 | 4 | 8),
            2 | 4 | 6 => matches!(depth, 8 | 16),
            _ => false,
        };
        // Compression, filter and interlace methods.
        if !valid || body[10..] != [0, 0, 0] {
            return None;
        }
        Some(Self {
            width: side(0)?,
            height: side(4)?,
            depth: usize::from(depth),
            color,
        })
    }

    fn channels(&self) -> usize {
        match self.color {
            2 => 3,
            4 => 2,
            6 => 4,
            _ => 1,
        }
    }

    fn pixel_bytes(&self) -> usize {
        (self.channels() * self.depth).div_ceil(8)
    }

    fn expand(
        &self,
        samples: &[u8],
        row: usize,
        palette: &[u8],
        transparency: &[u8],
    ) -> Option<Image> {
        let channels = self.channels();
        // The transparent color of images without alpha is given
        // at the bit depth of the file.
        let key = |channel: usize| {
            let at = channel * 2;
            transparency
                .get(at..at + 2)
                .map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]))
        };
        let mut rgba = Vec::with_capacity(self.width * self.height * 4);
        for line in samples.chunks_exact(row) {
            for x in 0..self.width {
                let sample = |channel: usize| -> u16 {
                    let index = x * channels + channel;
                    match self.depth {
                        16 => u16::from_be_bytes([line[index * 2], line[index * 2 + 1]]),
                        8 => u16::from(line[index]),
                        depth => {
                            let bit = index * depth;
                            let shift = 8 - depth - bit % 8;
                            u16::from(line[bit / 8] >> shift) & ((1 << depth) - 1)
                        }
                    }
                };
                let byte = |value: u16| match self.depth {
                    16 => (value >> 8) as u8,
                    depth => (u32::from(value) * 255 / ((1 << depth) - 1)) as u8,
                };
                rgba.extend_from_slice(&match self.color {
                    3 => {
                        let index = usize::from(sample(0));
                        let color = palette.get(index * 3..index * 3 + 3)?;
                        let alpha = transparency.get(index).copied().unwrap_or(255);
                        [color[0], color[1], color[2], alpha]
                    }
                    0 | 4 => {
                        let value = sample(0);
                        let gray = byte(value);
                        let alpha = match self.color {
                            4 => byte(sample(1)),
                            _ if key(0) == Some(value) => 0,
                            _ => 255,
                        };
                        [gray, gray, gray, alpha]
                    }
                    _ => {
                        let color = [sample(0), sample(1), sample(2)];
                        let alpha = match self.color {
                            6 => byte(sample(3)),
                            _ if (0..3).all(|index| key(index) == Some(color[index])) => 0,
                            _ => 255,
                        };
                        let [red, green, blue] = color.map(byte);
                        [red, green, blue, alpha]
                    }
                });
            }
        }
        Some(Image {
            width: self.width,
            height: self.height,
            rgba,
        })
    }
}

/// Undoes the row filters and removes their type bytes.
fn unfilter(mut raw: Vec<u8>, row: usize, pixel: usize) -> Option<Vec<u8>> {
    let mut done = 0;
    for start in (0..raw.len()).step_by(row + 1) {
        let filter = raw[start];
        for index in 0..row {
            let value = raw[start + 1 + index];
            let left = if index >= pixel {
                raw[done + index - pixel]
            } else {
                0
            };
            let up = if done >= row {
                raw[done + index - row]
            } else {
                0
            };
            let corner = if index >= pixel && done >= row {
                raw[done + index - row - pixel]
            } else {
                0
            };
            let predicted = match filter {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return None,
            };
            raw[done + index] = value.wrapping_add(predicted);
        }
        done += row;
    }
    raw.truncate(done);
    Some(raw)
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(up), i16::from(corner));
    let estimate = a + b - c;
    let (da, db, dc) = (
        (estimate - a).abs(),
        (estimate - b).abs(),
        (estimate - c).abs(),
    );
    if da <= db && da <= dc {
        left
    } else if db <= dc {
        up
    } else {
        corner
    }
}

const MAX_CODE_BITS: usize = 15;

/// Canonical Huffman code.
struct Huffman {
    /// Codes of each length.
    counts: [u16; MAX_CODE_BITS + 1],
    /// Symbols in code order.
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; MAX_CODE_BITS + 1];
        for &length in lengths {
            counts[usize::from(length)] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; MAX_CODE_BITS + 2];
        let mut free = 1i32;
        for bits in 1..=MAX_CODE_BITS {
            free = free * 2 - i32::from(counts[bits]);
            if free < 0 {
                return None;
            }
            offsets[bits + 1] = offsets[bits] + counts[bits];
        }
        let mut symbols = vec![0; lengths.len()];
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                let slot = &mut offsets[usize::from(length)];
                symbols[usize::from(*slot)] = symbol as u16;
                *slot += 1;
            }
        }
        Some(Self { counts, symbols })
    }
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    buffer: u32,
    available: u32,
}

impl Bits<'_> {
    fn take(&mut self, count: u32) -> Option<usize> {
        while self.available < count {
            self.buffer |= u32::from(*self.data.get(self.at)?) << self.available;
            self.at += 1;
            self.available += 8;
        }
        let value = self.buffer & ((1 << count) - 1);
        self.buffer >>= count;
        self.available -= count;
        Some(value as usize)
    }

    fn symbol(&mut self, code: &Huffman) -> Option<usize> {
        let (mut value, mut first, mut index) = (0i32, 0i32, 0i32);
        for &count in &code.counts[1..] {
            value |= self.take(1)? as i32;
            let count = i32::from(count);
            if value - first < count {
                return code
                    .symbols
                    .get((index + value - first) as usize)
                    .map(|&symbol| usize::from(symbol));
            }
            index += count;
            first = (first + count) << 1;
            value <<= 1;
        }
        None
    }
}

/// Decompresses a raw DEFLATE stream of exactly `size` bytes.
fn inflate(data: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut bits = Bits {
        data,
        at: 0,
        buffer: 0,
        available: 0,
    };
    let mut out = Vec::with_capacity(size);
    loop {
        let last = bits.take(1)? == 1;
        match bits.take(2)? {
            0 => {
                // Stored bytes start at the next byte boundary.
                // At most seven bits are buffered here.
                bits.buffer = 0;
                bits.available = 0;
                let length = bits.take(16)?;
                if bits.take(16)? != !length & 0xFFFF || out.len() + length > size {
                    return None;
                }
                out.extend_from_slice(data.get(bits.at..bits.at + length)?);
                bits.at += length;
            }
            1 => {
                let mut lengths = [8u8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                let literals = Huffman::new(&lengths)?;
                let distances = Huffman::new(&[5; 30])?;
                block(&mut bits, &literals, &distances, &mut out, size)?;
            }
            2 => {
                let (literals, distances) = dynamic_codes(&mut bits)?;
                block(&mut bits, &literals, &distances, &mut out, size)?;
            }
            _ => return None,
        }
        if last {
            return (out.len() == size).then_some(out);
        }
    }
}

fn dynamic_codes(bits: &mut Bits<'_>) -> Option<(Huffman, Huffman)> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let literals = bits.take(5)? + 257;
    let distances = bits.take(5)? + 1;
    let count = bits.take(4)? + 4;
    let mut lengths = [0u8; 19];
    for &slot in &ORDER[..count] {
        lengths[slot] = bits.take(3)? as u8;
    }
    let code = Huffman::new(&lengths)?;
    let total = literals + distances;
    let mut lengths = Vec::with_capacity(total);
    while lengths.len() < total {
        let (value, repeat) = match bits.symbol(&code)? {
            16 => (*lengths.last()?, bits.take(2)? + 3),
            17 => (0, bits.take(3)? + 3),
            18 => (0, bits.take(7)? + 11),
            length => (length as u8, 1),
        };
        if lengths.len() + repeat > total {
            return None;
        }
        lengths.resize(lengths.len() + repeat, value);
    }
    Some((
        Huffman::new(&lengths[..literals])?,
        Huffman::new(&lengths[literals..])?,
    ))
}

fn block(
    bits: &mut Bits<'_>,
    literals: &Huffman,
    distances: &Huffman,
    out: &mut Vec<u8>,
    size: usize,
) -> Option<()> {
    const LENGTHS: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const DISTANCES: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    loop {
        match bits.symbol(literals)? {
            256 => return Some(()),
            literal @ 0..256 => {
                if out.len() == size {
                    return None;
                }
                out.push(literal as u8);
            }
            symbol => {
                let index = symbol - 257;
                let extra = match index {
                    0..8 | 28 => 0,
                    _ => index as u32 / 4 - 1,
                };
                let length = usize::from(*LENGTHS.get(index)?) + bits.take(extra)?;
                let index = bits.symbol(distances)?;
                let extra = (index as u32 / 2).saturating_sub(1);
                let distance = usize::from(*DISTANCES.get(index)?) + bits.take(extra)?;
                if out.len() + length > size {
                    return None;
                }
                let start = out.len().checked_sub(distance)?;
                for at in start..start + length {
                    out.push(out[at]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PNG with one stored block, and checksums left at zero.
    fn png(width: u8, height: u8, depth: u8, color: u8, chunks: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut file = SIGNATURE.to_vec();
        let header = [0, 0, 0, width, 0, 0, 0, height, depth, color, 0, 0, 0];
        for (kind, body) in [(&b"IHDR"[..], &header[..])].iter().chain(chunks) {
            file.extend((body.len() as u32).to_be_bytes());
            file.extend(*kind);
            file.extend(*body);
            file.extend([0; 4]);
        }
        file
    }

    fn stored(raw: &[u8]) -> Vec<u8> {
        let length = raw.len() as u16;
        let mut data = vec![0x78, 0x01, 0x01];
        data.extend(length.to_le_bytes());
        data.extend((!length).to_le_bytes());
        data.extend(raw);
        data
    }

    #[test]
    fn filters_and_truecolor() {
        let rows = [
            [1, 10, 20, 30, 255, 1, 2, 3, 0], // Sub
            [2, 1, 1, 1, 0, 1, 1, 1, 0],      // Up
            [3, 1, 1, 1, 0, 0, 0, 0, 0],      // Average
            [4, 1, 1, 1, 0, 0, 0, 0, 0],      // Paeth
        ];
        let image = decode(&png(2, 4, 8, 6, &[(b"IDAT", &stored(&rows.concat()))])).unwrap();
        assert_eq!((image.width, image.height), (2, 4));
        let pixels: Vec<&[u8]> = image.rgba.chunks(4).collect();
        assert_eq!(pixels[..2], [&[10, 20, 30, 255], &[11, 22, 33, 255]]);
        assert_eq!(pixels[2..4], [&[11, 21, 31, 255], &[12, 23, 34, 255]]);
        assert_eq!(pixels[4..6], [&[6, 11, 16, 127], &[9, 17, 25, 191]]);
        assert_eq!(pixels[6..], [&[7, 12, 17, 127], &[9, 17, 25, 191]]);
    }

    #[test]
    fn packed_palette_with_transparency() {
        let palette = [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];
        // Indexes 0, 1, 2, 3 and 1.
        let image = decode(&png(
            5,
            1,
            2,
            3,
            &[
                (b"PLTE", &palette),
                (b"tRNS", &[0, 128]),
                (b"IDAT", &stored(&[0, 0b0001_1011, 0b0100_0000])),
            ],
        ))
        .unwrap();
        let expected = [
            [0, 0, 0, 0],
            [255, 0, 0, 128],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 0, 0, 128],
        ];
        assert_eq!(image.rgba, expected.concat());
    }

    #[test]
    fn compressed_blocks() {
        // zlib's fixed code: twelve times "ab".
        let fixed = [0x4B, 0x4C, 0x4A, 0xC4, 0x0A, 0x01];
        assert_eq!(inflate(&fixed, 24).unwrap(), b"ab".repeat(12));
        // The size must match, and the stream must be complete.
        assert!(inflate(&fixed, 23).is_none());
        assert!(inflate(&fixed, 25).is_none());
        assert!(inflate(&fixed[..4], 24).is_none());
    }

    #[test]
    fn unsupported_or_damaged_files_are_rejected() {
        let data = stored(&[0, 1, 2, 3, 4]);
        let chunks = [(&b"IDAT"[..], &data[..])];
        assert!(decode(&png(1, 1, 8, 6, &chunks)).is_some());
        assert!(decode(&png(0, 1, 8, 6, &chunks)).is_none());
        assert!(decode(&png(1, 1, 3, 6, &chunks)).is_none());
        assert!(decode(&png(1, 1, 8, 5, &chunks)).is_none());
        assert!(decode(&png(1, 1, 8, 6, &[])).is_none());
        // A palette index without a color.
        assert!(decode(&png(4, 1, 8, 3, &chunks)).is_none());
        let mut interlaced = png(1, 1, 8, 6, &chunks);
        interlaced[28] = 1;
        assert!(decode(&interlaced).is_none());
    }
}
