import type { ThemePref } from "./types";

/** Without the attribute, the style sheet follows the operating system. */
export function applyTheme(theme: ThemePref): void {
  const root = document.documentElement;
  if (theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
}
