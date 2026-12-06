use anyhow::Result;
use log::*;
use serde_repr;
use tokio::sync::mpsc::UnboundedSender;

pub use rdev;

use std::time;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Hash, Eq)]
#[serde(tag = "type")]
/// Mouse action: Press presses a defined button. Move moves to absolute coordinates X and Y.
///
/// ! **UNIMPLEMENTED** - Moving a mouse is only implemented on the backend and no frontend implementation exists yet. Feel free to contribute.
pub enum MouseAction {
    Press { data: MousePressAction },
    Move { x: i32, y: i32 },
}

#[derive(
    Debug, Clone, serde_repr::Serialize_repr, serde_repr::Deserialize_repr, PartialEq, Hash, Eq,
)]
#[serde(tag = "type")]
#[repr(u16)]
/// Mouse buttons have a specified non-collisional number with the HID codes internally used within the library.
pub enum MouseButton {
    Left = 0x101,
    Right = 0x102,
    Middle = 0x103,
    Mouse4 = 0x104,
    Mouse5 = 0x105,
    WheelUp = 0x106,
    WheelDown = 0x107,
}

impl MouseButton {
    /// Scroll amount (one notch) for the scroll wheel "buttons", `None` for real buttons.
    pub fn wheel_delta(&self) -> Option<i64> {
        match self {
            MouseButton::WheelUp => Some(1),
            MouseButton::WheelDown => Some(-1),
            _ => None,
        }
    }

    /// The scroll wheel "button" for a vertical scroll event, if it scrolls at all.
    pub fn from_wheel_delta(delta_y: i64) -> Option<MouseButton> {
        match delta_y {
            d if d > 0 => Some(MouseButton::WheelUp),
            d if d < 0 => Some(MouseButton::WheelDown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Hash, Eq)]
#[serde(tag = "type")]
/// Mouse press action: Press presses a defined button. Release releases a defined button.
/// DownUp presses and releases a defined button.
pub enum MousePressAction {
    Down { button: MouseButton },
    Up { button: MouseButton },
    DownUp { button: MouseButton, duration: u32 },
}

impl MouseAction {
    /// Creates a new MouseAction from a rdev event and sends it to the channel for async execution.
    pub async fn execute(&self, send_channel: UnboundedSender<rdev::EventType>) -> Result<()> {
        match &self {
            MouseAction::Press { data } => match data {
                // The scroll wheel has no press or release: a press scrolls one notch.
                MousePressAction::Down { button } | MousePressAction::DownUp { button, .. }
                    if button.wheel_delta().is_some() =>
                {
                    send_channel.send(rdev::EventType::Wheel {
                        delta_x: 0,
                        delta_y: button.wheel_delta().unwrap_or_default(),
                    })?;
                }
                MousePressAction::Up { button } if button.wheel_delta().is_some() => {}
                MousePressAction::Down { button } => {
                    send_channel.send(rdev::EventType::ButtonPress(button.into()))?;
                }
                MousePressAction::Up { button } => {
                    send_channel.send(rdev::EventType::ButtonRelease(button.into()))?;
                }
                MousePressAction::DownUp { button, duration } => {
                    send_channel.send(rdev::EventType::ButtonPress(button.into()))?;

                    tokio::time::sleep(time::Duration::from_millis(*duration as u64)).await;

                    send_channel.send(rdev::EventType::ButtonRelease(button.into()))?;
                }
            },

            MouseAction::Move { x, y } => {
                let display_size = rdev::display_size().map_err(|err| {
                    anyhow::Error::msg(format!("Error getting displays: {:?}", err))
                })?;
                info!("Display size: {:?}", display_size);

                send_channel.send(rdev::EventType::MouseMove {
                    x: *x as f64,
                    y: *y as f64,
                })?;
            }
        }
        Ok(())
    }
}
