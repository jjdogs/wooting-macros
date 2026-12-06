import { MouseButton } from './enums'

export interface MouseInputInfo {
  /** Button number in browser mouse events; the scroll wheel has none. */
  webButtonVal?: number
  enumVal: MouseButton
  displayString: string
}

export class MouseInput {
  static get Left(): MouseInputInfo {
    return {
      webButtonVal: 0,
      enumVal: MouseButton.Left,
      displayString: 'Left Click'
    }
  }
  static get Middle(): MouseInputInfo {
    return {
      webButtonVal: 1,
      enumVal: MouseButton.Middle,
      displayString: 'Middle Click'
    }
  }
  static get Right(): MouseInputInfo {
    return {
      webButtonVal: 2,
      enumVal: MouseButton.Right,
      displayString: 'Right Click'
    }
  }
  static get Mouse4(): MouseInputInfo {
    return {
      webButtonVal: 3,
      enumVal: MouseButton.Mouse4,
      displayString: 'Mouse 4'
    }
  }
  static get Mouse5(): MouseInputInfo {
    return {
      webButtonVal: 4,
      enumVal: MouseButton.Mouse5,
      displayString: 'Mouse 5'
    }
  }

  static get WheelUp(): MouseInputInfo {
    return {
      enumVal: MouseButton.WheelUp,
      displayString: 'Scroll Up'
    }
  }
  static get WheelDown(): MouseInputInfo {
    return {
      enumVal: MouseButton.WheelDown,
      displayString: 'Scroll Down'
    }
  }

  static readonly all: MouseInputInfo[] = [
    MouseInput.Left,
    MouseInput.Middle,
    MouseInput.Right,
    MouseInput.Mouse4,
    MouseInput.Mouse5,
    MouseInput.WheelUp,
    MouseInput.WheelDown
  ]
}

/** Whether the button is a scroll wheel direction rather than a real button. */
export const isWheelButton = (button: MouseButton): boolean =>
  button === MouseButton.WheelUp || button === MouseButton.WheelDown

/** The scroll wheel direction of a browser wheel event, if it scrolls vertically. */
export const wheelButtonFromEvent = (
  event: WheelEvent
): MouseButton | undefined => {
  if (event.deltaY < 0) return MouseButton.WheelUp
  if (event.deltaY > 0) return MouseButton.WheelDown
  return undefined
}

export const webButtonLookup = new Map<number, MouseInputInfo>(
  MouseInput.all
    .filter((button) => button.webButtonVal !== undefined)
    .map((button) => [button.webButtonVal!, button])
)

export const mouseEnumLookup = new Map<MouseButton, MouseInputInfo>(
  MouseInput.all
    .filter((button) => button.enumVal !== undefined)
    .map((button) => [button.enumVal!, button])
)
