// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The theme of every page, set before the page is drawn: the system's,
// or the one chosen in the settings (light or dark). A button with the id
// "theme" in the top bar goes through the three.
(() => {
  const KEY = "ifcforge.settings";
  const read = () => {
    try {
      return JSON.parse(localStorage.getItem(KEY) || "{}");
    } catch {
      return {};
    }
  };
  const apply = (theme) => {
    if (theme === "light" || theme === "dark") document.documentElement.dataset.theme = theme;
    else delete document.documentElement.dataset.theme;
  };
  apply(read().theme);
  const ICONS = {
    system: '<svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path d="M4 4.5A1.5 1.5 0 0 1 5.5 3h9A1.5 1.5 0 0 1 16 4.5v7a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 4 11.5v-7Zm1.5-.5a.5.5 0 0 0-.5.5v7c0 .28.22.5.5.5h9a.5.5 0 0 0 .5-.5v-7a.5.5 0 0 0-.5-.5h-9ZM2 15.5c0-.28.22-.5.5-.5h15a.5.5 0 0 1 0 1h-15a.5.5 0 0 1-.5-.5Z"/></svg>',
    light: '<svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path d="M10 2c.28 0 .5.22.5.5v1a.5.5 0 0 1-1 0v-1c0-.28.22-.5.5-.5Zm0 4a4 4 0 1 0 0 8 4 4 0 0 0 0-8Zm-3 4a3 3 0 1 1 6 0 3 3 0 0 1-6 0Zm8.85-5.15a.5.5 0 0 0-.7-.7l-.7.7a.5.5 0 0 0 .7.7l.7-.7ZM18 10c0 .28-.22.5-.5.5h-1a.5.5 0 0 1 0-1h1c.28 0 .5.22.5.5Zm-2.85 5.85a.5.5 0 0 0 .7-.7l-.7-.7a.5.5 0 0 0-.7.7l.7.7ZM10 16c.28 0 .5.22.5.5v1a.5.5 0 0 1-1 0v-1c0-.28.22-.5.5-.5Zm-4.15-.85a.5.5 0 0 0-.7-.7l-.7.7a.5.5 0 0 0 .7.7l.7-.7ZM4 10c0 .28-.22.5-.5.5h-1a.5.5 0 0 1 0-1h1c.28 0 .5.22.5.5Zm.15-4.15a.5.5 0 1 0 .7-.7l-.7-.7a.5.5 0 1 0-.7.7l.7.7Z"/></svg>',
    dark: '<svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path d="M15.49 13.9A7 7 0 0 1 6.1 4.51a.5.5 0 0 0-.65-.6 7 7 0 1 0 10.64 10.64.5.5 0 0 0-.6-.65Zm-1.5.97A6 6 0 0 1 5.13 6 6 6 0 0 0 14 14.87Z"/></svg>',
  };
  const NAMES = { system: "Theme: as the system", light: "Theme: light", dark: "Theme: dark" };
  const ORDER = ["system", "light", "dark"];
  window.ifcforgeTheme = {
    get: () => read().theme || "system",
    set(theme) {
      const s = read();
      if (theme === "system") delete s.theme;
      else s.theme = theme;
      try {
        localStorage.setItem(KEY, JSON.stringify(s));
      } catch {}
      apply(theme);
      const b = document.getElementById("theme");
      if (b) draw(b);
      window.dispatchEvent(new CustomEvent("ifcforge-theme", { detail: theme }));
    },
  };
  const draw = (b) => {
    const t = window.ifcforgeTheme.get();
    b.innerHTML = ICONS[t];
    b.title = NAMES[t];
    b.setAttribute("aria-label", NAMES[t]);
  };
  document.addEventListener("DOMContentLoaded", () => {
    const b = document.getElementById("theme");
    if (!b) return;
    draw(b);
    b.addEventListener("click", () => {
      const t = window.ifcforgeTheme.get();
      window.ifcforgeTheme.set(ORDER[(ORDER.indexOf(t) + 1) % ORDER.length]);
    });
  });
})();
