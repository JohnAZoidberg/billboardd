use std::ffi::OsStr;

use anyhow::{Context, Result};
use nusb::MaybeFuture;
use tracing::{debug, error, info, warn};

use crate::usb;

/// Scan for existing Billboard devices and notify about them.
pub fn scan_existing(notify_enabled: bool) -> Result<()> {
    let devices: Vec<_> = nusb::list_devices()
        .wait()
        .context("failed to list USB devices")?
        .filter(usb::is_billboard)
        .collect();

    if devices.is_empty() {
        info!("no Billboard devices found");
        return Ok(());
    }

    info!(count = devices.len(), "found Billboard device(s)");

    for info in &devices {
        handle_billboard_device(info, notify_enabled);
    }

    Ok(())
}

/// Run the udev monitor loop, watching for Billboard device add/remove events.
pub fn run(notify_enabled: bool) -> Result<()> {
    // Scan existing devices first
    scan_existing(notify_enabled)?;

    // Start monitoring for hotplug events
    let socket = udev::MonitorBuilder::new()
        .context("failed to create udev monitor")?
        .match_subsystem("usb")
        .context("failed to filter USB subsystem")?
        .listen()
        .context("failed to start udev monitor")?;

    info!("monitoring for USB Billboard device events");

    for event in socket.iter() {
        match event.event_type() {
            udev::EventType::Add => handle_udev_add(&event, notify_enabled),
            udev::EventType::Remove => handle_udev_remove(&event),
            _ => {}
        }
    }

    Ok(())
}

fn handle_udev_add(event: &udev::Event, notify_enabled: bool) {
    // Only handle usb_device devtype (skip interfaces, endpoints, etc.)
    let devtype = event.property_value("DEVTYPE");
    if devtype != Some(OsStr::new("usb_device")) {
        return;
    }

    if !is_billboard_event(event) {
        return;
    }

    let sysname = event.sysname().to_string_lossy();
    info!(sysname = %sysname, "Billboard device added");

    // Find the corresponding nusb device by bus/address from sysfs
    let Some(info) = find_nusb_device(event) else {
        warn!(sysname = %sysname, "could not find nusb device for Billboard event");
        return;
    };

    handle_billboard_device(&info, notify_enabled);
}

fn handle_udev_remove(event: &udev::Event) {
    let devtype = event.property_value("DEVTYPE");
    if devtype != Some(OsStr::new("usb_device")) {
        return;
    }

    if !is_billboard_event(event) {
        return;
    }

    let sysname = event.sysname().to_string_lossy();
    info!(sysname = %sysname, "Billboard device removed");
}

fn handle_billboard_device(info: &nusb::DeviceInfo, notify_enabled: bool) {
    let vid = info.vendor_id();
    let pid = info.product_id();
    let product = info.product_string().unwrap_or("unknown");
    let manufacturer = info.manufacturer_string().unwrap_or("unknown");

    info!(
        vid = format_args!("{vid:04x}"),
        pid = format_args!("{pid:04x}"),
        product,
        manufacturer,
        "processing Billboard device"
    );

    match usb::read_billboard_device(info) {
        Ok((data, strings)) => {
            crate::notify::notify_billboard(&data, &strings, notify_enabled);
        }
        Err(e) => {
            error!(
                vid = format_args!("{vid:04x}"),
                pid = format_args!("{pid:04x}"),
                error = %e,
                "failed to read Billboard device"
            );
        }
    }
}

/// Check if a udev event is for a Billboard device.
///
/// Checks the device class from udev properties. The property `bDeviceClass`
/// is a hex string (e.g., "11" for Billboard).
fn is_billboard_event(event: &udev::Event) -> bool {
    if let Some(class_str) = event.property_value("bDeviceClass") {
        if class_str == OsStr::new("11") {
            return true;
        }
    }

    // For composite devices (class 00), we'd need to check interface classes.
    // The udev event for the device itself won't have interface info, but
    // interface add events will fire separately. For those, check bInterfaceClass.
    if let Some(iface_class) = event.property_value("bInterfaceClass") {
        if iface_class == OsStr::new("11") {
            return true;
        }
    }

    false
}

/// Find the nusb DeviceInfo matching a udev event by bus number and device address.
fn find_nusb_device(event: &udev::Event) -> Option<nusb::DeviceInfo> {
    let busnum = event
        .property_value("BUSNUM")?
        .to_str()?
        .parse::<u8>()
        .ok()?;
    let devnum = event
        .property_value("DEVNUM")?
        .to_str()?
        .parse::<u8>()
        .ok()?;

    debug!(busnum, devnum, "looking up nusb device");

    nusb::list_devices()
        .wait()
        .ok()?
        .find(|d: &nusb::DeviceInfo| d.busnum() == busnum && d.device_address() == devnum)
}
