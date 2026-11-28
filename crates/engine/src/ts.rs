//! Pure-Rust 188-byte MPEG-TS muxer for SRT live streaming.
//!
//! Writes PAT (PID 0x0000), PMT (PID 0x1000), H.264 Annex-B video PES (PID 0x0100,
//! stream_type 0x1B) with PCR on keyframes, and 48 kHz stereo AAC-LC ADTS PES
//! (PID 0x0101, stream_type 0x0F).
use crate::replay::SECOND;

pub const TS_PACKET_SIZE: usize = 188;
const PID_PAT: u16 = 0x0000;
const PID_PMT: u16 = 0x1000;
const PID_VIDEO: u16 = 0x0100;
const PID_AUDIO: u16 = 0x0101;

/// Standard MPEG-2 PSI CRC-32 (polynomial 0x04C11DB7, MSB-first, init 0xFFFFFFFF, no final XOR).
pub fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= (byte as u32) << 24;
        for _ in 0..8 {
            if crc & 0x8000_0000 != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Converts a 100-nanosecond engine timestamp into a 33-bit 90 kHz MPEG-TS PTS.
pub fn pts_90khz(ticks_100ns: i64) -> u64 {
    ((ticks_100ns.max(0) as u128 * 90_000) / SECOND as u128) as u64 & 0x1_FFFF_FFFF
}

/// Prepends a 7-byte ADTS header for AAC-LC, 48 kHz (freq_idx = 3), stereo (channels = 2).
pub fn wrap_adts_48k_stereo(raw_aac: &[u8]) -> Vec<u8> {
    let frame_len = raw_aac.len() + 7;
    let mut out = Vec::with_capacity(frame_len);
    let profile = 1u8; // AAC-LC (object_type 2 -> profile = 1)
    let freq_idx = 3u8; // 48000 Hz
    let ch = 2u8; // stereo
    out.push(0xFF);
    out.push(0xF1); // MPEG-4, layer 0, no CRC
    out.push((profile << 6) | (freq_idx << 2) | (ch >> 2));
    out.push(((ch & 3) << 6) | ((frame_len >> 11) as u8 & 0x03));
    out.push(((frame_len >> 3) & 0xFF) as u8);
    out.push((((frame_len & 0x07) as u8) << 5) | 0x1F);
    out.push(0xFC);
    out.extend_from_slice(raw_aac);
    out
}

/// Stateful MPEG-TS packetizer maintaining continuity counters per PID.
#[derive(Default)]
pub struct TsMuxer {
    cc_pat: u8,
    cc_pmt: u8,
    cc_video: u8,
    cc_audio: u8,
}

impl TsMuxer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Emits PAT and PMT packets (376 bytes total).
    pub fn write_pat_pmt(&mut self, out: &mut Vec<u8>) {
        // PAT: program 1 -> PMT PID 0x1000
        let mut pat_sec = vec![
            0x00, // table_id = PAT
            0xB0, 0x0D, // section_syntax_indicator=1, length=13
            0x00, 0x01, // transport_stream_id = 1
            0xC1, // version 0, current_next=1
            0x00, 0x00, // section 0 of 0
            0x00, 0x01, // program_number = 1
            0xE0 | ((PID_PMT >> 8) as u8),
            (PID_PMT & 0xFF) as u8,
        ];
        pat_sec.extend_from_slice(&crc32_mpeg2(&pat_sec).to_be_bytes());
        self.write_psi_packet(PID_PAT, &pat_sec, true, out);

        // PMT: PCR_PID = PID_VIDEO, H.264 (0x1B) on PID_VIDEO, AAC ADTS (0x0F) on PID_AUDIO
        let mut pmt_sec = vec![
            0x02, // table_id = PMT
            0xB0, 0x17, // section_length = 23
            0x00, 0x01, // program_number = 1
            0xC1, // version 0, current_next=1
            0x00, 0x00,
            0xE0 | ((PID_VIDEO >> 8) as u8),
            (PID_VIDEO & 0xFF) as u8, // PCR_PID
            0xF0, 0x00, // program_info_length = 0
            // Stream 1: H.264
            0x1B,
            0xE0 | ((PID_VIDEO >> 8) as u8),
            (PID_VIDEO & 0xFF) as u8,
            0xF0, 0x00,
            // Stream 2: AAC ADTS
            0x0F,
            0xE0 | ((PID_AUDIO >> 8) as u8),
            (PID_AUDIO & 0xFF) as u8,
            0xF0, 0x00,
        ];
        pmt_sec.extend_from_slice(&crc32_mpeg2(&pmt_sec).to_be_bytes());
        self.write_psi_packet(PID_PMT, &pmt_sec, false, out);
    }

    fn write_psi_packet(&mut self, pid: u16, section: &[u8], is_pat: bool, out: &mut Vec<u8>) {
        let cc = if is_pat { &mut self.cc_pat } else { &mut self.cc_pmt };
        let mut pkt = [0xFFu8; TS_PACKET_SIZE];
        pkt[0] = 0x47;
        pkt[1] = 0x40 | ((pid >> 8) as u8 & 0x1F); // PUSI = 1
        pkt[2] = (pid & 0xFF) as u8;
        pkt[3] = 0x10 | (*cc & 0x0F); // payload only
        *cc = (*cc + 1) & 0x0F;
        pkt[4] = 0x00; // pointer_field = 0
        let copy = section.len().min(TS_PACKET_SIZE - 5);
        pkt[5..5 + copy].copy_from_slice(&section[..copy]);
        out.extend_from_slice(&pkt);
    }

    /// Muxes one H.264 Annex-B video access unit into MPEG-TS packets.
    /// On keyframes, emits PAT/PMT, PCR, and prepends `sps_pps_header` if not already present.
    pub fn mux_video(&mut self, key: bool, pts_90k: u64, sps_pps_header: &[u8], annex_b: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(((annex_b.len() + sps_pps_header.len() + 64) / 184 + 4) * TS_PACKET_SIZE);
        if key {
            self.write_pat_pmt(&mut out);
        }
        // Build access unit payload: AUD + optional SPS/PPS + video slice data.
        let mut payload = Vec::with_capacity(6 + sps_pps_header.len() + annex_b.len());
        payload.extend_from_slice(&[0, 0, 0, 1, 0x09, 0xF0]); // H.264 Access Unit Delimiter
        if key && !sps_pps_header.is_empty() {
            payload.extend_from_slice(sps_pps_header);
        }
        payload.extend_from_slice(annex_b);

        let pes = build_pes(0xE0, pts_90k, &payload, false);
        self.packetize_pes(PID_VIDEO, true, key, Some(pts_90k), &pes, &mut out);
        out
    }

    /// Muxes one raw AAC-LC 48 kHz stereo frame into MPEG-TS packets with ADTS framing.
    pub fn mux_audio(&mut self, pts_90k: u64, raw_aac: &[u8]) -> Vec<u8> {
        let adts = wrap_adts_48k_stereo(raw_aac);
        let pes = build_pes(0xC0, pts_90k, &adts, true);
        let mut out = Vec::with_capacity((pes.len() / 184 + 2) * TS_PACKET_SIZE);
        self.packetize_pes(PID_AUDIO, false, false, None, &pes, &mut out);
        out
    }

    fn packetize_pes(&mut self, pid: u16, is_video: bool, random_access: bool, pcr: Option<u64>, pes: &[u8], out: &mut Vec<u8>) {
        let cc = if is_video { &mut self.cc_video } else { &mut self.cc_audio };
        let mut offset = 0usize;
        let mut first = true;
        while offset < pes.len() {
            let mut pkt = [0xFFu8; TS_PACKET_SIZE];
            pkt[0] = 0x47;
            pkt[1] = (if first { 0x40 } else { 0x00 }) | ((pid >> 8) as u8 & 0x1F);
            pkt[2] = (pid & 0xFF) as u8;

            let remaining = pes.len() - offset;
            let need_pcr = first && pcr.is_some();
            let min_af = if need_pcr { 8 } else if first && random_access { 2 } else { 0 };
            let max_payload = TS_PACKET_SIZE - 4 - min_af;

            if remaining < max_payload || min_af > 0 {
                // Use adaptation field + payload.
                let payload_len = remaining.min(max_payload);
                let af_total = TS_PACKET_SIZE - 4 - payload_len;
                let af_len = (af_total - 1) as u8;
                pkt[3] = 0x30 | (*cc & 0x0F); // adaptation + payload
                pkt[4] = af_len;
                if af_len > 0 {
                    let mut flags = 0u8;
                    if first && random_access {
                        flags |= 0x40; // random_access_indicator
                    }
                    if need_pcr {
                        flags |= 0x10; // PCR_flag
                    }
                    pkt[5] = flags;
                    if let Some(pcr_base) = pcr.filter(|_| need_pcr) {
                        pkt[6] = ((pcr_base >> 25) & 0xFF) as u8;
                        pkt[7] = ((pcr_base >> 17) & 0xFF) as u8;
                        pkt[8] = ((pcr_base >> 9) & 0xFF) as u8;
                        pkt[9] = ((pcr_base >> 1) & 0xFF) as u8;
                        pkt[10] = (((pcr_base & 1) as u8) << 7) | 0x7E;
                        pkt[11] = 0x00;
                    }
                }
                let start = 4 + af_total;
                pkt[start..start + payload_len].copy_from_slice(&pes[offset..offset + payload_len]);
                offset += payload_len;
            } else {
                pkt[3] = 0x10 | (*cc & 0x0F); // payload only
                pkt[4..TS_PACKET_SIZE].copy_from_slice(&pes[offset..offset + 184]);
                offset += 184;
            }
            *cc = (*cc + 1) & 0x0F;
            first = false;
            out.extend_from_slice(&pkt);
        }
    }
}

fn build_pes(stream_id: u8, pts_90k: u64, payload: &[u8], bounded_len: bool) -> Vec<u8> {
    let header_ext_len = 8; // 3 bytes PES flags + 5 bytes PTS
    let pes_len = if bounded_len && payload.len() + header_ext_len <= 0xFFFF {
        (payload.len() + header_ext_len) as u16
    } else {
        0 // unbounded (valid for video in MPEG-TS)
    };
    let mut out = Vec::with_capacity(9 + 5 + payload.len());
    out.extend_from_slice(&[0x00, 0x00, 0x01, stream_id]);
    out.extend_from_slice(&pes_len.to_be_bytes());
    out.push(0x80); // '10' marker
    out.push(0x80); // PTS_DTS_flags = '10' (PTS only)
    out.push(0x05); // PES_header_data_length = 5
    // 5-byte PTS encoding (prefix '0010')
    out.push(0x21 | (((pts_90k >> 29) as u8) & 0x0E));
    out.push(((pts_90k >> 22) & 0xFF) as u8);
    out.push(0x01 | (((pts_90k >> 14) as u8) & 0xFE));
    out.push(((pts_90k >> 7) & 0xFF) as u8);
    out.push(0x01 | (((pts_90k << 1) as u8) & 0xFE));
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_muxer_produces_valid_188_byte_packets_with_pat_pmt_crc_and_adts() {
        let mut mux = TsMuxer::new();
        let sps_pps = [0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0, 0, 0, 1, 0x68, 0xEE, 0x3C, 0x80];
        let idr = vec![0x65u8; 500];
        let v_ts = mux.mux_video(true, pts_90khz(SECOND), &sps_pps, &idr);
        assert_eq!(v_ts.len() % TS_PACKET_SIZE, 0);
        assert!(v_ts.len() >= 5 * TS_PACKET_SIZE);
        for pkt in v_ts.chunks_exact(TS_PACKET_SIZE) {
            assert_eq!(pkt[0], 0x47, "every TS packet starts with 0x47 sync byte");
        }
        // First packet is PAT (PID 0), second is PMT (PID 0x1000).
        let pid0 = (((v_ts[1] & 0x1F) as u16) << 8) | v_ts[2] as u16;
        let pid1 = (((v_ts[TS_PACKET_SIZE + 1] & 0x1F) as u16) << 8) | v_ts[TS_PACKET_SIZE + 2] as u16;
        assert_eq!(pid0, PID_PAT);
        assert_eq!(pid1, PID_PMT);
        // Verify PAT CRC-32 checks to zero over section + CRC.
        assert_eq!(crc32_mpeg2(&v_ts[5..5 + 16]), 0);
        // Third packet is Video with PCR flag set.
        let v0 = &v_ts[2 * TS_PACKET_SIZE..3 * TS_PACKET_SIZE];
        let v_pid = (((v0[1] & 0x1F) as u16) << 8) | v0[2] as u16;
        assert_eq!(v_pid, PID_VIDEO);
        assert_ne!(v0[5] & 0x10, 0, "video keyframe carries PCR");

        // Audio ADTS framing + TS packetization.
        let adts = wrap_adts_48k_stereo(&[0x21, 0x10, 0x04, 0x60]);
        assert_eq!(&adts[..2], &[0xFF, 0xF1]);
        assert_eq!(adts.len(), 11);
        let a_ts = mux.mux_audio(pts_90khz(SECOND), &[0x21, 0x10, 0x04, 0x60]);
        assert_eq!(a_ts.len(), TS_PACKET_SIZE);
        assert_eq!(a_ts[0], 0x47);
    }
}
