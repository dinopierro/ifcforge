// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// Everything about one product, for the viewer's Details panel: its
// attributes, its type, its property and quantity sets (its own and its
// type's), its materials, classifications and documents, where it is in
// the spatial structure, and every relationship that refers to it.
//
// Only the model API of the JavaScript binding is used (instance, usedIn,
// isKindOf), so the same code reads IFC2x3, IFC4 and IFC4.3: an entity
// that a schema lacks is simply never found. Every list is capped, so a
// storey with 50,000 elements costs as much as one with 50.

const LIST = 50; // items shown per list
const RELATIONS = 300; // relationships listed per product
const GATHER = 2000; // relationships read for what it holds and relates
const DEPTH = 32; // levels of the spatial structure, and of nested sets
const CHILDREN = 20000; // children listed per node of the spatial tree
const SUBTREE = 1000000; // products gathered under a node of the tree

const PREFIX = {
  EXA: "E", PETA: "P", TERA: "T", GIGA: "G", MEGA: "M", KILO: "k", HECTO: "h", DECA: "da",
  DECI: "d", CENTI: "c", MILLI: "m", MICRO: "µ", NANO: "n", PICO: "p", FEMTO: "f", ATTO: "a",
};
const SI = {
  METRE: "m", SQUARE_METRE: "m²", CUBIC_METRE: "m³", GRAM: "g", SECOND: "s", RADIAN: "rad",
  STERADIAN: "sr", KELVIN: "K", DEGREE_CELSIUS: "°C", AMPERE: "A", CANDELA: "cd", HERTZ: "Hz",
  NEWTON: "N", PASCAL: "Pa", JOULE: "J", WATT: "W", VOLT: "V", OHM: "Ω", LUMEN: "lm", LUX: "lx",
  MOLE: "mol", COULOMB: "C", FARAD: "F", SIEMENS: "S", WEBER: "Wb", TESLA: "T", HENRY: "H",
  BECQUEREL: "Bq", GRAY: "Gy", SIEVERT: "Sv",
};
// The unit type of a measure, to find its unit among the project's.
const MEASURE = {
  IFCLENGTHMEASURE: "LENGTHUNIT", IFCPOSITIVELENGTHMEASURE: "LENGTHUNIT", IFCNONNEGATIVELENGTHMEASURE: "LENGTHUNIT",
  IFCAREAMEASURE: "AREAUNIT", IFCVOLUMEMEASURE: "VOLUMEUNIT", IFCMASSMEASURE: "MASSUNIT",
  IFCPLANEANGLEMEASURE: "PLANEANGLEUNIT", IFCPOSITIVEPLANEANGLEMEASURE: "PLANEANGLEUNIT",
  IFCTIMEMEASURE: "TIMEUNIT", IFCTHERMODYNAMICTEMPERATUREMEASURE: "THERMODYNAMICTEMPERATUREUNIT",
  IFCSOLIDANGLEMEASURE: "SOLIDANGLEUNIT", IFCELECTRICCURRENTMEASURE: "ELECTRICCURRENTUNIT",
  IFCLUMINOUSINTENSITYMEASURE: "LUMINOUSINTENSITYUNIT", IFCFREQUENCYMEASURE: "FREQUENCYUNIT",
  IFCPOWERMEASURE: "POWERUNIT", IFCENERGYMEASURE: "ENERGYUNIT", IFCPRESSUREMEASURE: "PRESSUREUNIT",
  IFCFORCEMEASURE: "FORCEUNIT", IFCELECTRICVOLTAGEMEASURE: "ELECTRICVOLTAGEUNIT",
  IFCILLUMINANCEMEASURE: "ILLUMINANCEUNIT", IFCLUMINOUSFLUXMEASURE: "LUMINOUSFLUXUNIT",
};
const QUANTITY = {
  LengthValue: "LENGTHUNIT", AreaValue: "AREAUNIT", VolumeValue: "VOLUMEUNIT",
  WeightValue: "MASSUNIT", TimeValue: "TIMEUNIT",
};

/** Reads products of one model; the units of the project are read once. */
export function describer(model) {
  let units = null;
  const cache = new Map();

  const inst = (id) => {
    let v = cache.get(id);
    if (v === undefined) {
      try {
        const i = model.instance(id);
        v = { entity: model.entityName(id), a: i.attributes ?? {} };
      } catch {
        v = { entity: "?", a: {} };
      }
      if (cache.size > 20000) cache.clear();
      cache.set(id, v);
    }
    return v;
  };
  const kind = (id, entity) => {
    try {
      return model.isKindOf(id, entity);
    } catch {
      return false; // not an entity of this schema
    }
  };
  const ref = (v) => (v && typeof v === "object" && "ref" in v ? v.ref : null);
  const refs = (v) => (Array.isArray(v) ? v.map(ref).filter((r) => r !== null) : ref(v) !== null ? [ref(v)] : []);
  const plain = (v) => (v && typeof v === "object" && "value" in v ? plain(v.value) : v);
  const str = (v) => {
    const p = plain(v);
    return typeof p === "string" ? p : p == null ? "" : String(p);
  };
  const label = (id) => {
    const i = inst(id);
    return { id, entity: i.entity, name: str(i.a.Name) || str(i.a.LongName) || "" };
  };
  const usedIn = (id) => {
    try {
      return model.usedIn(id);
    } catch {
      return [];
    }
  };

  // --- Units -----------------------------------------------------------------

  function unitSymbol(id) {
    const i = inst(id);
    const a = i.a;
    if (a.Name && typeof a.Name === "object" && "enum" in a.Name) {
      const base = SI[a.Name.enum] ?? a.Name.enum.toLowerCase();
      return (a.Prefix?.enum ? PREFIX[a.Prefix.enum] ?? "" : "") + base;
    }
    const name = str(a.Name);
    if (name) return { DEGREE: "°", degree: "°" }[name] ?? name;
    if (a.UserDefinedType) return str(a.UserDefinedType);
    return "";
  }

  function projectUnits() {
    if (units) return units;
    units = {};
    try {
      for (const project of model.instancesOf("IfcProject")) {
        const assignment = ref(inst(project).a.UnitsInContext);
        if (assignment === null) continue;
        for (const u of refs(inst(assignment).a.Units)) {
          const type = inst(u).a.UnitType;
          if (type?.enum && !(type.enum in units)) units[type.enum] = unitSymbol(u);
        }
      }
    } catch {
      // no units: values are shown bare
    }
    return units;
  }

  // --- Values ----------------------------------------------------------------

  /** A value as text, with its unit; a reference as a label. */
  function text(v, unit = "") {
    if (v === null || v === undefined) return "";
    if (Array.isArray(v)) {
      const shown = v.slice(0, 20).map((x) => text(x));
      return shown.join(", ") + (v.length > 20 ? `, … (${v.length})` : "");
    }
    if (typeof v === "number") return number(v) + (unit ? ` ${unit}` : "");
    if (typeof v === "string") return v;
    if (typeof v === "boolean") return v ? "true" : "false";
    if ("enum" in v) return { T: "true", F: "false", U: "unknown" }[v.enum] ?? v.enum;
    if ("ref" in v) {
      const l = label(v.ref);
      return `#${l.id} ${l.entity}${l.name ? ` ${l.name}` : ""}`;
    }
    if ("type" in v) {
      const u = unit || projectUnits()[MEASURE[v.type]] || "";
      return text(v.value, u);
    }
    if ("derived" in v) return "*";
    if ("binary" in v) return v.binary;
    return JSON.stringify(v);
  }

  function number(x) {
    if (!Number.isFinite(x)) return String(x);
    if (Number.isInteger(x)) return x.toLocaleString("en-US");
    return x.toLocaleString("en-US", { maximumSignificantDigits: 6 });
  }

  /** The references held by a value, for links (the first LIST). */
  function links(v) {
    const out = [];
    const walk = (x) => {
      if (out.length >= LIST || x === null || typeof x !== "object") return;
      if (Array.isArray(x)) x.forEach(walk);
      else if ("ref" in x) out.push(label(x.ref));
      else if ("value" in x) walk(x.value);
    };
    walk(v);
    return out;
  }

  /** How many references a value holds. */
  function countRefs(x) {
    if (x === null || typeof x !== "object") return 0;
    if (Array.isArray(x)) return x.reduce((n, y) => n + countRefs(y), 0);
    if ("ref" in x) return 1;
    if ("value" in x) return countRefs(x.value);
    return 0;
  }

  // --- Property and quantity sets -------------------------------------------

  function propertyRows(id, prefix, rows, depth) {
    const i = inst(id);
    const a = i.a;
    const name = prefix + str(a.Name);
    const unit = ref(a.Unit) !== null ? unitSymbol(ref(a.Unit)) : "";
    if (depth > DEPTH) return;
    if ("NominalValue" in a) rows.push([name, text(a.NominalValue, unit)]);
    else if ("EnumerationValues" in a) rows.push([name, text(a.EnumerationValues, unit)]);
    else if ("ListValues" in a) rows.push([name, text(a.ListValues, unit)]);
    else if ("UpperBoundValue" in a || "LowerBoundValue" in a) {
      const lo = text(a.LowerBoundValue, unit), hi = text(a.UpperBoundValue, unit);
      const set = "SetPointValue" in a ? text(a.SetPointValue, unit) : "";
      rows.push([name, [lo && `from ${lo}`, hi && `to ${hi}`, set && `set point ${set}`].filter(Boolean).join(" ")]);
    } else if ("DefiningValues" in a) {
      const d = Array.isArray(a.DefiningValues) ? a.DefiningValues : [];
      const v = Array.isArray(a.DefinedValues) ? a.DefinedValues : [];
      rows.push([name, d.slice(0, 20).map((x, k) => `${text(x)} → ${text(v[k])}`).join("; ")]);
    } else if ("PropertyReference" in a) rows.push([name, text(a.PropertyReference)]);
    else if ("HasProperties" in a && !("NominalValue" in a)) {
      for (const p of refs(a.HasProperties).slice(0, LIST)) propertyRows(p, `${name} / `, rows, depth + 1);
    } else if ("HasQuantities" in a) {
      for (const q of refs(a.HasQuantities).slice(0, LIST)) quantityRows(q, `${name} / `, rows, depth + 1);
    } else rows.push([name, ""]);
  }

  function quantityRows(id, prefix, rows, depth) {
    const a = inst(id).a;
    if (depth > DEPTH) return;
    if ("HasQuantities" in a) {
      for (const q of refs(a.HasQuantities).slice(0, LIST)) quantityRows(q, `${prefix}${str(a.Name)} / `, rows, depth + 1);
      return;
    }
    const key = Object.keys(a).find((k) => k.endsWith("Value") && a[k] !== null);
    const unit = ref(a.Unit) !== null ? unitSymbol(ref(a.Unit)) : projectUnits()[QUANTITY[key]] || "";
    rows.push([prefix + str(a.Name), key ? text(a[key], unit) : ""]);
  }

  /** A property set, a quantity set or a predefined set, as rows. */
  function set(id, from) {
    const i = inst(id);
    const a = i.a;
    const rows = [];
    let quantities = false;
    if ("Quantities" in a) {
      quantities = true;
      for (const q of refs(a.Quantities).slice(0, LIST * 4)) quantityRows(q, "", rows, 0);
    } else if ("HasProperties" in a) {
      for (const p of refs(a.HasProperties).slice(0, LIST * 4)) propertyRows(p, "", rows, 0);
    } else {
      // A predefined set (IfcDoorLiningProperties...): its own attributes.
      for (const [k, v] of Object.entries(a)) {
        if (["GlobalId", "OwnerHistory", "Name", "Description"].includes(k) || v === null) continue;
        rows.push([k, text(v)]);
      }
    }
    return { id, title: str(a.Name) || i.entity, entity: i.entity, quantities, from, rows };
  }

  /** The sets a relationship defines (a list in IFC4's set of sets). */
  function definitions(rel) {
    return refs(inst(rel).a.RelatingPropertyDefinition);
  }

  // --- Materials ---------------------------------------------------------------

  function material(id, lines, depth) {
    if (depth > 6) return;
    const i = inst(id);
    const a = i.a;
    const pad = depth;
    const matName = (r) => (r === null ? "" : str(inst(r).a.Name));
    if ("ForLayerSet" in a) {
      const extra = [text(a.LayerSetDirection), text(a.DirectionSense), a.OffsetFromReferenceLine != null ? `offset ${text(a.OffsetFromReferenceLine, projectUnits().LENGTHUNIT)}` : ""].filter(Boolean).join(", ");
      lines.push({ depth: pad, text: `Layer set usage${extra ? ` (${extra})` : ""}`, material: id });
      material(ref(a.ForLayerSet), lines, depth + 1);
    } else if ("MaterialLayers" in a) {
      const layers = refs(a.MaterialLayers);
      let total = 0;
      for (const l of layers) total += Number(plain(inst(l).a.LayerThickness)) || 0;
      const len = projectUnits().LENGTHUNIT || "";
      lines.push({ depth: pad, text: `${str(a.LayerSetName) || "Layer set"}: ${layers.length} layers, ${number(total)}${len ? ` ${len}` : ""}`, material: id });
      for (const l of layers.slice(0, LIST)) {
        const la = inst(l).a;
        const parts = [matName(ref(la.Material)) || "no material", text(la.LayerThickness, len)];
        if (str(la.Name)) parts.unshift(str(la.Name));
        if (la.IsVentilated?.enum === "T") parts.push("ventilated");
        lines.push({ depth: pad + 1, text: parts.filter(Boolean).join(" · "), material: l });
      }
    } else if ("ForProfileSet" in a) {
      lines.push({ depth: pad, text: "Profile set usage", material: id });
      material(ref(a.ForProfileSet), lines, depth + 1);
    } else if ("MaterialProfiles" in a) {
      lines.push({ depth: pad, text: str(a.Name) || "Profile set", material: id });
      for (const p of refs(a.MaterialProfiles).slice(0, LIST)) {
        const pa = inst(p).a;
        const profile = ref(pa.Profile);
        const parts = [str(pa.Name), matName(ref(pa.Material)) || "no material", profile !== null ? str(inst(profile).a.ProfileName) || inst(profile).entity : ""];
        lines.push({ depth: pad + 1, text: parts.filter(Boolean).join(" · "), material: p });
      }
    } else if ("MaterialConstituents" in a) {
      lines.push({ depth: pad, text: str(a.Name) || "Constituent set", material: id });
      for (const c of refs(a.MaterialConstituents).slice(0, LIST)) {
        const ca = inst(c).a;
        const fraction = plain(ca.Fraction);
        const parts = [str(ca.Name), str(ca.Category), matName(ref(ca.Material)), typeof fraction === "number" ? `${number(fraction * 100)}%` : ""];
        lines.push({ depth: pad + 1, text: parts.filter(Boolean).join(" · "), material: c });
      }
    } else if ("Materials" in a) {
      lines.push({ depth: pad, text: "Material list", material: id });
      for (const m of refs(a.Materials).slice(0, LIST)) material(m, lines, depth + 1);
    } else {
      const parts = [str(a.Name) || i.entity, str(a.Category), str(a.Description)];
      lines.push({ depth: pad, text: parts.filter(Boolean).join(" · "), material: id });
    }
  }

  // --- Classifications and documents -----------------------------------------

  function classification(id) {
    const a = inst(id).a;
    const code = str(a.Identification) || str(a.ItemReference);
    let system = "";
    let source = ref(a.ReferencedSource);
    for (let k = 0; source !== null && k < DEPTH; k++) {
      const s = inst(source).a;
      if (!("ReferencedSource" in s)) {
        system = [str(s.Name), str(s.Edition)].filter(Boolean).join(" ");
        break;
      }
      source = ref(s.ReferencedSource);
    }
    if ("NotationFacets" in a) {
      return { system: "", code: refs(a.NotationFacets).map((f) => str(inst(f).a.NotationValue)).join(", "), name: "" };
    }
    if (!code && !("ReferencedSource" in a)) {
      return { system: [str(a.Name), str(a.Edition)].filter(Boolean).join(" "), code: "", name: "" };
    }
    return { system, code, name: str(a.Name), location: str(a.Location) };
  }

  function documentOf(id) {
    const a = inst(id).a;
    return {
      name: str(a.Name) || inst(id).entity,
      code: str(a.Identification) || str(a.ItemReference) || str(a.DocumentId),
      location: str(a.Location),
      description: str(a.Description),
    };
  }

  // --- Where it is ----------------------------------------------------------------

  // The relationship holding a product inside another, and the roles of
  // the part and of the whole in it.
  const PARENT = [
    ["IfcRelAggregates", "RelatedObjects", "RelatingObject", "part of"],
    ["IfcRelNests", "RelatedObjects", "RelatingObject", "nested in"],
    ["IfcRelContainedInSpatialStructure", "RelatedElements", "RelatingStructure", "contained in"],
    ["IfcRelVoidsElement", "RelatedOpeningElement", "RelatingBuildingElement", "opening in"],
    ["IfcRelFillsElement", "RelatedBuildingElement", "RelatingOpeningElement", "fills"],
    ["IfcRelAdheresToElement", "RelatedSurfaceFeatures", "RelatingElement", "on"],
    ["IfcRelProjectsElement", "RelatedFeatureElement", "RelatingElement", "projects from"],
  ];

  function parent(id) {
    for (const rel of usedIn(id).slice(0, RELATIONS)) {
      const a = inst(rel).a;
      for (const [entity, part, whole, how] of PARENT) {
        if (part in a && whole in a && refs(a[part]).includes(id) && kind(rel, entity)) {
          const up = ref(a[whole]);
          if (up !== null) return { id: up, how };
        }
      }
    }
    return null;
  }

  function path(id) {
    const chain = [];
    const seen = new Set([id]);
    let at = parent(id);
    while (at && chain.length < DEPTH && !seen.has(at.id)) {
      seen.add(at.id);
      chain.unshift({ ...label(at.id), how: at.how });
      at = parent(at.id);
    }
    return chain;
  }

  // --- Appearance ----------------------------------------------------------------
  //
  // Where the colours of a product come from, as the geometry engine picks
  // them: the style of each representation item (IfcStyledItem, or the
  // face colours of a tessellation), then the colour of the material of the
  // element or of its type for the items with none, then the default grey.
  // Each colour comes with the chain of instances that leads to it.

  const ITEMS = 200; // representation items visited per product

  /** The colours a styled item gives, each with the way to it. */
  function styleColours(styled, chain) {
    const out = [];
    const todo = refs(inst(styled).a.Styles).map((sid) => ({ id: sid, chain: [...chain, label(styled)] }));
    let seen = 0;
    while (todo.length && seen++ < 64) {
      const { id: sid, chain: way } = todo.shift();
      const sa = inst(sid).a;
      const here = [...way, label(sid)];
      if ("SurfaceColour" in sa) {
        const c = ref(sa.SurfaceColour);
        const ca = c !== null ? inst(c).a : {};
        const ch = (n) => Number(plain(ca[n]));
        const t = Number(plain(sa.Transparency));
        out.push({
          chain: c !== null ? [...here, label(c)] : here,
          rgb: c !== null ? [ch("Red"), ch("Green"), ch("Blue")] : null,
          transparency: Number.isFinite(t) ? t : 0,
          kind: inst(sid).entity,
        });
      } else if ("CurveColour" in sa) {
        const c = ref(sa.CurveColour);
        const ca = c !== null ? inst(c).a : {};
        out.push({ chain: c !== null ? [...here, label(c)] : here, rgb: c !== null && "Red" in ca ? [Number(plain(ca.Red)), Number(plain(ca.Green)), Number(plain(ca.Blue))] : null, transparency: 0, kind: inst(sid).entity, lines: true });
      } else if ("Styles" in sa) {
        for (const x of refs(sa.Styles)) todo.push({ id: x, chain: here });
      } else if ("FillStyles" in sa) {
        for (const x of refs(sa.FillStyles)) todo.push({ id: x, chain: here });
      } else if ("Red" in sa) {
        out.push({ chain: here, rgb: [Number(plain(sa.Red)), Number(plain(sa.Green)), Number(plain(sa.Blue))], transparency: 0, kind: inst(sid).entity });
      } else {
        out.push({ chain: here, rgb: null, transparency: 0, kind: inst(sid).entity });
      }
    }
    return out;
  }

  /** The styles of the items of a representation, nested items included. */
  function itemStyles(items, chain, out, budget, depth) {
    for (const item of items) {
      if (budget.left-- <= 0 || depth > 8) return;
      const ia = inst(item).a;
      const here = [...chain, label(item)];
      let styled = false;
      for (const r of usedIn(item)) {
        const ra = inst(r).a;
        if (ref(ra.Item) === item && "Styles" in ra) {
          styled = true;
          for (const c of styleColours(r, here)) out.push({ ...c, source: "item" });
        } else if ("Colours" in ra && ref(ra.MappedTo) === item) {
          styled = true;
          const list = ref(ra.Colours);
          const n = list !== null ? (inst(list).a.ColourList ?? []).length : 0;
          out.push({ chain: [...here, label(r), ...(list !== null ? [label(list)] : [])], rgb: list !== null ? (inst(list).a.ColourList ?? [])[0]?.map((x) => Number(plain(x))) ?? null : null, transparency: Number.isFinite(Number(plain(ra.Opacity))) && ra.Opacity != null ? 1 - Number(plain(ra.Opacity)) : 0, kind: `${n} face colours`, source: "item" });
        }
      }
      if (!styled) out.push({ chain: here, rgb: null, unstyled: true, source: "item" });
      // Items inside: a mapped representation, the operands of a Boolean,
      // the tree of a CSG solid.
      const inner = [];
      const map = ref(ia.MappingSource);
      if (map !== null) {
        const rep = ref(inst(map).a.MappedRepresentation);
        if (rep !== null) itemStyles(refs(inst(rep).a.Items), [...here, label(map), label(rep)], out, budget, depth + 1);
      }
      for (const k of ["FirstOperand", "SecondOperand", "TreeRootExpression"]) {
        const x = ref(ia[k]);
        if (x !== null) inner.push(x);
      }
      if (inner.length) itemStyles(inner, here, out, budget, depth + 1);
    }
  }

  /** The IfcMaterial instances of a material definition, for their colours. */
  function leafMaterials(id, out, depth) {
    if (depth > 6 || out.length > 20) return;
    const i = inst(id);
    const a = i.a;
    if (kind(id, "IfcMaterial")) {
      out.push(id);
      return;
    }
    for (const k of ["ForLayerSet", "ForProfileSet", "ForProfileEndSet", "Material"]) {
      const x = ref(a[k]);
      if (x !== null) leafMaterials(x, out, depth + 1);
    }
    for (const k of ["MaterialLayers", "MaterialProfiles", "MaterialConstituents", "Materials"]) {
      for (const x of refs(a[k]).slice(0, LIST)) leafMaterials(x, out, depth + 1);
    }
  }

  function materialStyles(materialIds, out) {
    for (const m of materialIds) {
      let found = false;
      for (const r of usedIn(m)) {
        const ra = inst(r).a;
        if (ref(ra.RepresentedMaterial) !== m) continue;
        for (const rep of refs(ra.Representations)) {
          for (const si of refs(inst(rep).a.Items)) {
            if (!("Styles" in inst(si).a)) continue;
            found = true;
            for (const c of styleColours(si, [label(m), label(r), label(rep)])) out.push({ ...c, source: "material" });
          }
        }
      }
      if (!found) {
        // As the engine draws it: the surface style named as the material,
        // when every style of that name gives one colour (not IFC: some
        // exports keep a material's style without linking it).
        const named = styleNamed(str(inst(m).a.Name));
        if (named) for (const c of styleColours(named, [label(m)])) out.push({ ...c, source: "material", byName: true });
        else out.push({ chain: [label(m)], rgb: null, unstyled: true, source: "material" });
      }
    }
  }

  /** Surface styles by trimmed, lower-case name, read once. */
  let stylesByName = null;
  function styleNamed(name) {
    const key = String(name ?? "").trim().toLowerCase();
    if (!key) return null;
    if (!stylesByName) {
      stylesByName = new Map();
      for (const sid of model.instancesOf("IfcSurfaceStyle")) {
        const k = String(str(inst(sid).a.Name) ?? "").trim().toLowerCase();
        if (!k) continue;
        if (!stylesByName.has(k)) stylesByName.set(k, []);
        stylesByName.get(k).push(sid);
      }
    }
    const all = stylesByName.get(key);
    if (!all) return null;
    const look = (sid) => JSON.stringify(styleColours(sid, []).filter((c) => !c.lines).map((c) => [c.rgb, c.transparency])[0] ?? null);
    const first = look(all[0]);
    return first !== "null" && all.every((sid) => look(sid) === first) ? all[0] : null;
  }

  function appearance(id, materialRoots) {
    const shape = ref(inst(id).a.Representation);
    const reps = shape !== null ? refs(inst(shape).a.Representations) : [];
    // The body, as the engine draws it: "Body", else every representation.
    const body = reps.filter((r) => str(inst(r).a.RepresentationIdentifier) === "Body");
    const out = [];
    const budget = { left: ITEMS };
    for (const rep of body.length ? body : reps) {
      itemStyles(refs(inst(rep).a.Items), [label(shape), label(rep)], out, budget, 0);
    }
    const leaves = [];
    for (const m of materialRoots) leafMaterials(m.id, leaves, 0);
    const materials = [];
    materialStyles([...new Set(leaves)], materials);
    const itemColours = out.filter((c) => c.rgb);
    const unstyled = out.filter((c) => c.unstyled).length;
    const materialColours = materials.filter((c) => c.rgb);
    let drawn;
    if (!out.length) drawn = "No geometry in a body representation.";
    else if (itemColours.length && !unstyled) drawn = "The viewer draws the items' own styles; a material colour would apply only to items without one.";
    else if (itemColours.length) drawn = `The viewer draws the items' own styles, and ${materialColours.length ? "the material's colour" : "its default grey"} for the ${unstyled} item${unstyled === 1 ? "" : "s"} without one.`;
    else if (materialColours.length) drawn = "No item has a style: the viewer draws the material's colour.";
    else drawn = "No colour in the file for this product: the viewer draws its default grey.";
    return { items: out.filter((c) => !c.unstyled || out.length <= 20), materials, drawn, partial: budget.left < 0 };
  }

  // --- Everything ------------------------------------------------------------------

  function describe(id) {
    const self = inst(id);
    const a = self.a;
    const info = {
      id,
      entity: self.entity,
      attributes: Object.entries(a).map(([k, v]) => ({ name: k, text: text(v), links: links(v), count: countRefs(v) })),
      type: null,
      sets: [],
      materials: [],
      classifications: [],
      documents: [],
      path: path(id),
      relations: [],
      moreRelations: 0,
    };

    const referrers = usedIn(id);
    info.moreRelations = Math.max(0, referrers.length - RELATIONS);
    const typeSets = [];
    const own = { materials: [], classifications: [], documents: [] };
    const ownMaterialRoots = [];
    const typeMaterialRoots = [];

    const associations = (rels, from, into) => {
      for (const rel of rels) {
        const r = inst(rel).a;
        if ("RelatingMaterial" in r) {
          const m = ref(r.RelatingMaterial);
          if (m !== null) {
            (from === "type" ? typeMaterialRoots : ownMaterialRoots).push({ id: m });
            const lines = [];
            material(m, lines, 0);
            into.materials.push({ from, lines });
          }
        } else if ("RelatingClassification" in r) {
          const c = ref(r.RelatingClassification);
          if (c !== null) into.classifications.push({ from, id: c, ...classification(c) });
        } else if ("RelatingDocument" in r) {
          const d = ref(r.RelatingDocument);
          if (d !== null) into.documents.push({ from, id: d, ...documentOf(d) });
        }
      }
    };

    for (const rel of referrers.slice(0, RELATIONS)) {
      const r = inst(rel).a;
      if ("RelatingType" in r && refs(r.RelatedObjects).includes(id)) {
        const t = ref(r.RelatingType);
        if (t !== null) {
          const ta = inst(t).a;
          info.type = { ...label(t), attributes: Object.entries(ta).map(([k, v]) => ({ name: k, text: text(v) })).filter((x) => x.text && !["HasPropertySets", "RepresentationMaps", "OwnerHistory"].includes(x.name)) };
          for (const s of refs(ta.HasPropertySets).slice(0, LIST)) typeSets.push(set(s, "type"));
          const typeAssoc = usedIn(t).slice(0, RELATIONS).filter((x) => kind(x, "IfcRelAssociates") && refs(inst(x).a.RelatedObjects).includes(t));
          associations(typeAssoc, "type", info);
        }
      } else if ("RelatingPropertyDefinition" in r && refs(r.RelatedObjects).includes(id)) {
        for (const s of definitions(rel).slice(0, LIST)) info.sets.push(set(s, "element"));
      } else if (kind(rel, "IfcRelAssociates") && refs(r.RelatedObjects).includes(id)) {
        associations([rel], "element", own);
      }
    }
    // A type opened on its own: the sets it holds.
    if (!info.sets.length && "HasPropertySets" in a) {
      for (const s of refs(a.HasPropertySets).slice(0, LIST)) info.sets.push(set(s, "element"));
    }
    // The element's own sets first, then its type's not overridden by them.
    const names = new Set(info.sets.map((s) => s.title));
    info.sets.push(...typeSets.filter((s) => !names.has(s.title)));
    // Materials of the element replace the type's (IFC: the occurrence wins).
    if (own.materials.length) info.materials = own.materials;
    if ("Representation" in a) info.appearance = appearance(id, ownMaterialRoots.length ? ownMaterialRoots : typeMaterialRoots);
    // A material, or a set of materials, opened on its own: its structure.
    if (!info.materials.length && (kind(id, "IfcMaterial") || ["ForLayerSet", "MaterialLayers", "ForProfileSet", "MaterialProfiles", "MaterialConstituents", "Materials"].some((k) => k in a))) {
      const lines = [];
      material(id, lines, 0);
      info.materials.push({ from: "element", lines: lines.map((l) => (l.material === id ? { ...l, material: undefined } : l)) });
    }
    info.classifications = [...own.classifications, ...info.classifications];
    info.documents = [...own.documents, ...info.documents];

    const used = new Map();
    referrers.slice(0, GATHER).forEach((rel, n) => {
      const ri = inst(rel);
      const roles = [];
      const others = [];
      for (const [name, v] of Object.entries(ri.a)) {
        if (name === "OwnerHistory") continue;
        const rs = refs(v);
        if (rs.includes(id)) roles.push(name);
        else if (rs.length) others.push({ role: name, count: rs.length, ids: rs.slice(0, LIST) });
      }
      if (n < RELATIONS) {
        info.relations.push({
          id: rel,
          entity: ri.entity,
          name: str(ri.a.Name),
          roles,
          others: others.map((o) => ({ role: o.role, count: o.count, items: o.ids.map(label) })),
        });
      }
      // What this instance holds, groups, defines or is assigned: the other
      // side of the relationships where it is the relating one, gathered
      // (labels only for the items shown).
      if (roles.some((r) => r.startsWith("Relating"))) {
        for (const o of others) {
          if (o.role.startsWith("Relating")) continue;
          const key = `${ri.entity}.${o.role}`;
          let g = used.get(key);
          if (!g) used.set(key, (g = { entity: ri.entity, role: o.role, count: 0, items: [] }));
          g.count += o.count;
          for (const item of o.ids) if (g.items.length < LIST) g.items.push(label(item));
        }
      }
    });
    info.usedBy = [...used.values()];
    info.usedByPartial = referrers.length > GATHER;
    return info;
  }

  // --- The spatial structure ------------------------------------------------
  //
  // A tree for the panel: the projects, then under each object what
  // decomposes it (IfcRelAggregates: sites, buildings, storeys, spaces,
  // parts) and, under a spatial element, what it contains
  // (IfcRelContainedInSpatialStructure).

  /** What is directly under `id` in the tree. */
  function under(id) {
    const out = [];
    for (const rel of usedIn(id)) {
      const a = inst(rel).a;
      if ("RelatingObject" in a && ref(a.RelatingObject) === id && kind(rel, "IfcRelAggregates")) {
        out.push(...refs(a.RelatedObjects));
      } else if ("RelatingStructure" in a && ref(a.RelatingStructure) === id && kind(rel, "IfcRelContainedInSpatialStructure")) {
        out.push(...refs(a.RelatedElements));
      }
    }
    return [...new Set(out)];
  }

  /** The nodes under `id` (null: the projects), spatial elements first. */
  function children(id) {
    let ids;
    try {
      ids = id === null ? model.instancesOf("IfcProject") : under(id);
    } catch {
      ids = [];
    }
    const nodes = ids.slice(0, CHILDREN).map((c) => {
      const spatial = kind(c, "IfcSpatialStructureElement") || kind(c, "IfcSpatialElement") || kind(c, "IfcProject");
      const a = inst(c).a;
      const elevation = plain(a.Elevation);
      return {
        ...label(c),
        spatial,
        elevation: typeof elevation === "number" ? elevation : null,
        // Opens when something is under it (parts, for an element).
        open: under(c).length > 0,
      };
    });
    nodes.sort((x, y) =>
      x.spatial !== y.spatial
        ? (x.spatial ? -1 : 1)
        : x.spatial
          ? (x.elevation ?? 0) - (y.elevation ?? 0) || x.name.localeCompare(y.name, "en", { numeric: true })
          : x.entity.localeCompare(y.entity) || x.name.localeCompare(y.name, "en", { numeric: true }),
    );
    return { nodes, more: Math.max(0, ids.length - CHILDREN) };
  }

  /** Every object under the given ones, at any depth, and themselves. */
  function subtree(ids) {
    const out = new Set();
    const stack = [...ids];
    while (stack.length && out.size < SUBTREE) {
      const id = stack.pop();
      if (out.has(id)) continue;
      out.add(id);
      stack.push(...under(id));
    }
    return [...out];
  }

  return { describe, children, subtree };
}
