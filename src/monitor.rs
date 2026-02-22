use std::ffi::OsStr;
use std::os::unix::io::AsFd;

use anyhow::{Context, Result};
use nusb::MaybeFuture;
use tracing::{debug, error, info};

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

    // The udev monitor socket is non-blocking, so we must poll the fd
    // before reading events.
    let fd = socket.as_fd();
    let mut poll_fd = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];

    loop {
        // Block until the socket has data
        if let Err(e) = rustix::event::poll(&mut poll_fd, None) {
            if e == rustix::io::Errno::INTR {
                continue;
            }
            return Err(anyhow::anyhow!("poll failed: {e}"));
        }

        // Drain all pending events
        for event in socket.iter() {
            match event.event_type() {
                udev::EventType::Add => handle_udev_add(&event, notify_enabled),
                udev::EventType::Remove => handle_udev_remove(&event),
                _ => {}
            }
        }
    }
}

fn handle_udev_add(event: &udev::Event, notify_enabled: bool) {
    let devtype = event.property_value("DEVTYPE");

    // For usb_device events: look up the device via nusb and check descriptors.
    // This handles both pure Billboard devices (class 0x11) and composite devices
    // where Billboard is an interface class.
    if devtype == Some(OsStr::new("usb_device")) {
        let Some(info) = find_nusb_device(event) else {
            return;
        };
        if !usb::is_billboard(&info) {
            return;
        }
        let sysname = event.sysname().to_string_lossy();
        info!(sysname = %sysname, "Billboard device added");
        handle_billboard_device(&info, notify_enabled);
        return;
    }

    // For usb_interface events: catch composite devices where the Billboard
    // interface appears after the device-level event. Look up the parent device.
    if devtype == Some(OsStr::new("usb_interface")) {
        if event.property_value("bInterfaceClass") != Some(OsStr::new("11")) {
            return;
        }
        let Some(info) = find_nusb_device(event) else {
            return;
        };
        let sysname = event.sysname().to_string_lossy();
        info!(sysname = %sysname, "Billboard interface added");
        handle_billboard_device(&info, notify_enabled);
    }
}

fn handle_udev_remove(event: &udev::Event) {
    // On remove, the device is already gone so we can only check udev properties.
    if has_billboard_class(event) {
        let sysname = event.sysname().to_string_lossy();
        info!(sysname = %sysname, "Billboard device removed");
    }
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

/// Check udev properties for Billboard class (used for remove events where
/// the device is already gone and we can't query nusb).
fn has_billboard_class(event: &udev::Event) -> bool {
    if let Some(class_str) = event.property_value("bDeviceClass") {
        if class_str == OsStr::new("11") {
            return true;
        }
    }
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
