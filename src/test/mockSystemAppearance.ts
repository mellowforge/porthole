import { vi } from "vitest";

export function mockSystemAppearance(initial = false) {
  let dark = initial;
  const media = new EventTarget();
  Object.defineProperty(media, "matches", { get: () => dark });
  vi.stubGlobal("matchMedia", () => media as MediaQueryList);

  return {
    setDark(value: boolean) {
      dark = value;
      media.dispatchEvent(new Event("change"));
    },
    restore: () => vi.unstubAllGlobals(),
  };
}
