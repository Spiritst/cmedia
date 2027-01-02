//! Single-track Matroska muxer for raw AAC-LC access units (1024 samples each).
use std::io::{self, BufWriter, Write};
use std::path::Path;

// EBML element IDs already include their marker; sizes use the shortest VINT
// that leaves the all-ones value reserved for an unknown length.
/// Append an EBML element with its variable-length payload size.
fn element(out: &mut Vec<u8>, id: u32, value: &[u8]) {
    out.extend_from_slice(&id.to_be_bytes()[(id.leading_zeros() / 8) as usize..]);
    let len = value.len() as u64;
    let mut width = 1;
    while len >= (1u64 << (7 * width)) - 1 {
        width += 1;
    }
    let size = len | (1u64 << (7 * width));
    out.extend_from_slice(&size.to_be_bytes()[8 - width..]);
    out.extend_from_slice(value);
}

/// Wrap AAC access units in an audio-only Matroska file.
pub(crate) fn write(
    path: &Path,
    rate: u32,
    channels: usize,
    packets: &[Vec<u8>],
) -> io::Result<()> {
    let rates = [
        96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
    ];
    let index = rates
        .iter()
        .position(|&hz| hz == rate)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Unsupported AAC rate"))?;
    let asc = (2u16 << 11) | ((index as u16) << 7) | ((channels as u16) << 3);
    let mut header = Vec::new();
    element(&mut header, 0x4286, &[1]); // EBMLVersion
    element(&mut header, 0x42f7, &[1]);
    element(&mut header, 0x42f2, &[4]);
    element(&mut header, 0x42f3, &[8]);
    element(&mut header, 0x4282, b"matroska");
    element(&mut header, 0x4287, &[4]);
    element(&mut header, 0x4285, &[2]);
    let mut out = Vec::new();
    element(&mut out, 0x1a45dfa3, &header);
    out.extend_from_slice(&0x18538067u32.to_be_bytes()); // Segment, unknown size
    out.extend_from_slice(&0x01ffffffffffffffu64.to_be_bytes());

    let mut info = Vec::new();
    element(&mut info, 0x2ad7b1, &1_000_000u32.to_be_bytes()); // 1 ms ticks
    let duration = packets.len() as f64 * 1_024_000.0 / rate as f64;
    element(&mut info, 0x4489, &duration.to_be_bytes());
    element(&mut info, 0x4d80, b"Candle");
    element(&mut info, 0x5741, b"Candle");
    element(&mut out, 0x1549a966, &info);

    let mut audio = Vec::new();
    element(&mut audio, 0xb5, &(rate as f64).to_be_bytes());
    element(&mut audio, 0x9f, &[channels as u8]);
    let mut track = Vec::new();
    element(&mut track, 0xd7, &[1]); // TrackNumber
    element(&mut track, 0x73c5, &[1]); // TrackUID
    element(&mut track, 0x83, &[2]); // audio
    element(&mut track, 0x86, b"A_AAC");
    element(&mut track, 0x63a2, &asc.to_be_bytes());
    element(&mut track, 0xe1, &audio);
    let mut tracks = Vec::new();
    element(&mut tracks, 0xae, &track);
    element(&mut out, 0x1654ae6b, &tracks);
    let mut file = BufWriter::new(crate::fs::File::create(path)?);
    file.write_all(&out)?;

    // Timestamp each block from its absolute sample position to avoid drift.
    // Even at 7350 Hz, 128 units fit within a signed 16-bit millisecond delta.
    let timestamp = |i: usize| (i as u64 * 1_024_000 + rate as u64 / 2) / rate as u64;
    let mut cluster = Vec::new();
    let mut block = Vec::new();
    for (n, group) in packets.chunks(128).enumerate() {
        let base = timestamp(n * 128);
        cluster.clear();
        element(&mut cluster, 0xe7, &base.to_be_bytes());
        for (i, packet) in group.iter().enumerate() {
            block.clear();
            block.push(0x81); // track 1
            block.extend_from_slice(&((timestamp(n * 128 + i) - base) as i16).to_be_bytes());
            block.push(0x80); // keyframe, no lacing
            block.extend_from_slice(packet);
            element(&mut cluster, 0xa3, &block);
        }
        out.clear();
        element(&mut out, 0x1f43b675, &cluster);
        file.write_all(&out)?;
    }
    file.flush()
}
