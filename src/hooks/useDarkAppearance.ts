import { useSyncExternalStore } from "react";

const darkAppearanceQuery = "(prefers-color-scheme: dark)";

function subscribe(onChange: () => void) {
  const media = window.matchMedia?.(darkAppearanceQuery);
  media?.addEventListener("change", onChange);
  return () => media?.removeEventListener("change", onChange);
}

function isDark() {
  return window.matchMedia?.(darkAppearanceQuery).matches ?? false;
}

export function useDarkAppearance(): boolean {
  return useSyncExternalStore(subscribe, isDark);
}
