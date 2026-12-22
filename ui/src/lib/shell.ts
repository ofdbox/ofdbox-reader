/**
 * Shell selection.
 *
 * The native shell is fixed by the build target and the Rust side injects that choice before
 * the page loads. The web build follows the browser's user agent, which also reflects an
 * explicit "desktop site" choice on a phone. Window width, physical resolution and device
 * pixel ratio never take part.
 */

export type Shell = 'desktop' | 'mobile';
export type ShellPreference = 'auto' | Shell;

/** Mobile browsers, including tablets when they request the mobile site. */
const MOBILE_USER_AGENT =
  /Android|iPhone|iPad|iPod|Mobile|Windows Phone|IEMobile|BlackBerry|HarmonyOS|OpenHarmony/i;

declare global {
  interface Window {
    /** Set by the native shell from its compile target; absent in the browser build. */
    __OFDBOX_NATIVE_SHELL__?: Shell;
  }
}

export function webShell(): Shell {
  if (typeof navigator === 'undefined') return 'desktop';
  return MOBILE_USER_AGENT.test(navigator.userAgent) ? 'mobile' : 'desktop';
}

/** Native builds have no runtime choice: the value comes from the target that compiled them. */
export function nativeShell(): Shell {
  if (typeof window === 'undefined') return 'desktop';
  return window.__OFDBOX_NATIVE_SHELL__ === 'mobile' ? 'mobile' : 'desktop';
}
