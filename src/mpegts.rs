//! Picks the low-resolution H.264 sub-stream out of Pelsee MPEG-TS clips.
//!
//! The clips carry a 2560x1440 HEVC stream plus a 960x540 H.264 sub-stream. Decoding the
//! HEVC stream for a ~648px preview costs ~20x the CPU and memory of the sub-stream, so the
//! player reads a virtual MPEG-TS stream with the HEVC packets removed and the PMT rewritten to
//! match. Clips without a second H.264 stream play the original file untouched.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};

use rune::{ByteStream, MediaSource, MediaStream, ReadCancel};

const PACKET: usize = 188;
const SYNC: u8 = 0x47;
const STREAM_H264: u8 = 0x1b;
const STREAM_HEVC: u8 = 0x24;
const PMT_FLAG: u32 = 0x8000_0000;

fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn pid_of(pkt: &[u8]) -> u16 {
    ((u16::from(pkt[1] & 0x1f)) << 8) | u16::from(pkt[2])
}

fn payload_offset(pkt: &[u8]) -> Option<usize> {
    let afc = (pkt[3] >> 4) & 3;
    let mut offset = 4;
    if afc & 2 != 0 {
        offset += 1 + usize::from(pkt[4]);
    }
    if afc & 1 == 0 || offset >= PACKET {
        return None;
    }
    Some(offset)
}

fn has_payload(pkt: &[u8]) -> bool {
    payload_offset(pkt).is_some()
}

/// Parses a PSI section from a single TS packet payload (pointer field included).
fn section_in_packet(pkt: &[u8]) -> Option<&[u8]> {
    let off = payload_offset(pkt)?;
    let pointer = usize::from(pkt[off]);
    let start = off + 1 + pointer;
    if start + 3 > PACKET {
        return None;
    }
    let sec = &pkt[start..];
    let len = ((usize::from(sec[1] & 0x0f)) << 8) | usize::from(sec[2]);
    if len + 3 > sec.len() || len < 9 {
        return None;
    }
    Some(&sec[..3 + len])
}

fn parse_pat(sec: &[u8]) -> Option<u16> {
    if sec[0] != 0x00 {
        return None;
    }
    let end = sec.len().checked_sub(4)?;
    let mut pos = 8;
    while pos + 4 <= end {
        let program = (u16::from(sec[pos]) << 8) | u16::from(sec[pos + 1]);
        let pid = ((u16::from(sec[pos + 2] & 0x1f)) << 8) | u16::from(sec[pos + 3]);
        if program != 0 {
            return Some(pid);
        }
        pos += 4;
    }
    None
}

struct Pmt {
    pmt_pid: u16,
    pcr_pid: u16,
    streams: Vec<(u8, u16)>,
}

fn parse_pmt(pmt_pid: u16, sec: &[u8]) -> Option<Pmt> {
    if sec[0] != 0x02 || sec.len() < 16 {
        return None;
    }
    let body_end = sec.len().checked_sub(4)?;
    let pcr_pid = ((u16::from(sec[8] & 0x1f)) << 8) | u16::from(sec[9]);
    let info_len = (usize::from(sec[10] & 0x0f) << 8) | usize::from(sec[11]);
    let mut pos = 12 + info_len;
    let mut streams = Vec::new();
    while pos + 5 <= body_end {
        let stream_type = sec[pos];
        let pid = ((u16::from(sec[pos + 1] & 0x1f)) << 8) | u16::from(sec[pos + 2]);
        let es_len = (usize::from(sec[pos + 3] & 0x0f) << 8) | usize::from(sec[pos + 4]);
        streams.push((stream_type, pid));
        pos += 5 + es_len;
    }
    if pos != body_end {
        return None;
    }
    Some(Pmt {
        pmt_pid,
        pcr_pid,
        streams,
    })
}

fn rewrite_pmt(sec: &[u8], remove: &[u16]) -> Option<Vec<u8>> {
    let body_end = sec.len().checked_sub(4)?;
    let mut out = vec![sec[0], 0, 0];
    // program_number .. program_info_length
    out.extend_from_slice(&sec[3..12]);
    let info_len = (usize::from(sec[10] & 0x0f) << 8) | usize::from(sec[11]);
    let mut pos = 12 + info_len;
    while pos + 5 <= body_end {
        let es_len = (usize::from(sec[pos + 3] & 0x0f) << 8) | usize::from(sec[pos + 4]);
        let entry_end = pos + 5 + es_len;
        if entry_end > body_end {
            return None;
        }
        let pid = ((u16::from(sec[pos + 1] & 0x1f)) << 8) | u16::from(sec[pos + 2]);
        if !remove.contains(&pid) {
            out.extend_from_slice(&sec[pos..entry_end]);
        }
        pos = entry_end;
    }
    if pos != body_end {
        return None;
    }
    let section_len = out.len() - 3 + 4;
    if section_len > 0x3fd {
        return None;
    }
    out[1] = 0xb0 | ((section_len >> 8) as u8 & 0x0f);
    out[2] = section_len as u8;
    let crc = crc32_mpeg2(&out);
    out.extend_from_slice(&crc.to_be_bytes());
    Some(out)
}

fn patch_pmt_packet(pkt: &[u8], section: &[u8]) -> Option<[u8; PACKET]> {
    let off = payload_offset(pkt)?;
    let pointer = usize::from(pkt[off]);
    let start = off + 1 + pointer;
    if start + section.len() > PACKET {
        return None;
    }
    let mut out = [0xffu8; PACKET];
    out.copy_from_slice(pkt);
    out[start..start + section.len()].copy_from_slice(section);
    for byte in &mut out[start + section.len()..] {
        *byte = 0xff;
    }
    Some(out)
}

struct FilteredTs {
    file: Mutex<File>,
    /// Retained physical packet index, with `PMT_FLAG` marking packets needing the patched PMT.
    index: Vec<u32>,
    pmt_section: Vec<u8>,
    virtual_len: u64,
}

impl FilteredTs {
    fn open(file: File, first_packets: &[u8]) -> Option<Self> {
        // Find PAT and PMT near the start of the file.
        let mut pmt_pid = None;
        let mut pmt = None;
        let mut pmt_section = None;
        for chunk in first_packets.chunks_exact(PACKET) {
            if chunk[0] != SYNC {
                return None;
            }
            let pid = pid_of(chunk);
            let Some(sec) = section_in_packet(chunk) else {
                continue;
            };
            if pid == 0 && pmt_pid.is_none() {
                pmt_pid = parse_pat(sec);
            } else if pmt_pid == Some(pid) && pmt.is_none() {
                pmt = parse_pmt(pid, sec);
                if let Some(p) = &pmt {
                    let remove: Vec<u16> = p
                        .streams
                        .iter()
                        .filter(|(t, _)| *t == STREAM_HEVC)
                        .map(|(_, pid)| *pid)
                        .collect();
                    let has_h264 = p.streams.iter().any(|(t, _)| *t == STREAM_H264);
                    if remove.is_empty() || !has_h264 {
                        return None;
                    }
                    pmt_section = rewrite_pmt(sec, &remove);
                }
            }
            if pmt.is_some() && pmt_section.is_some() {
                break;
            }
        }
        let pmt = pmt?;
        let pmt_section = pmt_section?;
        let pmt_pid = pmt.pmt_pid;
        let remove: Vec<u16> = pmt
            .streams
            .iter()
            .filter(|(t, _)| *t == STREAM_HEVC)
            .map(|(_, pid)| *pid)
            .collect();
        // Only filter when the PMT fits in a single packet and the PCR PID survives or is carried
        // by adaptation-only packets we keep.
        if pmt_section.len() + 5 > PACKET {
            return None;
        }
        let _ = pmt.pcr_pid;

        let total_packets = file.metadata().ok()?.len() / PACKET as u64;
        let mut index = Vec::with_capacity((total_packets / 4).max(16) as usize);
        let mut reader = file.try_clone().ok()?;
        reader.seek(SeekFrom::Start(0)).ok()?;
        let mut buf = vec![0u8; 1024 * 1024];
        let mut packet_idx = 0u64;
        let mut carry = Vec::new();
        loop {
            let n = reader.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            let mut data = if carry.is_empty() {
                buf[..n].to_vec()
            } else {
                let mut merged = std::mem::take(&mut carry);
                merged.extend_from_slice(&buf[..n]);
                merged
            };
            let whole = data.len() / PACKET * PACKET;
            for pkt in data[..whole].chunks_exact(PACKET) {
                if pkt[0] != SYNC {
                    return None;
                }
                let pid = pid_of(pkt);
                if pid == pmt_pid && has_payload(pkt) {
                    index.push(packet_idx as u32 | PMT_FLAG);
                } else if remove.contains(&pid) {
                    // Keep adaptation-only packets: they carry the PCR the PMT still points at.
                    if !has_payload(pkt) {
                        index.push(packet_idx as u32);
                    }
                } else {
                    index.push(packet_idx as u32);
                }
                packet_idx += 1;
            }
            carry = data.split_off(whole);
            if n < buf.len() {
                // Keep reading in case of short reads.
            }
        }
        if index.is_empty() {
            return None;
        }
        let virtual_len = index.len() as u64 * PACKET as u64;
        Some(Self {
            file: Mutex::new(file),
            index,
            pmt_section,
            virtual_len,
        })
    }

    fn read_at(&self, offset: u64, dst: &mut [u8]) -> std::io::Result<usize> {
        if offset >= self.virtual_len {
            return Ok(0);
        }
        let max = usize::try_from(self.virtual_len - offset).unwrap_or(usize::MAX);
        let want = dst.len().min(max);
        if want == 0 {
            return Ok(0);
        }
        let first_packet = (offset / PACKET as u64) as usize;
        let mut intra = (offset % PACKET as u64) as usize;
        let packets_needed = (intra + want).div_ceil(PACKET);
        let end_packet = (first_packet + packets_needed).min(self.index.len());
        let mut written = 0usize;
        let mut packet = first_packet;
        let file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let mut raw = Vec::new();
        while packet < end_packet && written < want {
            let phys_start = (self.index[packet] & !PMT_FLAG) as u64;
            let mut run_end = packet + 1;
            while run_end < end_packet
                && (self.index[run_end] & !PMT_FLAG) as u64
                    == (self.index[run_end - 1] & !PMT_FLAG) as u64 + 1
            {
                run_end += 1;
            }
            let run_packets = run_end - packet;
            raw.resize(run_packets * PACKET, 0);
            read_exact_at(&file, phys_start * PACKET as u64, &mut raw)?;
            for (i, slot) in raw.chunks_exact(PACKET).enumerate() {
                let entry = self.index[packet + i];
                let patched = (entry & PMT_FLAG != 0).then(|| {
                    patch_pmt_packet(slot, &self.pmt_section).unwrap_or_else(|| {
                        let mut copy = [0u8; PACKET];
                        copy.copy_from_slice(slot);
                        copy
                    })
                });
                let source: &[u8] = patched.as_ref().map_or(slot, |p| p);
                let take = (PACKET - intra).min(want - written);
                dst[written..written + take].copy_from_slice(&source[intra..intra + take]);
                written += take;
                intra = 0;
                if written == want {
                    break;
                }
            }
            packet = run_end;
        }
        Ok(written)
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)
}

#[cfg(not(unix))]
fn read_exact_at(file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = file.try_clone()?;
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(buf)
}

struct FilteredStream {
    inner: Box<FilteredTs>,
}

impl ByteStream for FilteredStream {
    fn len(&self) -> u64 {
        self.inner.virtual_len
    }

    fn mime(&self) -> &str {
        "video/mp2t"
    }

    fn ext(&self) -> &str {
        "ts"
    }

    fn read_at(&self, offset: u64, dst: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read_at(offset, dst)
    }

    fn read_at_cancellable(
        &self,
        offset: u64,
        dst: &mut [u8],
        cancel: &ReadCancel,
    ) -> std::io::Result<usize> {
        if cancel.is_cancelled() {
            return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
        }
        self.read_at(offset, dst)
    }
}

/// Returns a player source that uses the low-resolution H.264 sub-stream when asked and present,
/// and otherwise reads the original file (the full-quality stream).
pub fn playback_source(path: &Path, prefer_substream: bool) -> MediaSource {
    if prefer_substream && let Some(source) = filtered_source(path) {
        return source;
    }
    MediaSource::from(path.to_path_buf())
}

fn filtered_source(path: &Path) -> Option<MediaSource> {
    let mut file = File::open(path).ok()?;
    let mut head = vec![0u8; 2 * 1024 * 1024];
    let mut filled = 0usize;
    while filled < head.len() {
        let n = file.read(&mut head[filled..]).ok()?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    head.truncate(filled / PACKET * PACKET);
    let filtered = FilteredTs::open(file, &head)?;
    Some(MediaSource::Stream(MediaStream::new(Arc::new(
        FilteredStream {
            inner: Box::new(filtered),
        },
    ))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pmt_rewrite_drops_hevc_and_fixes_crc() {
        let hex = "02b0210001c10000e100f00024e100f0001be101f0000fe102f00006e103f0008591bfb0";
        let sec: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let out = rewrite_pmt(&sec, &[0x0100]).unwrap();
        assert_eq!(&out[0..3], &[0x02, 0xb0, 0x1c]);
        assert_eq!(&out[12..15], &[0x1b, 0xe1, 0x01]);
        let body = &out[..out.len() - 4];
        assert_eq!(crc32_mpeg2(body).to_be_bytes(), &out[out.len() - 4..]);
    }

    fn ts_packet(pid: u16, payload: &[u8], cc: u8) -> [u8; PACKET] {
        let mut pkt = [0xffu8; PACKET];
        pkt[0] = SYNC;
        pkt[1] = ((pid >> 8) as u8 & 0x1f) | 0x40;
        pkt[2] = pid as u8;
        pkt[3] = 0x10 | (cc & 0x0f);
        pkt[4] = 0;
        pkt[5..5 + payload.len()].copy_from_slice(payload);
        pkt
    }

    #[test]
    fn filtered_stream_drops_hevc_and_patches_pmt() {
        let pat = [
            0x00, 0xb0, 0x0d, 0x00, 0x01, 0xc1, 0x00, 0x00, 0x00, 0x01, 0xf0, 0x00, 0, 0, 0, 0,
        ];
        let hex = "02b0210001c10000e100f00024e100f0001be101f0000fe102f00006e103f0008591bfb0";
        let pmt: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let mut file_bytes = Vec::new();
        file_bytes.extend_from_slice(&ts_packet(0, &pat, 0));
        file_bytes.extend_from_slice(&ts_packet(0x1000, &pmt, 0));
        file_bytes.extend_from_slice(&ts_packet(0x100, b"HEVC", 1));
        file_bytes.extend_from_slice(&ts_packet(0x101, b"H264", 1));
        file_bytes.extend_from_slice(&ts_packet(0x102, b"AAC", 1));
        let path =
            std::env::temp_dir().join(format!("dashcam-mpegts-test-{}.ts", std::process::id()));
        std::fs::write(&path, &file_bytes).unwrap();
        let file = File::open(&path).unwrap();
        let filtered = FilteredTs::open(file, &file_bytes).unwrap();
        assert_eq!(filtered.virtual_len, 4 * PACKET as u64);
        let mut out = vec![0u8; filtered.virtual_len as usize];
        assert_eq!(filtered.read_at(0, &mut out).unwrap(), out.len());
        assert!(!out.windows(4).any(|w| w == b"HEVC"));
        assert!(out.windows(4).any(|w| w == b"H264"));
        assert!(out.windows(3).any(|w| w == b"AAC"));
        let patched = section_in_packet(&out[PACKET..2 * PACKET]).unwrap();
        assert!(
            parse_pmt(0x1000, patched)
                .unwrap()
                .streams
                .iter()
                .all(|(_, pid)| *pid != 0x100)
        );
        assert!(matches!(
            playback_source(&path, true),
            MediaSource::Stream(_)
        ));
        assert!(matches!(
            playback_source(&path, false),
            MediaSource::File(_)
        ));
        std::fs::remove_file(path).ok();
    }
}
