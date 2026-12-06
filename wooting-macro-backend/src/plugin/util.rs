use crate::hid_table::RDEV_MODIFIER_KEYS;
use anyhow::Result;
use log::*;
use rdev;
use tokio::sync::mpsc::UnboundedSender;

/// Sends an event to the library to Execute on an OS level. This makes it easier to implement keypresses in custom code.
pub fn direct_send_event(event_type: &rdev::EventType) -> Result<()> {
    trace!("Sending event: {:?}", event_type);

    // rdev can't send negative scroll amounts (scrolling down) on Windows, so send those directly.
    #[cfg(target_os = "windows")]
    if let rdev::EventType::Wheel { delta_x, delta_y } = event_type {
        return windows_scroll(*delta_x, *delta_y);
    }

    rdev::simulate(event_type)?;
    Ok(())
}

/// Sends a scroll event on Windows. Positive values scroll up or right.
#[cfg(target_os = "windows")]
fn windows_scroll(delta_x: i64, delta_y: i64) -> Result<()> {
    use winapi::um::winuser::{
        SendInput, INPUT, INPUT_MOUSE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL, WHEEL_DELTA,
    };

    for (delta, flag) in [(delta_y, MOUSEEVENTF_WHEEL), (delta_x, MOUSEEVENTF_HWHEEL)] {
        if delta == 0 {
            continue;
        }
        let amount = (delta * WHEEL_DELTA as i64).clamp(i32::MIN as i64, i32::MAX as i64) as i32;

        // SAFETY: INPUT is a plain C struct; zeroed is a valid value that we then fill in.
        let mut input: INPUT = unsafe { std::mem::zeroed() };
        input.type_ = INPUT_MOUSE;
        unsafe {
            let mouse = input.u.mi_mut();
            mouse.mouseData = amount as u32;
            mouse.dwFlags = flag;
        }
        // SAFETY: we pass one valid INPUT and its correct size.
        let sent = unsafe { SendInput(1, &mut input, std::mem::size_of::<INPUT>() as i32) };
        if sent != 1 {
            anyhow::bail!("Windows refused the scroll event");
        }
    }
    Ok(())
}
/// Sends a vector of keys to get processed
pub async fn direct_send_key(
    send_channel: &UnboundedSender<rdev::EventType>,
    key: Vec<rdev::Key>,
) -> Result<()> {
    for press in key.iter() {
        send_channel.send(rdev::EventType::KeyPress(*press))?;

        send_channel.send(rdev::EventType::KeyRelease(*press))?;
    }
    Ok(())
}

/// Sends a vector of hotkeys to get processed
pub async fn direct_send_hotkey(
    send_channel: &UnboundedSender<rdev::EventType>,
    key: Vec<rdev::Key>,
) -> Result<()> {
    for press in key.iter() {
        send_channel.send(rdev::EventType::KeyPress(*press))?;
    }

    for press in key.iter().rev() {
        send_channel.send(rdev::EventType::KeyRelease(*press))?;
    }

    Ok(())
}

// Disabled until a better fix is done
// /// Lifts the keys pressed
pub fn lift_keys(
    pressed_events: &[u32],
    channel_sender: &UnboundedSender<rdev::EventType>,
) -> Result<()> {
    let modifiers = pressed_events
        .iter()
        .filter_map(|id_key| super::super::SCANCODE_TO_RDEV.get(id_key).copied())
        .filter(|key| RDEV_MODIFIER_KEYS.contains(key));

    for key in modifiers {
        channel_sender.send(rdev::EventType::KeyRelease(key))?;
    }

    Ok(())
}
