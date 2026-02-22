use tracing::{info, warn};

use crate::billboard::{self, BillboardCapability, BillboardData, ConfigState};
use crate::usb::ResolvedStrings;

/// Send notifications for a Billboard device based on its descriptor state.
pub fn notify_billboard(data: &BillboardData, strings: &ResolvedStrings, desktop_enabled: bool) {
    let cap = &data.capability;
    let device_label = device_label(strings);

    // Log the full descriptor state
    info!(
        num_alt_modes = cap.num_alt_modes,
        num_aum_caps = data.aum_capabilities.len(),
        bcd_version = format_args!("{:04X}", cap.bcd_version),
        vconn = %cap.vconn_power,
        lack_of_power = cap.additional_failure_info.lack_of_power,
        no_pd = cap.additional_failure_info.no_pd_communication,
        "Billboard descriptor state"
    );
    for (i, mode) in cap.alt_modes.iter().enumerate() {
        let state = cap.configured_states.get(i).map(|s| s.to_string());
        let vdo = data.aum_capabilities.iter().find(|a| a.index as usize == i);
        info!(
            index = i,
            svid = format_args!("{}", billboard::format_svid(mode.svid)),
            alt_mode = mode.alternate_mode,
            state = state.as_deref().unwrap_or("unknown"),
            vdo = vdo
                .map(|v| format!("{:#010X}", v.vdo))
                .as_deref()
                .unwrap_or("none"),
            "  alternate mode"
        );
    }

    // Check if all modes are successful — nothing to notify about
    if all_modes_successful(cap) {
        info!("all alternate modes successful, no notification needed");
        return;
    }

    // Determine which notification(s) to send, in priority order
    if cap.failure_info_meaningful() {
        if cap.additional_failure_info.lack_of_power {
            let body = power_failure_body(cap, strings);
            send(
                "USB device needs more power",
                &body,
                &device_label,
                desktop_enabled,
            );
        }
        if cap.additional_failure_info.no_pd_communication {
            send(
                "USB-C communication failed",
                "Could not establish USB Power Delivery communication. Try a different cable or port.",
                &device_label,
                desktop_enabled,
            );
        }
    }

    // Report per-mode failures
    for (i, state) in cap.configured_states.iter().enumerate() {
        if *state == ConfigState::AttemptedUnsuccessful {
            let mode_name = mode_label(cap, strings, i);
            let mut body = format!("{mode_name} negotiation failed.");
            if let Some(url) = mode_url(strings, i) {
                body.push_str(&format!("\nMore info: {url}"));
            }
            send(
                "Alternate mode unavailable",
                &body,
                &device_label,
                desktop_enabled,
            );
        }
    }

    // If all modes are "not attempted", the host doesn't support any of them
    if all_modes_not_attempted(cap) && cap.num_alt_modes > 0 {
        let mode_list = all_mode_names(cap, strings);
        let body = format!("Device supports {mode_list} but this system does not support them.");
        send(
            "Device features not supported",
            &body,
            &device_label,
            desktop_enabled,
        );
    }

    // Preferred mode not successful
    if let Some(pref_state) = cap.preferred_mode_state() {
        if pref_state != ConfigState::Successful {
            if let Some(pref_name) = cap.preferred_mode_name() {
                let body = format!("Device prefers {pref_name} which is not available.");
                send(
                    "Reduced functionality",
                    &body,
                    &device_label,
                    desktop_enabled,
                );
            }
        }
    }

    // If there's a help URL and we haven't shown it yet, append it
    if let Some(url) = &strings.additional_info_url {
        info!(url, "device additional info URL");
    }
}

fn power_failure_body(cap: &BillboardCapability, strings: &ResolvedStrings) -> String {
    let mut body =
        "Connected device requires more power than available. Try a different port or powered hub."
            .to_string();
    if let billboard::VconnPower::Required(mw) = cap.vconn_power {
        body.push_str(&format!(" (Device requires {}W VCONN)", mw / 1000));
    }
    if let Some(url) = &strings.additional_info_url {
        body.push_str(&format!("\nMore info: {url}"));
    }
    body
}

fn all_modes_successful(cap: &BillboardCapability) -> bool {
    cap.configured_states
        .iter()
        .all(|s| *s == ConfigState::Successful)
}

fn all_modes_not_attempted(cap: &BillboardCapability) -> bool {
    cap.configured_states
        .iter()
        .all(|s| *s == ConfigState::NotAttempted)
}

fn device_label(strings: &ResolvedStrings) -> String {
    match (&strings.manufacturer, &strings.product) {
        (Some(mfr), Some(prod)) => format!("{mfr} {prod}"),
        (None, Some(prod)) => prod.clone(),
        (Some(mfr), None) => mfr.clone(),
        (None, None) => "USB device".to_string(),
    }
}

fn mode_label(cap: &BillboardCapability, strings: &ResolvedStrings, index: usize) -> String {
    if let Some(Some(name)) = strings.mode_strings.get(index) {
        return name.clone();
    }
    if let Some(entry) = cap.alt_modes.get(index) {
        return billboard::format_svid(entry.svid);
    }
    format!("Mode {index}")
}

fn mode_url(strings: &ResolvedStrings, index: usize) -> Option<&str> {
    strings
        .mode_strings
        .get(index)?
        .as_deref()
        .filter(|s| s.contains("http"))
}

fn all_mode_names(cap: &BillboardCapability, strings: &ResolvedStrings) -> String {
    let names: Vec<String> = (0..cap.num_alt_modes as usize)
        .map(|i| mode_label(cap, strings, i))
        .collect();
    match names.len() {
        0 => "no modes".to_string(),
        1 => names[0].clone(),
        2 => format!("{} and {}", names[0], names[1]),
        _ => {
            let (last, rest) = names.split_last().expect("non-empty");
            format!("{}, and {last}", rest.join(", "))
        }
    }
}

fn send(summary: &str, body: &str, device_label: &str, desktop_enabled: bool) {
    info!(
        summary,
        body,
        device = device_label,
        "Billboard notification"
    );

    if !desktop_enabled {
        return;
    }

    let full_summary = format!("{device_label}: {summary}");

    match notify_rust::Notification::new()
        .summary(&full_summary)
        .body(body)
        .urgency(notify_rust::Urgency::Normal)
        .show()
    {
        Ok(_) => {
            info!("desktop notification sent");
        }
        Err(e) => {
            warn!(
                error = %e,
                "failed to send desktop notification \
                 (D-Bus session bus rejects root — do not run as root/sudo; \
                 install dist/99-billboard.rules or run sudo scripts/fix-permissions.sh \
                 to grant USB access, then run billboardd as your regular user)"
            );
        }
    }
}
