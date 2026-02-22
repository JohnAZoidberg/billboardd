use std::time::Duration;

use anyhow::{Context, Result};
use nusb::transfer::{ControlIn, ControlType, Recipient};
use nusb::MaybeFuture;
use tracing::debug;

use crate::billboard::{self, BillboardData};

/// USB Billboard device class code.
pub const USB_CLASS_BILLBOARD: u8 = 0x11;

/// Timeout for USB control transfers.
const TIMEOUT: Duration = Duration::from_secs(2);

/// USB GET_DESCRIPTOR request code.
const GET_DESCRIPTOR: u8 = 0x06;

/// USB BOS descriptor type.
const BOS_DESCRIPTOR_TYPE: u16 = 0x0F;

/// Check whether a `DeviceInfo` is a Billboard device by device or interface class.
pub fn is_billboard(info: &nusb::DeviceInfo) -> bool {
    if info.class() == USB_CLASS_BILLBOARD {
        return true;
    }
    // For composite devices (class 0x00), check interface classes
    if info.class() == 0x00 {
        for iface in info.interfaces() {
            if iface.class() == USB_CLASS_BILLBOARD {
                return true;
            }
        }
    }
    false
}

/// Read the BOS descriptor from an opened device via 2-step control transfer.
pub fn read_bos(device: &nusb::Device) -> Result<Vec<u8>> {
    let iface = device
        .detach_and_claim_interface(0)
        .wait()
        .context("failed to claim interface 0")?;

    // Step 1: read 5-byte BOS header to get total length
    let header = iface
        .control_in(
            ControlIn {
                control_type: ControlType::Standard,
                recipient: Recipient::Device,
                request: GET_DESCRIPTOR,
                value: BOS_DESCRIPTOR_TYPE << 8,
                index: 0,
                length: 5,
            },
            TIMEOUT,
        )
        .wait()
        .context("failed to read BOS header")?;

    if header.len() < 5 {
        anyhow::bail!("BOS header too short ({} bytes)", header.len());
    }

    let total_len = u16::from_le_bytes([header[2], header[3]]);
    debug!(total_len, "BOS descriptor total length");

    // Step 2: read the full BOS descriptor
    let bos = iface
        .control_in(
            ControlIn {
                control_type: ControlType::Standard,
                recipient: Recipient::Device,
                request: GET_DESCRIPTOR,
                value: BOS_DESCRIPTOR_TYPE << 8,
                index: 0,
                length: total_len,
            },
            TIMEOUT,
        )
        .wait()
        .context("failed to read full BOS descriptor")?;

    Ok(bos)
}

/// Read a USB string descriptor by index, returning None on failure.
pub fn read_string(device: &nusb::Device, index: u8) -> Option<String> {
    let nz_index = std::num::NonZeroU8::new(index)?;
    device
        .get_string_descriptor(nz_index, 0x0409, TIMEOUT)
        .wait()
        .ok()
}

/// Resolved string descriptors from a Billboard device.
#[derive(Debug, Default)]
pub struct ResolvedStrings {
    pub additional_info_url: Option<String>,
    pub mode_strings: Vec<Option<String>>,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
}

/// Open a Billboard device, read and parse its BOS descriptor, and resolve strings.
pub fn read_billboard_device(info: &nusb::DeviceInfo) -> Result<(BillboardData, ResolvedStrings)> {
    let device = info.open().wait().context("failed to open device")?;

    let bos = read_bos(&device)?;
    let data =
        billboard::parse_billboard(&bos)?.context("no Billboard capability in BOS descriptor")?;

    let desc = device.device_descriptor();

    let strings = ResolvedStrings {
        additional_info_url: read_string(&device, data.capability.additional_info_url_index),
        mode_strings: data
            .capability
            .alt_modes
            .iter()
            .map(|m| read_string(&device, m.mode_string_index))
            .collect(),
        product: info.product_string().map(String::from).or_else(|| {
            desc.product_string_index()
                .and_then(|i| read_string(&device, i.get()))
        }),
        manufacturer: info.manufacturer_string().map(String::from).or_else(|| {
            desc.manufacturer_string_index()
                .and_then(|i| read_string(&device, i.get()))
        }),
    };

    Ok((data, strings))
}
