import { inDesktopApp } from "./push";

/** A name for this device in `valk web devices`: the platform, roughly. */
export function deviceName(): string {
  if (inDesktopApp()) return "Desktop app";
  const ua = navigator.userAgent;
  if (/iPhone/.test(ua)) return "iPhone";
  if (/iPad/.test(ua)) return "iPad";
  if (/Android/.test(ua)) return "Android";
  if (/Mac/.test(ua)) return "Mac";
  if (/Windows/.test(ua)) return "Windows";
  if (/Linux/.test(ua)) return "Linux";
  return "browser";
}
