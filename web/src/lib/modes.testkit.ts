// A program's terminal modes for tests: all off, but for `on`.
import type { Modes } from "../proto";

export const modes = (on: Partial<Modes> = {}): Modes => ({
  app_cursor: false,
  app_keypad: false,
  bracketed_paste: false,
  focus_events: false,
  alt_screen: false,
  mouse_click: false,
  mouse_drag: false,
  mouse_motion: false,
  mouse_sgr: false,
  mouse_utf8: false,
  alt_scroll: false,
  ...on,
});
