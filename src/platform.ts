export function isMac(): boolean {
  return /Mac/i.test(navigator.platform);
}

export function shortcutLabel(label: string): string {
  return isMac() ? label : label.replace("⇧⌘", "Ctrl+Shift+").replace("⌘", "Ctrl+").replace("↵", "Enter");
}
