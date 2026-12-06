#[cfg(not(debug_assertions))]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::{thread, time};

use anyhow::{bail, Error, Result};
#[cfg(not(debug_assertions))]
use dirs;
use halfbrown::HashMap;
use itertools::Itertools;
use log::*;
use rayon::prelude::*;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::RwLock;
use tokio::task;

use config::{ApplicationConfig, ConfigFile};

// This has to be imported for release build
#[allow(unused_imports)]
use crate::config::CONFIG_DIR;
use crate::hid_table::*;
//Plugin imports
use crate::plugin::delay;
#[allow(unused_imports)]
use crate::plugin::discord;
use crate::plugin::key_press;
use crate::plugin::mouse;
#[allow(unused_imports)]
use crate::plugin::obs;
use crate::plugin::phillips_hue;
use crate::plugin::system_event;

pub mod config;
mod hid_table;
pub mod plugin;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
/// Type of a macro. Currently only Single is implemented. Others have been postponed for now.
///
pub enum MacroType {
    Single,
    // Single macro fire when the trigger is released
    Release,
    // Single macro fire
    Toggle,
    // press to start, press to finish cycle and terminate
    OnHold, // while held Execute macro (repeats)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
/// This enum is the registry for all actions that can be executed.
pub enum ActionEventType {
    KeyPressEventAction {
        data: key_press::KeyPress,
    },
    SystemEventAction {
        data: system_event::SystemAction,
    },
    //Paste, Run commandline program (terminal run? standard user?), audio, open file-manager, workspace switch left, right,
    //IDEA: System event - notification
    PhillipsHueEventAction {
        data: phillips_hue::PhillipsHueStatus,
    },
    //IDEA: Phillips hue notification
    OBSEventAction {},

    DiscordEventAction {},
    //IDEA: IKEADesk
    MouseEventAction {
        data: mouse::MouseAction,
    },
    //IDEA: Sound effects? Soundboards?
    //IDEA: Sending a message through online webapi (twitch)
    DelayEventAction {
        data: delay::Delay,
    },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(tag = "type")]
/// This enum is the registry for all incoming actions that can be analyzed for macro execution.
///
/// ! **UNIMPLEMENTED** - Allow while other keys has not been implemented yet. This is WIP already.
pub enum TriggerEventType {
    KeyPressEvent {
        data: Vec<u32>,
        allow_while_other_keys: bool,
    },
    MouseEvent {
        data: mouse::MouseButton,
    },
    //IDEA: computer time (have timezone support?)
    //IDEA: computer temperature?
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
/// This is a macro struct. Includes all information a macro needs to run.
pub struct Macro {
    pub name: String,
    pub icon: String,
    pub sequence: Vec<ActionEventType>,
    pub macro_type: MacroType,
    pub trigger: TriggerEventType,
    pub active: bool,
    /// Optional: Maximum number of loop iterations for Toggle macros (None = infinite)
    #[serde(default)]
    pub loop_count: Option<u32>,
}

impl Macro {
    /// This function is used to execute a macro. It is called by the macro checker.
    /// It spawns async tasks to execute said events specifically.
    /// Make sure to expand this if you implement new action types.
    async fn execute(&self, send_channel: UnboundedSender<rdev::EventType>) -> Result<()> {
        for action in &self.sequence {
            match action {
                ActionEventType::KeyPressEventAction { data } => {
                    let Some(key) = SCANCODE_TO_RDEV.get(&data.keypress).copied() else {
                        warn!(
                            "skipping unknown key code {} in macro {}",
                            data.keypress, self.name
                        );
                        continue;
                    };
                    match data.keytype {
                        key_press::KeyType::Down => {
                            send_channel.send(rdev::EventType::KeyPress(key))?;
                        }
                        key_press::KeyType::Up => {
                            send_channel.send(rdev::EventType::KeyRelease(key))?;
                        }
                        key_press::KeyType::DownUp => {
                            send_channel.send(rdev::EventType::KeyPress(key))?;
                            // Wait the set delay by user
                            tokio::time::sleep(time::Duration::from_millis(data.press_duration))
                                .await;
                            send_channel.send(rdev::EventType::KeyRelease(key))?;
                        }
                    }
                }
                ActionEventType::PhillipsHueEventAction { .. } => {}
                ActionEventType::OBSEventAction { .. } => {}
                ActionEventType::DiscordEventAction { .. } => {}
                ActionEventType::DelayEventAction { data } => {
                    tokio::time::sleep(time::Duration::from_millis(*data)).await;
                }

                ActionEventType::SystemEventAction { data } => {
                    let action_copy = data.clone();
                    let channel_copy = send_channel.clone();
                    task::spawn(async move { action_copy.execute(channel_copy).await });
                }
                ActionEventType::MouseEventAction { data } => {
                    let action_copy = data.clone();
                    let channel_copy = send_channel.clone();
                    task::spawn(async move { action_copy.execute(channel_copy).await });
                }
            }
        }
        Ok(())
    }

    /// Identifies a macro for tracking running loops. Names alone are not unique (two macros in
    /// different collections can share a name), so the trigger is included as well.
    fn run_key(&self) -> String {
        format!("{}|{:?}", self.name, self.trigger)
    }

    /// The input whose release ends an OnHold macro or fires a Release macro.
    fn release_key(&self) -> Option<u32> {
        match &self.trigger {
            TriggerEventType::KeyPressEvent { data, .. } => data.last().copied(),
            TriggerEventType::MouseEvent { data } => Some(data.into()),
        }
    }

    /// Whether the trigger is a scroll wheel direction (which has no release).
    fn is_wheel_triggered(&self) -> bool {
        matches!(&self.trigger, TriggerEventType::MouseEvent { data } if data.wheel_delta().is_some())
    }

    /// Releases every key and mouse button the sequence may hold down.
    /// Used when a looping macro is stopped mid-sequence so nothing stays stuck.
    fn release_held_inputs(&self, send_channel: &UnboundedSender<rdev::EventType>) {
        for action in &self.sequence {
            let event = match action {
                ActionEventType::KeyPressEventAction { data } => match data.keytype {
                    key_press::KeyType::Up => continue,
                    _ => match SCANCODE_TO_RDEV.get(&data.keypress) {
                        Some(key) => rdev::EventType::KeyRelease(*key),
                        None => continue,
                    },
                },
                ActionEventType::MouseEventAction {
                    data: mouse::MouseAction::Press { data },
                } => match data {
                    mouse::MousePressAction::Down { button }
                    | mouse::MousePressAction::DownUp { button, .. }
                        if button.wheel_delta().is_none() =>
                    {
                        rdev::EventType::ButtonRelease(button.into())
                    }
                    _ => continue,
                },
                _ => continue,
            };
            send_channel
                .send(event)
                .unwrap_or_else(|err| error!("Error releasing held input: {}", err));
        }
    }
}

/// Collections are groups of macros.
type Collections = Vec<Collection>;

/// Hashmap to check the first trigger key of each macro.
type MacroTriggerLookup = HashMap<u32, Vec<Macro>>;

/// A looping macro that is currently running.
#[derive(Debug)]
pub struct RunningMacro {
    handle: tokio::task::JoinHandle<()>,
    macros: Macro,
    channel: UnboundedSender<rdev::EventType>,
    /// HID code whose release stops the macro (OnHold only).
    stop_key: Option<u32>,
}

impl RunningMacro {
    fn stop(self) {
        self.handle.abort();
        self.macros.release_held_inputs(&self.channel);
    }
}

/// Tracks active looping (Toggle/OnHold) macros by [`Macro::run_key`].
type ActiveToggleMacros = Arc<Mutex<HashMap<String, RunningMacro>>>;

/// Release-type macros whose trigger has been pressed, keyed by the input whose release fires them.
type PendingReleaseMacros = Arc<Mutex<HashMap<u32, Vec<Macro>>>>;

/// Shared runtime state for macros that outlive a single key press.
#[derive(Debug, Clone, Default)]
pub struct MacroRuntime {
    active_toggles: ActiveToggleMacros,
    pending_releases: PendingReleaseMacros,
}

impl MacroRuntime {
    /// Stops all looping macros and forgets pending Release macros.
    pub fn stop_all(&self) {
        let running: Vec<RunningMacro> = self
            .active_toggles
            .lock()
            .map(|mut map| map.drain().map(|(_, running)| running).collect())
            .unwrap_or_default();
        for macro_run in running {
            info!("Stopping looping macro: {}", macro_run.macros.name);
            macro_run.stop();
        }
        if let Ok(mut pending) = self.pending_releases.lock() {
            pending.clear();
        }
    }

    /// Handles a released key or mouse button: stops OnHold macros and fires Release macros.
    fn on_release(&self, released: u32, channel: &UnboundedSender<rdev::EventType>) {
        let to_stop: Vec<RunningMacro> = match self.active_toggles.lock() {
            Ok(mut map) => {
                let keys: Vec<String> = map
                    .iter()
                    .filter(|(_, running)| running.stop_key == Some(released))
                    .map(|(key, _)| key.clone())
                    .collect();
                keys.iter().filter_map(|key| map.remove(key)).collect()
            }
            Err(_) => vec![],
        };
        for running in to_stop {
            info!(
                "Trigger released, stopping onhold macro: {}",
                running.macros.name
            );
            running.stop();
        }

        let fire = self
            .pending_releases
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(&released))
            .unwrap_or_default();
        for macros in fire {
            info!("Trigger released, executing release macro: {}", macros.name);
            let channel = channel.clone();
            task::spawn(async move {
                if let Err(error) = macros.execute(channel).await {
                    error!("error executing macro: {}", error);
                }
            });
        }
    }
}

/// State of the application in RAM (RWlock).
#[derive(Debug)]
pub struct MacroBackend {
    pub data: Arc<RwLock<MacroData>>,
    pub config: Arc<RwLock<ApplicationConfig>>,
    pub triggers: Arc<RwLock<MacroTriggerLookup>>,
    pub is_listening: Arc<AtomicBool>,
    pub runtime: MacroRuntime,
}

///MacroData is the main data structure that contains all macro data.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MacroData {
    pub data: Collections,
}

impl Default for MacroData {
    fn default() -> Self {
        MacroData {
            data: vec![Collection {
                name: "Collection 1".to_string(),
                icon: ":smile:".to_string(),
                macros: vec![],
                active: true,
            }],
        }
    }
}

impl MacroData {
    /// Extracts the first trigger data from the macros.
    pub fn extract_triggers(&self) -> Result<MacroTriggerLookup> {
        let mut output_hashmap = MacroTriggerLookup::new();

        for collections in &self.data {
            if collections.active {
                for macros in &collections.macros {
                    if macros.active {
                        match &macros.trigger {
                            TriggerEventType::KeyPressEvent { data, .. } => {
                                //TODO: optimize using references
                                match data.len() {
                                    0 => {
                                        bail!("a trigger key can't be zero, aborting trigger generation: {:#?}", data);
                                    }
                                    1 => {
                                        let first_data = match data.first() {
                                            Some(data) => *data,
                                            None => {
                                                return Err(Error::msg(
                                                    "Error getting first element in macro trigger",
                                                ));
                                            }
                                        };
                                        output_hashmap
                                            .entry(first_data)
                                            .or_default()
                                            .push(macros.clone())
                                    }
                                    _ => data[..data.len() - 1].iter().for_each(|x| {
                                        output_hashmap.entry(*x).or_default().push(macros.clone());
                                    }),
                                }
                            }
                            TriggerEventType::MouseEvent { data } => {
                                let data: u32 = data.into();

                                match output_hashmap.get_mut(&data) {
                                    Some(value) => value.push(macros.clone()),
                                    None => {
                                        output_hashmap.insert_nocheck(data, vec![macros.clone()])
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(output_hashmap)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
/// Collection struct that defines what a group of macros looks like and what properties it carries
pub struct Collection {
    pub name: String,
    pub icon: String,
    pub macros: Vec<Macro>,
    pub active: bool,
}

/// Executes a given macro (according to its type).
///
/// Toggle and OnHold macros loop and are tracked in the runtime so they can be stopped later.
/// Release macros are remembered and run once their trigger is released.
/// `is_repeat` is true for key presses generated by the OS auto-repeat while a key is held.
fn execute_macro(
    macros: Macro,
    channel: UnboundedSender<rdev::EventType>,
    runtime: &MacroRuntime,
    is_repeat: bool,
) {
    match macros.macro_type {
        MacroType::Single => {
            info!("\nEXECUTING A SINGLE MACRO: {:#?}", macros.name);

            task::spawn(async move {
                if let Err(error) = macros.execute(channel).await {
                    error!("error executing macro: {}", error);
                }
            });
        }
        MacroType::Release => {
            let Some(release_key) = macros.release_key() else {
                return;
            };
            let Ok(mut pending) = runtime.pending_releases.lock() else {
                return;
            };
            let waiting = pending.entry(release_key).or_default();
            // Auto-repeat sends more presses while held; only queue the macro once.
            if !waiting.iter().any(|m| m.run_key() == macros.run_key()) {
                debug!("Waiting for trigger release to run macro: {}", macros.name);
                waiting.push(macros);
            }
        }
        MacroType::Toggle => {
            // Holding the trigger must not keep switching the macro on and off.
            if is_repeat {
                return;
            }
            let Ok(mut active) = runtime.active_toggles.lock() else {
                return;
            };
            let key = macros.run_key();

            // Check if this toggle macro is already running (a finished loop counts as stopped)
            let running = active
                .remove(&key)
                .filter(|running| !running.handle.is_finished());
            if let Some(running) = running {
                info!("Stopping toggle macro: {}", macros.name);
                running.stop();
            } else {
                info!("Starting toggle macro: {}", macros.name);
                active.insert(key, spawn_macro_loop(macros, channel, None));
            }
        }
        MacroType::OnHold => {
            let Ok(mut active) = runtime.active_toggles.lock() else {
                return;
            };
            let key = macros.run_key();

            // Holding a key auto-repeats its press event, so ignore presses while already running
            if active
                .get(&key)
                .is_some_and(|running| !running.handle.is_finished())
            {
                return;
            }

            // Only the last trigger key is released physically; modifiers get lifted by the app itself
            let stop_key = macros.release_key();

            // A scroll wheel notch can't be held, so it just runs the macro once.
            if macros.is_wheel_triggered() {
                drop(active);
                let single = Macro {
                    macro_type: MacroType::Single,
                    ..macros
                };
                execute_macro(single, channel, runtime, is_repeat);
                return;
            }

            info!("\nSTARTING ONHOLD MACRO: {:#?}", macros.name);
            active.insert(key, spawn_macro_loop(macros, channel, stop_key));
        }
    }
}

/// Spawns a task that repeats the macro until aborted or until its loop count is reached.
fn spawn_macro_loop(
    macros: Macro,
    channel: UnboundedSender<rdev::EventType>,
    stop_key: Option<u32>,
) -> RunningMacro {
    let loop_macro = macros.clone();
    let loop_channel = channel.clone();

    let handle = task::spawn(async move {
        let mut iteration = 0u32;
        loop {
            // Check if we've reached the loop limit
            if let Some(max_loops) = loop_macro.loop_count {
                if iteration >= max_loops {
                    info!(
                        "Macro {} reached loop limit of {}",
                        loop_macro.name, max_loops
                    );
                    break;
                }
            }

            if let Err(error) = loop_macro.execute(loop_channel.clone()).await {
                error!("error executing looping macro: {}", error);
                break;
            }

            iteration += 1;

            // Small delay between iterations to prevent overwhelming the system
            tokio::time::sleep(time::Duration::from_millis(10)).await;
        }
        info!(
            "Macro {} stopped after {} iterations",
            loop_macro.name, iteration
        );
    });

    RunningMacro {
        handle,
        macros,
        channel,
        stop_key,
    }
}

/// Receives and executes a macro based on the trigger event.
/// Puts a mandatory 0-20 ms delay between each macro execution (depending on the platform).
fn keypress_executor_sender(mut rchan_execute: UnboundedReceiver<rdev::EventType>) {
    loop {
        let received_event = match rchan_execute.blocking_recv() {
            Some(event) => event,
            None => {
                info!("Event channel closed, stopping the key executor.");
                return;
            }
        };
        plugin::util::direct_send_event(&received_event)
            .unwrap_or_else(|err| error!("Error directly sending an event to keyboard: {}", err));

        //Every OS requires a delay so the OS can catch up.
        thread::sleep(time::Duration::from_millis(delay::STANDARD_KEYPRESS_DELAY));
    }
}

/// A more efficient way using hashtable to check whether the trigger keys match the macro.
///
/// `pressed_events` - the keys pressed in HID format (use the conversion HID hashtable to get the number).
///
/// `trigger_overview` - Macros that need to be checked. Should be picked by matching the hashtable of triggers, and those should be checked here.
///
/// `channel_sender` - a copy of the channel sender to use later when executing various macros.
///
/// `runtime` - state of looping and release-triggered macros.
///
/// `is_repeat` - whether this press is an OS auto-repeat of a key that is already held.
fn check_macro_execution_efficiently(
    pressed_events: Vec<u32>,
    trigger_overview: Vec<Macro>,
    channel_sender: UnboundedSender<rdev::EventType>,
    runtime: &MacroRuntime,
    is_repeat: bool,
) -> bool {
    trace!("Got data: {:?}", trigger_overview);
    trace!("Got keys: {:?}", pressed_events);

    let Some(last_pressed) = pressed_events.last() else {
        return false;
    };

    let mut output = false;
    for macros in &trigger_overview {
        let matched = match &macros.trigger {
            TriggerEventType::KeyPressEvent { data, .. } => match data.len() {
                1 => pressed_events == *data,
                // This check makes sure the modifier keys (up to 3 keys in each trigger) can be of any order, and ensures the last key must match to the proper one.
                2..=4 => {
                    data[..(data.len() - 1)]
                        .iter()
                        .all(|x| pressed_events[..(pressed_events.len() - 1)].contains(x))
                        && last_pressed == &data[data.len() - 1]
                }
                _ => false,
            },
            TriggerEventType::MouseEvent { data } => {
                let button: u32 = data.into();
                pressed_events == [button]
            }
        };

        if !matched {
            continue;
        }
        debug!("MATCHED MACRO {}: {:?}", macros.name, pressed_events);

        if let TriggerEventType::KeyPressEvent { data, .. } = &macros.trigger {
            if data.len() > 1 {
                // This releases any trigger keys that have been held to make macros more reliable when used with modifier hotkeys.
                plugin::util::lift_keys(data, &channel_sender)
                    .unwrap_or_else(|err| error!("Error lifting keys: {}", err));
            }
        }

        execute_macro(macros.clone(), channel_sender.clone(), runtime, is_repeat);
        output = true;
    }

    output
}

#[derive(Debug, Clone, Default)]
struct KeysPressed(Arc<RwLock<Vec<rdev::Key>>>);

impl MacroBackend {
    /// Creates the data directory if not present in %appdata% (only in release build).
    pub fn generate_directories() -> Result<()> {
        #[cfg(not(debug_assertions))]
        {
            let conf_dir: Result<PathBuf> = match dirs::config_dir() {
                Some(config_path) => Ok(config_path),
                None => Err(anyhow::Error::msg(
                    "Cannot find config directory, cannot proceed.",
                )),
            };

            let conf_dir = conf_dir?.join(CONFIG_DIR);

            std::fs::create_dir_all(conf_dir.as_path())?;
        }
        Ok(())
    }

    /// Sets whether the backend should process keys that it listens to. Disabling disables the processing logic, but the app still grabs the keys.
    pub fn set_is_listening(&self, is_listening: bool) {
        self.is_listening.store(is_listening, Ordering::Relaxed);
        if !is_listening {
            // Disabling macro output must also stop macros that are still looping.
            self.runtime.stop_all();
        }
    }
    /// Sets the macros from the frontend to the files. This function is here to completely split the frontend off.
    pub async fn set_macros(&self, macros: MacroData) -> Result<()> {
        macros.write_to_file()?;
        // Running loops belong to the old macros (which may have been edited or deleted).
        self.runtime.stop_all();
        *self.triggers.write().await = macros.extract_triggers()?;
        *self.data.write().await = macros;
        Ok(())
    }

    /// Sets the config from the frontend to the files. This function is here to completely split the frontend off.
    pub async fn set_config(&self, config: ApplicationConfig) -> Result<()> {
        config.write_to_file()?;
        *self.config.write().await = config;
        Ok(())
    }

    /// Initializes the entire backend and gets the whole grabbing system running.
    pub async fn init(&self) -> Result<()> {
        //? : io-uring async read files and write files
        //TODO: implement drop when the application ends to clean up the downed keys

        //==================================================

        let inner_triggers = self.triggers.clone();
        let inner_is_listening = self.is_listening.clone();
        let inner_runtime = self.runtime.clone();

        // Spawn the channels
        let (schan_execute, rchan_execute) = tokio::sync::mpsc::unbounded_channel();

        // Create the executor
        thread::spawn(move || {
            keypress_executor_sender(rchan_execute);
        });

        let grabber = task::spawn_blocking(move || {
            let keys_pressed: KeysPressed = KeysPressed::default();

            rdev::grab(move |event: rdev::Event| {
                if inner_is_listening.load(Ordering::Relaxed) {
                    match event.event_type {
                        rdev::EventType::KeyPress(key) => {
                            debug!("Key Pressed RAW: {:?}", key);
                            let key_to_push = key;

                            let is_repeat;
                            let pressed_keys_copy_converted: Vec<u32> = {
                                let mut keys_pressed = keys_pressed.0.blocking_write();

                                is_repeat = keys_pressed.contains(&key_to_push);
                                keys_pressed.push(key_to_push);

                                *keys_pressed = keys_pressed.clone().into_iter().unique().collect();

                                keys_pressed
                                    .iter()
                                    .map(|x| *SCANCODE_TO_HID.get(x).unwrap_or(&0))
                                    .collect()
                            };

                            debug!(
                                "Pressed Keys CONVERTED TO HID:  {:?}",
                                pressed_keys_copy_converted
                            );
                            debug!(
                                "Pressed Keys CONVERTED TO RDEV: {:?}",
                                pressed_keys_copy_converted
                                    .par_iter()
                                    .map(|x| *SCANCODE_TO_RDEV
                                        .get(x)
                                        .unwrap_or(&rdev::Key::Unknown(0)))
                                    .collect::<Vec<rdev::Key>>()
                            );

                            let first_key: u32 = pressed_keys_copy_converted
                                .first()
                                .copied()
                                .unwrap_or_default();

                            let trigger_list = inner_triggers.blocking_read().clone();

                            let check_these_macros = trigger_list
                                .get(&first_key)
                                .cloned()
                                .unwrap_or_default()
                                .to_vec();

                            // ? up the pressed keys here right away?

                            let should_grab = {
                                if !check_these_macros.is_empty() {
                                    let channel_copy_send = schan_execute.clone();
                                    check_macro_execution_efficiently(
                                        pressed_keys_copy_converted,
                                        check_these_macros,
                                        channel_copy_send,
                                        &inner_runtime,
                                        is_repeat,
                                    )
                                } else {
                                    false
                                }
                            };

                            if should_grab {
                                None
                            } else {
                                Some(event)
                            }
                        }

                        rdev::EventType::KeyRelease(key) => {
                            keys_pressed.0.blocking_write().retain(|x| *x != key);

                            if let Some(hid) = SCANCODE_TO_HID.get(&key) {
                                inner_runtime.on_release(*hid, &schan_execute);
                            }

                            debug!("Key state: {:?}", keys_pressed.0.blocking_read());

                            Some(event)
                        }

                        rdev::EventType::ButtonPress(button) => {
                            debug!("Button pressed: {:?}", button);

                            let converted_button_to_u32: u32 =
                                BUTTON_TO_HID.get(&button).unwrap_or(&0x101).to_owned();

                            let trigger_list = inner_triggers.blocking_read().clone();

                            let check_these_macros =
                                match trigger_list.get(&converted_button_to_u32) {
                                    None => {
                                        vec![]
                                    }
                                    Some(data_found) => data_found.to_vec(),
                                };

                            let channel_clone = schan_execute.clone();
                            let should_grab = check_macro_execution_efficiently(
                                vec![converted_button_to_u32],
                                check_these_macros,
                                channel_clone,
                                &inner_runtime,
                                false,
                            );

                            // Left mouse button never gets consumed to allow users to control their PC.
                            match (should_grab, button) {
                                (true, rdev::Button::Left) => Some(event),
                                (true, _) => None,
                                (false, _) => Some(event),
                            }
                        }
                        rdev::EventType::ButtonRelease(button) => {
                            debug!("Button released: {:?}", button);

                            if let Some(hid) = BUTTON_TO_HID.get(&button) {
                                inner_runtime.on_release(*hid, &schan_execute);
                            }

                            Some(event)
                        }
                        rdev::EventType::MouseMove { .. } => Some(event),
                        rdev::EventType::Wheel { delta_y, .. } => {
                            let Some(wheel) = mouse::MouseButton::from_wheel_delta(delta_y) else {
                                return Some(event);
                            };
                            let hid: u32 = (&wheel).into();

                            let check_these_macros = inner_triggers
                                .blocking_read()
                                .get(&hid)
                                .cloned()
                                .unwrap_or_default();
                            if check_these_macros.is_empty() {
                                return Some(event);
                            }

                            debug!("Wheel scrolled: {:?}", wheel);
                            let should_grab = check_macro_execution_efficiently(
                                vec![hid],
                                check_these_macros,
                                schan_execute.clone(),
                                &inner_runtime,
                                false,
                            );
                            // A scroll notch is pressed and released at once, so Release macros
                            // run now.
                            inner_runtime.on_release(hid, &schan_execute);

                            // Matched scrolls are consumed so the page doesn't scroll as well.
                            if should_grab {
                                None
                            } else {
                                Some(event)
                            }
                        }
                    }
                } else {
                    Some(event)
                }
            })
        });

        // Report grab failures (e.g. missing permissions to /dev/input on Linux) instead of
        // silently dropping them.
        task::spawn(async move {
            match grabber.await {
                Ok(Ok(())) => warn!("Input grabbing stopped."),
                Ok(Err(err)) => error!(
                    "Could not grab keyboard/mouse input: {:?}. On Linux, make sure your user is in the `input` group.",
                    err
                ),
                Err(err) => error!("Input grabbing thread crashed: {}", err),
            }
        });

        Ok(())
    }

    /// Runs the backend until the process receives Ctrl+C. Useful for headless operation.
    pub async fn run_until_ctrl_c(&self) -> Result<()> {
        self.init().await?;
        tokio::signal::ctrl_c().await?;
        info!("Shutting down.");
        Ok(())
    }
}

impl Default for MacroBackend {
    /// Generates a new state.
    fn default() -> Self {
        let macro_data =
            MacroData::read_data().unwrap_or_else(|err| panic!("Cannot get macro data! {}", err));

        let triggers = macro_data
            .extract_triggers()
            .expect("error extracting triggers");
        MacroBackend {
            data: Arc::new(RwLock::from(macro_data)),
            config: Arc::new(RwLock::from(
                ApplicationConfig::read_data().expect("error reading config"),
            )),
            triggers: Arc::new(RwLock::from(triggers)),
            is_listening: Arc::new(AtomicBool::new(true)),
            runtime: MacroRuntime::default(),
        }
    }
}

/// Environment variable used to set the log level (e.g. `MACRO_LOG_LEVEL=debug`).
pub const DEBUG_ENVVAR: &str = "MACRO_LOG_LEVEL";

/// The log level configured through [`DEBUG_ENVVAR`], defaulting to `Info`.
pub fn configured_log_level() -> LevelFilter {
    std::env::var(DEBUG_ENVVAR)
        .ok()
        .and_then(|s| s.parse::<LevelFilter>().ok())
        .unwrap_or(LevelFilter::Info)
}

/// Whether debug-level logging (and the debug UI) is enabled.
pub fn is_debug() -> bool {
    configured_log_level() >= LevelFilter::Debug
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
/// Information about the running application, shown in the settings screen.
pub struct AppInfo {
    pub version: String,
    pub os: String,
    pub os_version: String,
}

/// Collects the application version and operating system information.
pub fn app_info() -> AppInfo {
    let info = os_info::get();
    AppInfo {
        version: env!("CARGO_PKG_VERSION").to_string(),
        os: info.os_type().to_string(),
        os_version: info.version().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: u32 = 0x04;
    const LEFT_CTRL: u32 = 0xE0;

    fn key_macro(trigger: Vec<u32>, keypress: u32) -> Macro {
        Macro {
            name: "test".to_string(),
            icon: String::new(),
            sequence: vec![ActionEventType::KeyPressEventAction {
                data: key_press::KeyPress {
                    keypress,
                    press_duration: 1,
                    keytype: key_press::KeyType::DownUp,
                },
            }],
            macro_type: MacroType::Single,
            trigger: TriggerEventType::KeyPressEvent {
                data: trigger,
                allow_while_other_keys: false,
            },
            active: true,
            loop_count: None,
        }
    }

    fn data_with(macros: Vec<Macro>, collection_active: bool) -> MacroData {
        MacroData {
            data: vec![Collection {
                name: "c".to_string(),
                icon: String::new(),
                macros,
                active: collection_active,
            }],
        }
    }

    #[test]
    fn triggers_are_indexed_by_modifier_keys() {
        let data = data_with(vec![key_macro(vec![LEFT_CTRL, KEY_A], KEY_A)], true);
        let triggers = data.extract_triggers().unwrap();
        assert!(triggers.contains_key(&LEFT_CTRL));
        assert!(!triggers.contains_key(&KEY_A));
    }

    #[test]
    fn inactive_collections_have_no_triggers() {
        let data = data_with(vec![key_macro(vec![KEY_A], KEY_A)], false);
        assert!(data.extract_triggers().unwrap().is_empty());
    }

    #[test]
    fn empty_trigger_is_rejected() {
        let data = data_with(vec![key_macro(vec![], KEY_A)], true);
        assert!(data.extract_triggers().is_err());
    }

    #[tokio::test]
    async fn hotkey_matches_and_sends_keys() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let macros = vec![key_macro(vec![LEFT_CTRL, KEY_A], KEY_A)];

        let runtime = MacroRuntime::default();

        assert!(!check_macro_execution_efficiently(
            vec![LEFT_CTRL],
            macros.clone(),
            tx.clone(),
            &runtime,
            false
        ));
        assert!(check_macro_execution_efficiently(
            vec![LEFT_CTRL, KEY_A],
            macros,
            tx,
            &runtime,
            false
        ));

        // The held modifier is released first, then the macro presses and releases A.
        let expected = [
            rdev::EventType::KeyRelease(rdev::Key::ControlLeft),
            rdev::EventType::KeyPress(rdev::Key::KeyA),
            rdev::EventType::KeyRelease(rdev::Key::KeyA),
        ];
        for event in expected {
            let got = tokio::time::timeout(time::Duration::from_secs(2), rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(got, event);
        }
    }

    #[tokio::test]
    async fn unknown_key_codes_do_not_panic() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        key_macro(vec![KEY_A], 0xFFFF).execute(tx).await.unwrap();
        assert!(rx.try_recv().is_err());
        assert!(
            plugin::util::lift_keys(&[0xFFFF], &tokio::sync::mpsc::unbounded_channel().0).is_ok()
        );
    }

    fn typed_macro(macro_type: MacroType, loop_count: Option<u32>) -> Macro {
        Macro {
            macro_type,
            loop_count,
            ..key_macro(vec![KEY_A], KEY_A)
        }
    }

    fn is_running(runtime: &MacroRuntime) -> bool {
        runtime
            .active_toggles
            .lock()
            .unwrap()
            .values()
            .any(|running| !running.handle.is_finished())
    }

    #[tokio::test]
    async fn toggle_starts_and_stops_and_ignores_auto_repeat() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let runtime = MacroRuntime::default();
        let macros = vec![typed_macro(MacroType::Toggle, None)];

        check_macro_execution_efficiently(vec![KEY_A], macros.clone(), tx.clone(), &runtime, false);
        assert!(is_running(&runtime));

        // Holding the key (auto-repeat) must not stop it.
        check_macro_execution_efficiently(vec![KEY_A], macros.clone(), tx.clone(), &runtime, true);
        assert!(is_running(&runtime));

        // A new press stops it.
        check_macro_execution_efficiently(vec![KEY_A], macros, tx, &runtime, false);
        assert!(!is_running(&runtime));
    }

    #[tokio::test]
    async fn loop_count_limits_iterations() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let runtime = MacroRuntime::default();
        let macros = vec![typed_macro(MacroType::Toggle, Some(3))];

        check_macro_execution_efficiently(vec![KEY_A], macros, tx, &runtime, false);
        tokio::time::sleep(time::Duration::from_millis(200)).await;

        let mut presses = 0;
        while let Ok(event) = rx.try_recv() {
            if matches!(event, rdev::EventType::KeyPress(_)) {
                presses += 1;
            }
        }
        assert_eq!(presses, 3);
        assert!(!is_running(&runtime));
    }

    #[tokio::test]
    async fn on_hold_stops_when_trigger_released() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let runtime = MacroRuntime::default();
        let macros = vec![typed_macro(MacroType::OnHold, None)];

        check_macro_execution_efficiently(vec![KEY_A], macros, tx.clone(), &runtime, false);
        assert!(is_running(&runtime));

        runtime.on_release(KEY_A, &tx);
        assert!(!is_running(&runtime));
    }

    #[tokio::test]
    async fn release_macro_runs_once_on_release() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let runtime = MacroRuntime::default();
        let macros = vec![typed_macro(MacroType::Release, None)];

        // Pressing (and auto-repeating) does not run it yet.
        check_macro_execution_efficiently(vec![KEY_A], macros.clone(), tx.clone(), &runtime, false);
        check_macro_execution_efficiently(vec![KEY_A], macros, tx.clone(), &runtime, true);
        tokio::time::sleep(time::Duration::from_millis(50)).await;
        assert!(rx.try_recv().is_err());

        runtime.on_release(KEY_A, &tx);
        tokio::time::sleep(time::Duration::from_millis(50)).await;
        assert_eq!(
            rx.try_recv().unwrap(),
            rdev::EventType::KeyPress(rdev::Key::KeyA)
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            rdev::EventType::KeyRelease(rdev::Key::KeyA)
        );
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn stop_all_stops_loops() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let runtime = MacroRuntime::default();
        let macros = vec![typed_macro(MacroType::Toggle, None)];

        check_macro_execution_efficiently(vec![KEY_A], macros, tx, &runtime, false);
        assert!(is_running(&runtime));
        runtime.stop_all();
        assert!(!is_running(&runtime));
    }

    #[test]
    fn macros_without_loop_count_still_load() {
        let json = r#"{"name":"m","icon":"","sequence":[],"macro_type":"Single",
            "trigger":{"type":"KeyPressEvent","data":[4],"allow_while_other_keys":false},
            "active":true}"#;
        let parsed: Macro = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.loop_count, None);
    }

    fn wheel_action(press: mouse::MousePressAction) -> ActionEventType {
        ActionEventType::MouseEventAction {
            data: mouse::MouseAction::Press { data: press },
        }
    }

    #[tokio::test]
    async fn wheel_actions_scroll_one_notch() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let macros = Macro {
            sequence: vec![
                wheel_action(mouse::MousePressAction::DownUp {
                    button: mouse::MouseButton::WheelUp,
                    duration: 20,
                }),
                wheel_action(mouse::MousePressAction::Down {
                    button: mouse::MouseButton::WheelDown,
                }),
                // A wheel "release" does nothing.
                wheel_action(mouse::MousePressAction::Up {
                    button: mouse::MouseButton::WheelDown,
                }),
            ],
            ..key_macro(vec![KEY_A], KEY_A)
        };
        for action in &macros.sequence {
            if let ActionEventType::MouseEventAction { data } = action {
                data.execute(tx.clone()).await.unwrap();
            }
        }
        assert_eq!(
            rx.try_recv().unwrap(),
            rdev::EventType::Wheel {
                delta_x: 0,
                delta_y: 1
            }
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            rdev::EventType::Wheel {
                delta_x: 0,
                delta_y: -1
            }
        );
        assert!(rx.try_recv().is_err());

        // Stopping a loop must not try to "release" the wheel.
        macros.release_held_inputs(&tx);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn wheel_trigger_matches_and_on_hold_runs_once() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let runtime = MacroRuntime::default();
        let macros = vec![Macro {
            macro_type: MacroType::OnHold,
            trigger: TriggerEventType::MouseEvent {
                data: mouse::MouseButton::WheelDown,
            },
            ..key_macro(vec![KEY_A], KEY_A)
        }];

        let hid: u32 = (&mouse::MouseButton::WheelDown).into();
        assert_eq!(hid, 0x107);
        assert!(check_macro_execution_efficiently(
            vec![hid],
            macros,
            tx,
            &runtime,
            false
        ));
        assert!(!is_running(&runtime));

        tokio::time::sleep(time::Duration::from_millis(50)).await;
        assert_eq!(
            rx.try_recv().unwrap(),
            rdev::EventType::KeyPress(rdev::Key::KeyA)
        );
        assert_eq!(
            rx.try_recv().unwrap(),
            rdev::EventType::KeyRelease(rdev::Key::KeyA)
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn wheel_buttons_serialize_as_numbers() {
        assert_eq!(
            serde_json::to_string(&mouse::MouseButton::WheelUp).unwrap(),
            "262"
        );
        assert_eq!(
            serde_json::from_str::<mouse::MouseButton>("263").unwrap(),
            mouse::MouseButton::WheelDown
        );
        assert_eq!(
            mouse::MouseButton::from_wheel_delta(3),
            Some(mouse::MouseButton::WheelUp)
        );
        assert_eq!(mouse::MouseButton::from_wheel_delta(0), None);
    }
}
