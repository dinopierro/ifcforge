// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// The settings of the application, kept in this browser: what the viewer,
// the check and the conversion start from. The theme is read by theme.js
// too, the background of the viewer under its own key.

const KEY = "ifcforge.settings";
export const BACKGROUND = "ifcforge.viewer.background";

export const DEFAULTS = {
  theme: "system",
  memory: null,
  coordinates: "map",
  openings: true,
  spaces: false,
  drawings: true,
  rules: true,
  buildingsmart: true,
  geometry: true,
  strict: false,
  validate: true,
};

export function load() {
  let saved = {};
  try {
    saved = JSON.parse(localStorage.getItem(KEY) || "{}") || {};
  } catch {}
  return { ...DEFAULTS, ...saved };
}

export function save(changes) {
  const next = { ...load(), ...changes };
  const kept = {};
  for (const [k, v] of Object.entries(next)) if (v !== DEFAULTS[k]) kept[k] = v;
  try {
    localStorage.setItem(KEY, JSON.stringify(kept));
  } catch {
    // Storage refused (private browsing): the choice lasts this visit.
  }
  return next;
}
