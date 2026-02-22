use std::fmt;

use anyhow::{bail, ensure, Result};

/// USB BOS capability type for Billboard.
pub const CAP_TYPE_BILLBOARD: u8 = 0x0D;

/// USB BOS capability type for Billboard Alternate Mode.
pub const CAP_TYPE_BILLBOARD_AUM: u8 = 0x0F;

/// Minimum length of a Billboard Capability Descriptor (no AUM entries).
const BILLBOARD_CAP_MIN_LEN: usize = 44;

/// Length of an AUM Capability Descriptor.
const AUM_CAP_LEN: usize = 8;

/// Known SVIDs and their human-readable names.
pub fn svid_name(svid: u16) -> Option<&'static str> {
    match svid {
        0xFF01 => Some("DisplayPort"),
        0xFF02 => Some("Apple VDM"),
        0x8087 => Some("Intel"),
        0xFF00 => Some("USB4"),
        0x04B4 => Some("Cypress"),
        0x1057 => Some("NXP"),
        0x8086 => Some("Intel (legacy)"),
        _ => None,
    }
}

/// Format an SVID as hex with optional name.
pub fn format_svid(svid: u16) -> String {
    match svid_name(svid) {
        Some(name) => format!("0x{svid:04X} ({name})"),
        None => format!("0x{svid:04X}"),
    }
}

/// 2-bit configuration state per alternate mode from bmConfigured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigState {
    /// 00b — Unspecified error.
    UnspecifiedError,
    /// 01b — Alternate mode configuration not attempted or has been exited.
    NotAttempted,
    /// 10b — Alternate mode configuration attempted but unsuccessful.
    AttemptedUnsuccessful,
    /// 11b — Alternate mode configuration successful.
    Successful,
}

impl ConfigState {
    fn from_bits(val: u8) -> Self {
        match val & 0x03 {
            0b00 => Self::UnspecifiedError,
            0b01 => Self::NotAttempted,
            0b10 => Self::AttemptedUnsuccessful,
            0b11 => Self::Successful,
            _ => unreachable!(),
        }
    }
}

impl fmt::Display for ConfigState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnspecifiedError => write!(f, "unspecified error"),
            Self::NotAttempted => write!(f, "not attempted"),
            Self::AttemptedUnsuccessful => write!(f, "attempted, unsuccessful"),
            Self::Successful => write!(f, "successful"),
        }
    }
}

/// VCONN power requirements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VconnPower {
    /// Adapter does not require VCONN.
    NotRequired,
    /// VCONN power in milliwatts.
    Required(u32),
}

impl VconnPower {
    fn from_raw(raw: u16) -> Result<Self> {
        if raw & 0x8000 != 0 {
            return Ok(Self::NotRequired);
        }
        let level = raw & 0x07;
        let mw = match level {
            0b000 => 1000,
            0b001 => 1500,
            0b010 => 2000,
            0b011 => 3000,
            0b100 => 4000,
            0b101 => 5000,
            0b110 => 6000,
            _ => bail!("reserved VCONN power level: {level:#05b}"),
        };
        Ok(Self::Required(mw))
    }
}

impl fmt::Display for VconnPower {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRequired => write!(f, "not required"),
            Self::Required(mw) => write!(f, "{}W", mw / 1000),
        }
    }
}

/// Additional failure information (valid when bcdVersion >= 0x0110).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailureInfo {
    pub lack_of_power: bool,
    pub no_pd_communication: bool,
}

impl FailureInfo {
    fn from_byte(val: u8) -> Self {
        Self {
            lack_of_power: val & 0x01 != 0,
            no_pd_communication: val & 0x02 != 0,
        }
    }

    /// Whether the failure info is meaningful (bcdVersion >= 0x0110).
    pub fn is_meaningful(&self, bcd_version: u16) -> bool {
        bcd_version >= 0x0110
    }
}

/// A single alternate mode entry from the Billboard Capability Descriptor.
#[derive(Debug, Clone)]
pub struct AltModeEntry {
    pub svid: u16,
    pub alternate_mode: u8,
    pub mode_string_index: u8,
}

/// Parsed Billboard Capability Descriptor (BOS capability type 0x0D).
#[derive(Debug, Clone)]
pub struct BillboardCapability {
    pub additional_info_url_index: u8,
    pub num_alt_modes: u8,
    pub preferred_mode: Option<u8>,
    pub vconn_power: VconnPower,
    pub bcd_version: u16,
    pub additional_failure_info: FailureInfo,
    pub configured_states: Vec<ConfigState>,
    pub alt_modes: Vec<AltModeEntry>,
}

impl BillboardCapability {
    /// Whether the failure info fields are meaningful for this spec version.
    pub fn failure_info_meaningful(&self) -> bool {
        self.additional_failure_info.is_meaningful(self.bcd_version)
    }

    /// Get the preferred mode's SVID name, if a preferred mode is set.
    pub fn preferred_mode_name(&self) -> Option<String> {
        let idx = self.preferred_mode? as usize;
        let entry = self.alt_modes.get(idx)?;
        Some(format_svid(entry.svid))
    }

    /// Get the configuration state for the preferred mode, if set.
    pub fn preferred_mode_state(&self) -> Option<ConfigState> {
        let idx = self.preferred_mode? as usize;
        self.configured_states.get(idx).copied()
    }
}

/// Parsed AUM Capability Descriptor (BOS capability type 0x0F).
#[derive(Debug, Clone)]
pub struct AltModeCapability {
    pub index: u8,
    pub vdo: u32,
}

/// A raw BOS capability entry: (type, offset, length).
#[derive(Debug, Clone, Copy)]
pub struct BosCapEntry {
    pub cap_type: u8,
    pub offset: usize,
    pub length: usize,
}

/// All parsed Billboard data from a BOS descriptor.
#[derive(Debug, Clone)]
pub struct BillboardData {
    pub capability: BillboardCapability,
    pub aum_capabilities: Vec<AltModeCapability>,
}

/// Walk a BOS descriptor and return a list of capability entries.
pub fn parse_bos_capabilities(bos: &[u8]) -> Vec<BosCapEntry> {
    let mut caps = Vec::new();
    if bos.len() < 5 {
        return caps;
    }
    let mut offset = 5;
    while offset + 2 < bos.len() {
        let blen = bos[offset] as usize;
        if blen < 3 {
            break;
        }
        if offset + blen > bos.len() {
            break;
        }
        let cap_type = bos[offset + 2];
        caps.push(BosCapEntry {
            cap_type,
            offset,
            length: blen,
        });
        offset += blen;
    }
    caps
}

/// Decode a Billboard Capability Descriptor from raw BOS bytes.
pub fn decode_billboard_cap(
    bos: &[u8],
    offset: usize,
    length: usize,
) -> Result<BillboardCapability> {
    ensure!(
        length >= BILLBOARD_CAP_MIN_LEN,
        "Billboard capability too short ({length} < {BILLBOARD_CAP_MIN_LEN})"
    );
    ensure!(
        offset + length <= bos.len(),
        "Billboard capability extends beyond BOS descriptor"
    );

    let additional_info_url_index = bos[offset + 3];
    let num_alt_modes = bos[offset + 4];
    let preferred_raw = bos[offset + 5];
    let preferred_mode = if preferred_raw == 0xFF {
        None
    } else {
        Some(preferred_raw)
    };

    let vconn_raw = u16::from_le_bytes([bos[offset + 6], bos[offset + 7]]);
    let vconn_power = VconnPower::from_raw(vconn_raw)?;

    // bmConfigured: 32 bytes at offset+8, 2 bits per AUM
    let bm_bytes = &bos[offset + 8..offset + 40];
    let mut configured_states = Vec::with_capacity(num_alt_modes as usize);
    for i in 0..num_alt_modes as usize {
        let byte_idx = i / 4;
        let bit_off = (i % 4) * 2;
        let val = (bm_bytes[byte_idx] >> bit_off) & 0x03;
        configured_states.push(ConfigState::from_bits(val));
    }

    let bcd_version = u16::from_le_bytes([bos[offset + 40], bos[offset + 41]]);
    let additional_failure_info = FailureInfo::from_byte(bos[offset + 42]);

    // Per-AUM entries: 4 bytes each starting at offset+44
    let expected_len = BILLBOARD_CAP_MIN_LEN + 4 * num_alt_modes as usize;
    ensure!(
        length >= expected_len,
        "Billboard capability length {length} < expected {expected_len} for {num_alt_modes} AUMs"
    );

    let mut alt_modes = Vec::with_capacity(num_alt_modes as usize);
    for i in 0..num_alt_modes as usize {
        let base = offset + 44 + i * 4;
        ensure!(
            base + 4 <= bos.len(),
            "AUM entry {i} extends beyond BOS descriptor"
        );
        let svid = u16::from_le_bytes([bos[base], bos[base + 1]]);
        let alternate_mode = bos[base + 2];
        let mode_string_index = bos[base + 3];
        alt_modes.push(AltModeEntry {
            svid,
            alternate_mode,
            mode_string_index,
        });
    }

    Ok(BillboardCapability {
        additional_info_url_index,
        num_alt_modes,
        preferred_mode,
        vconn_power,
        bcd_version,
        additional_failure_info,
        configured_states,
        alt_modes,
    })
}

/// Decode an AUM Capability Descriptor from raw BOS bytes.
pub fn decode_aum_cap(bos: &[u8], offset: usize, length: usize) -> Result<AltModeCapability> {
    ensure!(
        length >= AUM_CAP_LEN,
        "AUM capability too short ({length} < {AUM_CAP_LEN})"
    );
    ensure!(
        offset + length <= bos.len(),
        "AUM capability extends beyond BOS descriptor"
    );
    let index = bos[offset + 3];
    let vdo = u32::from_le_bytes([
        bos[offset + 4],
        bos[offset + 5],
        bos[offset + 6],
        bos[offset + 7],
    ]);
    Ok(AltModeCapability { index, vdo })
}

/// Parse a complete BOS descriptor and extract all Billboard data.
///
/// Returns `None` if no Billboard capability is found.
pub fn parse_billboard(bos: &[u8]) -> Result<Option<BillboardData>> {
    let caps = parse_bos_capabilities(bos);

    let mut billboard_cap = None;
    let mut aum_capabilities = Vec::new();

    for entry in &caps {
        match entry.cap_type {
            CAP_TYPE_BILLBOARD => {
                billboard_cap = Some(decode_billboard_cap(bos, entry.offset, entry.length)?);
            }
            CAP_TYPE_BILLBOARD_AUM => {
                aum_capabilities.push(decode_aum_cap(bos, entry.offset, entry.length)?);
            }
            _ => {}
        }
    }

    Ok(billboard_cap.map(|capability| BillboardData {
        capability,
        aum_capabilities,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Container ID used by pico-billboard firmware
    const CONTAINER_ID: [u8; 16] = [
        0x3b, 0x0e, 0x47, 0xc9, 0x8a, 0x1f, 0x4d, 0x7e, 0xa2, 0x5c, 0x6f, 0x91, 0xd3, 0x08, 0xb4,
        0xe6,
    ];

    /// Build a BOS descriptor matching pico-billboard firmware structure.
    fn build_bos(
        num_aums: u8,
        preferred_mode: u8,
        vconn_power: u16,
        bm_configured_0: u8,
        bcd_version: u16,
        additional_failure_info: u8,
        svids: &[(u16, u8)], // (svid, mode_index)
        vdos: &[u32],
    ) -> Vec<u8> {
        let billboard_len = 44 + 4 * num_aums as usize;
        let num_caps = 1 + 1 + num_aums; // container_id + billboard + aum_caps
        let total_len = 5 + 20 + billboard_len + 8 * num_aums as usize;

        let mut bos = Vec::with_capacity(total_len);

        // BOS header (5 bytes)
        bos.push(5);
        bos.push(0x0F); // BOS descriptor type
        bos.extend_from_slice(&(total_len as u16).to_le_bytes());
        bos.push(num_caps);

        // Container ID capability (20 bytes)
        bos.push(20);
        bos.push(0x01); // DEVICE_CAPABILITY
        bos.push(0x04); // CONTAINER_ID
        bos.push(0x00); // reserved
        bos.extend_from_slice(&CONTAINER_ID);

        // Billboard capability (44 + 4*n bytes)
        bos.push(billboard_len as u8);
        bos.push(0x01); // DEVICE_CAPABILITY
        bos.push(0x0D); // BILLBOARD
        bos.push(0x00); // iAdditionalInfoURL (no string)
        bos.push(num_aums);
        bos.push(preferred_mode);
        bos.extend_from_slice(&vconn_power.to_le_bytes());

        // bmConfigured (32 bytes)
        let mut bm = [0u8; 32];
        bm[0] = bm_configured_0;
        bos.extend_from_slice(&bm);

        bos.extend_from_slice(&bcd_version.to_le_bytes());
        bos.push(additional_failure_info);
        bos.push(0x00); // bReserved

        // Per-AUM entries
        for i in 0..num_aums as usize {
            let (svid, mode_idx) = svids.get(i).copied().unwrap_or((0, 0));
            bos.extend_from_slice(&svid.to_le_bytes());
            bos.push(mode_idx);
            bos.push(0x00); // iAlternateModeString
        }

        // AUM capability descriptors (8 bytes each)
        for i in 0..num_aums as usize {
            bos.push(8);
            bos.push(0x01); // DEVICE_CAPABILITY
            bos.push(0x0F); // BILLBOARD_AUM
            bos.push(i as u8); // bIndex
            let vdo = vdos.get(i).copied().unwrap_or(0);
            bos.extend_from_slice(&vdo.to_le_bytes());
        }

        assert_eq!(bos.len(), total_len);
        bos
    }

    #[test]
    fn test_zero_aums() {
        let bos = build_bos(0, 0xFF, 0x8000, 0x00, 0x0122, 0x00, &[], &[]);

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(data.capability.num_alt_modes, 0);
        assert_eq!(data.capability.preferred_mode, None);
        assert_eq!(data.capability.vconn_power, VconnPower::NotRequired);
        assert_eq!(data.capability.bcd_version, 0x0122);
        assert!(!data.capability.additional_failure_info.lack_of_power);
        assert!(!data.capability.additional_failure_info.no_pd_communication);
        assert!(data.capability.configured_states.is_empty());
        assert!(data.capability.alt_modes.is_empty());
        assert!(data.aum_capabilities.is_empty());
    }

    #[test]
    fn test_single_dp_success() {
        let bos = build_bos(
            1,
            0x00,
            0x0003, // 3W VCONN
            0x03,   // AUM[0] = 11b (successful)
            0x0122,
            0x00,
            &[(0xFF01, 0x00)], // DisplayPort
            &[0x000C_00C5],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(data.capability.num_alt_modes, 1);
        assert_eq!(data.capability.preferred_mode, Some(0));
        assert_eq!(data.capability.vconn_power, VconnPower::Required(3000));
        assert_eq!(
            data.capability.configured_states[0],
            ConfigState::Successful
        );
        assert_eq!(data.capability.alt_modes[0].svid, 0xFF01);
        assert_eq!(data.aum_capabilities[0].vdo, 0x000C_00C5);
    }

    #[test]
    fn test_single_dp_failed_power() {
        let bos = build_bos(
            1,
            0x00,
            0x0005, // 5W VCONN
            0x01,   // AUM[0] = 01b (not attempted)
            0x0122,
            0x01, // lack of power
            &[(0xFF01, 0x00)],
            &[0x000C_00C5],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(
            data.capability.configured_states[0],
            ConfigState::NotAttempted
        );
        assert!(data.capability.additional_failure_info.lack_of_power);
        assert!(!data.capability.additional_failure_info.no_pd_communication);
        assert!(data.capability.failure_info_meaningful());
        assert_eq!(data.capability.vconn_power, VconnPower::Required(5000));
    }

    #[test]
    fn test_single_dp_failed_no_pd() {
        let bos = build_bos(
            1,
            0x00,
            0x8000, // no VCONN required
            0x01,   // not attempted
            0x0122,
            0x02, // no PD communication
            &[(0xFF01, 0x00)],
            &[0x000C_00C5],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert!(!data.capability.additional_failure_info.lack_of_power);
        assert!(data.capability.additional_failure_info.no_pd_communication);
    }

    #[test]
    fn test_single_dp_negotiation_failed() {
        let bos = build_bos(
            1,
            0x00,
            0x0003,
            0x02, // AUM[0] = 10b (attempted, unsuccessful)
            0x0122,
            0x00,
            &[(0xFF01, 0x00)],
            &[0x000C_00C5],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(
            data.capability.configured_states[0],
            ConfigState::AttemptedUnsuccessful
        );
    }

    #[test]
    fn test_two_aums_mixed_status() {
        let bos = build_bos(
            2,
            0x00,
            0x0003,
            0x0B, // AUM[0]=11b (successful), AUM[1]=10b (unsuccessful)
            0x0122,
            0x00,
            &[(0xFF01, 0x00), (0x8087, 0x00)], // DP, Intel/TBT
            &[0x000C_00C5, 0x0000_0010],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(data.capability.num_alt_modes, 2);
        assert_eq!(
            data.capability.configured_states[0],
            ConfigState::Successful
        );
        assert_eq!(
            data.capability.configured_states[1],
            ConfigState::AttemptedUnsuccessful
        );
        assert_eq!(data.capability.alt_modes[1].svid, 0x8087);
        assert_eq!(data.aum_capabilities[1].vdo, 0x0000_0010);
    }

    #[test]
    fn test_four_aums_all_successful() {
        let bos = build_bos(
            4,
            0x00, // prefer USB4
            0x0000,
            0xFF, // all 4 AUMs = 11b (successful)
            0x0122,
            0x00,
            &[
                (0xFF00, 0x00), // USB4
                (0xFF01, 0x00), // DP
                (0x8087, 0x00), // TBT3
                (0x8087, 0x01), // Intel Debug
            ],
            &[0x2045_E000, 0x000C_00C5, 0x0000_0010, 0x0000_0002],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(data.capability.num_alt_modes, 4);
        assert!(data
            .capability
            .configured_states
            .iter()
            .all(|s| *s == ConfigState::Successful));
        assert_eq!(data.capability.alt_modes[0].svid, 0xFF00);
        assert_eq!(data.capability.alt_modes[3].alternate_mode, 0x01);
        assert_eq!(data.aum_capabilities.len(), 4);
    }

    #[test]
    fn test_four_aums_all_error() {
        let bos = build_bos(
            4,
            0xFF, // no preference
            0x8000,
            0x00, // all 4 AUMs = 00b (unspecified error)
            0x0122,
            0x03, // both power and PD communication failure
            &[
                (0xFF00, 0x00),
                (0xFF01, 0x00),
                (0x8087, 0x00),
                (0x8087, 0x01),
            ],
            &[0x2045_E000, 0x000C_00C5, 0x0000_0010, 0x0000_0002],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert!(data
            .capability
            .configured_states
            .iter()
            .all(|s| *s == ConfigState::UnspecifiedError));
        assert!(data.capability.additional_failure_info.lack_of_power);
        assert!(data.capability.additional_failure_info.no_pd_communication);
        assert_eq!(data.capability.preferred_mode, None);
    }

    #[test]
    fn test_legacy_version() {
        let bos = build_bos(
            1,
            0x00,
            0x8000,
            0x03,
            0x0000, // legacy v1.0.0
            0x00,
            &[(0xFF01, 0x00)],
            &[0x000C_00C5],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(data.capability.bcd_version, 0x0000);
        assert!(!data.capability.failure_info_meaningful());
    }

    #[test]
    fn test_vconn_power_levels() {
        assert_eq!(
            VconnPower::from_raw(0x8000).ok(),
            Some(VconnPower::NotRequired)
        );
        assert_eq!(
            VconnPower::from_raw(0x0000).ok(),
            Some(VconnPower::Required(1000))
        );
        assert_eq!(
            VconnPower::from_raw(0x0001).ok(),
            Some(VconnPower::Required(1500))
        );
        assert_eq!(
            VconnPower::from_raw(0x0002).ok(),
            Some(VconnPower::Required(2000))
        );
        assert_eq!(
            VconnPower::from_raw(0x0003).ok(),
            Some(VconnPower::Required(3000))
        );
        assert_eq!(
            VconnPower::from_raw(0x0004).ok(),
            Some(VconnPower::Required(4000))
        );
        assert_eq!(
            VconnPower::from_raw(0x0005).ok(),
            Some(VconnPower::Required(5000))
        );
        assert_eq!(
            VconnPower::from_raw(0x0006).ok(),
            Some(VconnPower::Required(6000))
        );
        assert!(VconnPower::from_raw(0x0007).is_err()); // reserved
    }

    #[test]
    fn test_config_state_display() {
        assert_eq!(
            ConfigState::UnspecifiedError.to_string(),
            "unspecified error"
        );
        assert_eq!(ConfigState::NotAttempted.to_string(), "not attempted");
        assert_eq!(
            ConfigState::AttemptedUnsuccessful.to_string(),
            "attempted, unsuccessful"
        );
        assert_eq!(ConfigState::Successful.to_string(), "successful");
    }

    #[test]
    fn test_svid_names() {
        assert_eq!(svid_name(0xFF01), Some("DisplayPort"));
        assert_eq!(svid_name(0xFF00), Some("USB4"));
        assert_eq!(svid_name(0x8087), Some("Intel"));
        assert_eq!(svid_name(0x1234), None);
    }

    #[test]
    fn test_preferred_mode_helpers() {
        let bos = build_bos(
            2,
            0x01, // prefer AUM[1] = Intel/TBT
            0x0003,
            0x0B, // AUM[0]=successful, AUM[1]=unsuccessful
            0x0122,
            0x00,
            &[(0xFF01, 0x00), (0x8087, 0x00)],
            &[0x000C_00C5, 0x0000_0010],
        );

        let data = parse_billboard(&bos)
            .expect("parse error")
            .expect("no billboard");
        assert_eq!(
            data.capability.preferred_mode_name().as_deref(),
            Some("0x8087 (Intel)")
        );
        assert_eq!(
            data.capability.preferred_mode_state(),
            Some(ConfigState::AttemptedUnsuccessful)
        );
    }

    #[test]
    fn test_no_billboard_cap() {
        // BOS with only a Container ID, no Billboard
        let bos = vec![
            5, 0x0F, 25, 0, 1, // BOS header (total_len=25, 1 cap)
            20, 0x01, 0x04, 0x00, // Container ID cap header
            0x3b, 0x0e, 0x47, 0xc9, 0x8a, 0x1f, 0x4d, 0x7e, 0xa2, 0x5c, 0x6f, 0x91, 0xd3, 0x08,
            0xb4, 0xe6,
        ];
        let result = parse_billboard(&bos).expect("parse error");
        assert!(result.is_none());
    }

    #[test]
    fn test_bos_too_short() {
        let bos = vec![5, 0x0F, 5, 0, 0]; // BOS header only, no caps
        let result = parse_billboard(&bos).expect("parse error");
        assert!(result.is_none());
    }

    #[test]
    fn test_billboard_cap_too_short() {
        // Billboard cap with length < 44
        let mut bos = vec![
            5, 0x0F, 15, 0, 1, // BOS header
            10, 0x01, 0x0D, // Billboard cap header, but only 10 bytes
            0, 0, 0, 0, 0, 0, 0,
        ];
        bos[2] = bos.len() as u8; // fix total length
        let result = parse_billboard(&bos);
        assert!(result.is_err());
    }

    #[test]
    fn test_bos_total_length() {
        // Verify the expected total length formula: 69 + 12*n
        for n in 0..=4u8 {
            let svids: Vec<(u16, u8)> = (0..n).map(|i| (0xFF01, i)).collect();
            let vdos: Vec<u32> = (0..n as usize).map(|_| 0).collect();
            let bos = build_bos(n, 0xFF, 0x8000, 0x00, 0x0122, 0x00, &svids, &vdos);
            assert_eq!(bos.len(), 69 + 12 * n as usize, "wrong length for {n} AUMs");
        }
    }
}
