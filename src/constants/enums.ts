export enum ViewState {
  Overview,
  Addview,
  Editview
}

export enum MacroType {
  Single,
  Release,
  Toggle,
  OnHold // TODO: need to add space later when displaying the macro type name text
}

export const MacroTypeDefinitions: string[] = [
  'Single: The macro will play once after the trigger key(s) is pressed.',
  'Release: The macro will play once after the trigger key(s) is released.',
  'Toggle: The macro will continuously repeat until the trigger key(s) is pressed again.',
  'On Hold: The macro will repeat while the trigger key(s) is held.'
]

export enum KeyType {
  Down,
  Up,
  DownUp
}

export enum MouseButton {
  Left = 257,
  Right = 258,
  Middle = 259,
  Mouse4 = 260,
  Mouse5 = 261,
  WheelUp = 262,
  WheelDown = 263
}

export enum SettingsCategory {
  General,
  Macro,
  Other
}

export enum HIDCategory {
  Alphanumeric,
  Numpad,
  Function, // F1-24
  Modifier,
  Navigation // arrow keys and pg up, pg down, etc
}

/** To be Expanded */
export enum PluginGroup {}
// e.g. PhillipsHue, or OBS
