// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

/** A value in the JSON form of the C API (see ifcforge.h). */
export type IfcValue =
  | null
  | number
  | string
  | IfcValue[]
  | { ref: number }
  | { enum: string }
  | { type: string; value: IfcValue }
  | { binary: string; bits: number }
  | { derived: true }
  | { constant: string }
  | { value_ref: number }
  | { constant_value: string };

/** Receives the stage, work done, total (0 when unknown) and a detail. */
export type IfcProgress = (stage: string, done: number, total: number, detail: string) => void;

export const STEP: 0;
export const IFCXML: 1;
export const IFCZIP: 2;
export const IFCZIP_XML: 3;
/** IFC5 (IFCX, alpha); migrate to IFC4.3 first. */
export const IFCX: 4;
export type IfcFormat = 0 | 1 | 2 | 3;
export const GEOMETRY_GLB: 0;
export const GEOMETRY_OBJ: 1;
export type GeometryFormat = 0 | 1;

/** Options of the geometry functions; absent fields keep the defaults. */
export interface GeometryOptions {
  /** "map" (when georeferenced, the default) or "project". */
  coordinates?: "map" | "project";
  /** Chord tolerance of curved geometry, metres (default 0.001). */
  tolerance?: number;
  /** Angle tolerance of curved geometry, radians (default 0.2). */
  angle?: number;
  /** Whether openings are cut (default true). */
  openings?: boolean;
  /** Whether spaces and spatial zones are included (default false). */
  spaces?: boolean;
  /** The folder image textures are read from (where a file system exists). */
  textureDir?: string;
}

export interface ShapePiece {
  /** The representation item. */
  item: number;
  color: [number, number, number, number] | null;
  /** The IfcSurfaceTexture drawn on the piece (see Model.texture). */
  texture: number | null;
  /** x, y, z, ... in product coordinates, metres. */
  positions: number[];
  /** s, t, ... per position (t up), when textured. */
  uv?: number[];
  /** Triangles: i, j, k, ... */
  indices: number[];
}

export interface Shape {
  product: number;
  /** Product to result coordinates, 16 numbers by column (null when it failed). */
  placement: number[] | null;
  pieces: ShapePiece[];
  errors: { instance: number | null; message: string }[];
}

/** A product's shape from streamGeometry. */
export interface StreamedShape {
  product: number;
  /** Product to output coordinates, by column. */
  placement: Float64Array;
  pieces: {
    item: number;
    color: [number, number, number, number] | null;
    /** The IfcSurfaceTexture drawn on the piece (see Model.texture). */
    texture: number | null;
    /** x, y, z, ... in product coordinates, metres. */
    positions: Float32Array;
    /** s, t, ... per position (t up), when textured. */
    uv: Float32Array | null;
    /** Whether the image repeats along s and t, when textured. */
    repeat?: [boolean, boolean];
    indices: Uint32Array;
  }[];
  errors: { instance: number | null; message: string }[];
}

/** A parser of the binary geometry stream of ifc_model_geometry_stream. */
export function geometryParser(onShape: (shape: StreamedShape) => void): {
  push(chunk: Uint8Array): void;
  end(): void;
};

export interface Location {
  units: { length: number; lengthName: string; angle: number; angleName: string };
  coordinates: "map" | "project";
  frame: number[];
  world: number[];
  georeference: {
    method: string;
    source: number | null;
    crs: Record<string, unknown> | null;
    eastings: number;
    northings: number;
    orthogonalHeight: number;
    rotation: number;
    scale: number;
    factors: [number, number, number];
    toMap: number[] | null;
    notes: string[];
  } | null;
  site: { site: number; latitude: number | null; longitude: number | null; elevation: number | null } | null;
  trueNorth: [number, number] | null;
}

export class IfcError extends Error {
  /** One of the IFC_ERR_* codes. */
  code: number;
  /** io, read, schema, not found, decode, value, evaluation, argument, internal. */
  kind: string;
}

export function ref(id: number): { ref: number };
export function enumItem(item: string): { enum: string };
export function typed(type: string, value: IfcValue): { type: string; value: IfcValue };

export interface AttributeInfo {
  name: string;
  entity: string;
  kind: "explicit" | "derived" | "inverse";
  index: number | null;
  type: string;
  optional: boolean;
}

/** Where models put what exceeds their memory budget (see openSpill). */
export interface SpillDevice {
  /** Writes `bytes` at `offset`. */
  write(offset: number, bytes: Uint8Array): void;
  /** Fills `bytes` with what was written at `offset`. */
  read(offset: number, bytes: Uint8Array): void;
}

/** A spill device backed by a file; `close` removes it. */
export interface SpillFile extends SpillDevice {
  close(): void | Promise<void>;
}

/**
 * A spill device: an OPFS file in a browser worker (synchronous access
 * handles exist in dedicated workers only), a temporary file in Node.
 */
export function openSpill(name?: string): Promise<SpillFile>;

/** Something to read a file from, a slice at a time. */
export interface IfcReader {
  readonly size: number;
  read(offset: number, length: number): Uint8Array;
  close?(): void;
}

/**
 * What `open` and `detectSchema` read: bytes, a File or Blob (read a
 * slice at a time with FileReaderSync, so in a worker), a path (Node) or
 * a reader.
 */
export type IfcSource = Uint8Array | ArrayBuffer | Blob | string | URL | IfcReader;

export interface Schemas {
  /** Gives the EXPRESS text of registered schema `id` (see detectSchema). */
  addText(id: string, express: string | Uint8Array): void;
  /** The spill device of the models opened or created from now on (null: none). */
  setSpill(device: SpillDevice | null): void;
  free(): void;
}

export interface EntityInfo {
  name: string;
  abstract: boolean;
  supertypes: string[];
  subtypes: string[];
  attributes: AttributeInfo[];
  where_rules: string[];
  unique_rules: { label: string; attributes: string[] }[];
}

export type TypeInfo =
  | { name: string; kind: "defined"; underlying: string; where_rules: string[] }
  | { name: string; kind: "enumeration"; items: string[]; where_rules: string[] }
  | { name: string; kind: "select"; members: string[]; where_rules: string[] };

export interface Model {
  readonly info: {
    schema: string;
    format: string;
    instances: number;
    header: { name: string; params: IfcValue[] }[];
    sections: { name: string | null; schemas: string[] }[];
    reading_errors: number;
    reading_warnings: number;
    transcoding_errors: number;
    read_only: boolean;
    in_transaction: boolean;
  };
  readonly schema: string;
  readonly count: number;
  setHeader(records: { name: string; params: IfcValue[] }[]): void;
  ids(): number[];
  instancesOf(entity: string, subtypes?: boolean): number[];
  contains(id: number): boolean;
  entityName(id: number): string;
  isKindOf(id: number, entity: string): boolean;
  attributes(entity: string): AttributeInfo[];
  instance(id: number): { id: number; type: string; attributes: Record<string, IfcValue> };
  /** Any attribute: explicit, derived or inverse (`ENTITY.name` allowed). */
  get(id: number, attribute: string): IfcValue;
  /** Sets an explicit attribute (null unsets it), checked against the schema. */
  set(id: number, attribute: string, value: IfcValue): void;
  unset(id: number, attribute: string): void;
  create(entity: string, attributes?: Record<string, IfcValue>): number;
  /** Deletes an instance and removes every reference to it. */
  delete(id: number): void;
  /** Aggregate attributes, element by element (indices from 0). */
  aggregateLength(id: number, attribute: string): number;
  aggregateGet(id: number, attribute: string, index: number): IfcValue;
  aggregateAdd(id: number, attribute: string, value: IfcValue): void;
  aggregateInsert(id: number, attribute: string, index: number, value: IfcValue): void;
  aggregateSet(id: number, attribute: string, index: number, value: IfcValue): void;
  aggregateRemove(id: number, attribute: string, index: number): void;
  /** True refuses every change. */
  readOnly: boolean;
  /** Changes from begin() are kept by commit() or undone by rollback(). */
  begin(): void;
  commit(): void;
  rollback(): void;
  usedIn(id: number, role?: string): number[];
  validate(options?: { rules?: boolean; maxItems?: number; progress?: IfcProgress }): any;
  /** Checks one instance: values, WHERE rules, inverse cardinalities. */
  validateInstance(id: number, options?: { maxItems?: number }): any;
  /**
   * The model migrated to another schema version ("IFC2X3", "IFC4",
   * "IFC4X3" or a registry id), with the report of every change. This
   * model is unchanged.
   */
  migrate(
    target: string,
    options?: { tables?: boolean; memoryBudget?: number; validate?: boolean; progress?: IfcProgress },
  ): { model: Model; report: MigrationReport; html: string };
  /** The schema as data. */
  schemaInfo(): {
    name: string;
    entities: string[];
    types: string[];
    global_rules: { name: string; entities: string[]; where_rules: string[] }[];
  };
  entityInfo(entity: string): EntityInfo;
  typeInfo(name: string): TypeInfo;
  /** Streams the model to `sink`, a piece at a time; progress counts instances written. */
  writeTo(format: IfcFormat, sink: (chunk: Uint8Array) => void, options?: { progress?: IfcProgress }): void;
  /** The model as a Blob, built a piece at a time. */
  toBlob(format?: IfcFormat, options?: { progress?: IfcProgress }): Blob;
  /** The model as bytes, held whole in memory (prefer writeTo or toBlob). */
  toBytes(format?: IfcFormat): Uint8Array;
  /** The shapes of products (every product without ids). */
  geometry(ids?: Iterable<number> | null, options?: GeometryOptions | null): Shape[];
  /** Units, georeferencing, site and the frame of the results. */
  location(options?: GeometryOptions | null): Location;
  /** Authoring operations on this model (docs/authoring.md); lengths in metres. */
  readonly author: Author;
  /** The shape of a product as one triangle mesh, metres, in the coordinates the options ask for. */
  mesh(product: number, options?: GeometryOptions | null): MeshResult;
  /** The image of a texture (an IfcSurfaceTexture id): PNG or JPEG bytes. */
  texture(id: number, options?: GeometryOptions | null): Uint8Array;
  /** Streams every product's geometry as GLB or OBJ; progress counts products. */
  writeGeometryTo(
    format: GeometryFormat,
    sink: (chunk: Uint8Array) => void,
    options?: GeometryOptions & { progress?: IfcProgress },
  ): void;
  /** Calls onShape with each product's shape as it is meshed, one product at a time. */
  streamGeometry(onShape: (shape: StreamedShape) => void, options?: GeometryOptions & { progress?: IfcProgress }): void;
  /** Every product's geometry as GLB or OBJ bytes. */
  geometryBytes(format?: GeometryFormat, options?: GeometryOptions & { progress?: IfcProgress }): Uint8Array;
  /** Writes the model to a file (Node only). */
  save(path: string, format?: IfcFormat, options?: { progress?: IfcProgress }): void;
  free(): void;
}

/** One change of a migration, by entity and attribute. */
export interface MigrationChange {
  /** "entity_dropped", "attribute_renamed", "type_changed", "enum_replaced"... */
  kind: string;
  /** Whether information is lost. */
  loss: boolean;
  entity: string;
  attribute?: string;
  from?: string;
  to?: string;
  /** Occurrences in the model (0 in a preview). */
  count: number;
  /** The first instance ids where it happened. */
  examples: number[];
  /** The step of the migration (0 for the first generation crossed). */
  step: number;
  explanation: string;
}

/** The report of a migration. */
export interface MigrationReport {
  source_schema: string;
  target_schema: string;
  verdict: "unchanged" | "lossless" | "lossy";
  /** Occurrences of changes that lose information. */
  losses: number;
  /** Occurrences of changes that leave the result invalid. */
  invalidating: number;
  steps: {
    from: string;
    to: string;
    table: string | null;
    instances_read: number;
    instances_written: number;
    instances_created: number;
    instances_dropped: number;
  }[];
  changes: MigrationChange[];
  /** With `validate: true`. */
  validation: {
    valid: boolean;
    errors: number;
    warnings: number;
    rules_violated: number;
    rules_not_evaluable: number;
    problems: string[];
  } | null;
  context: [string, string][];
}

/** A triangle mesh: x, y, z per vertex (metres), three indices per triangle. */
export interface TriangleMesh {
  positions: ArrayLike<number>;
  indices: ArrayLike<number>;
}

export interface MeshResult {
  positions: number[];
  indices: number[];
  /** Every edge shared by two triangles. */
  closed: boolean;
  /** Cubic metres, when closed. */
  volume: number | null;
  area: number;
}

/** A placement: relative to the container (or `relativeTo`), or absolute. */
export interface PlacementArgs {
  location?: [number, number, number];
  axis?: [number, number, number];
  refDirection?: [number, number, number];
  relativeTo?: number;
  absolute?: boolean;
}

export interface ProfileArgs {
  rectangle?: [number, number];
  circle?: number;
  /** The centre of a rectangle or a circle. */
  center?: [number, number];
  /** A closed curve of the plane (polyline, circle, nurbsCurve, compositeCurve). */
  curve?: number;
  polygon?: [number, number][];
  holes?: [number, number][][];
  name?: string;
}

export interface ElementIds {
  element: number;
  placement: number;
  shape: number | null;
  relation: number | null;
  notes: string[];
}

/** Authoring operations (docs/authoring.md). Each returns the ids it created. */
/** What a geometry operation created; `notes` when the schema lacked an entity and a near one was written. */
export interface ItemResult {
  item: number;
  notes?: string[];
}

/** A uniform scale about `center`, then a rotation (degrees), then a translation, metres. */
export interface MotionArgs {
  scale?: number;
  center?: [number, number, number];
  rotate?: { axis?: [number, number, number]; angle: number; center?: [number, number, number] };
  translate?: [number, number, number];
}

/** Measures of an item, metres, in its own coordinates. */
export interface Measures {
  closed: boolean;
  volume: number | null;
  area: number;
  bounds: { min: [number, number, number]; max: [number, number, number] } | null;
  centroid: [number, number, number] | null;
  triangles: number;
}

export interface Author {
  run(op: string, args?: object): Record<string, unknown>;
  project(args?: { name?: string; unit?: "m" | "mm" | "cm" | "ft" | "in"; site?: string; building?: string; storeys?: { name: string; elevation?: number }[] }): {
    project: number; units: number; context: number; body: number; site: number | null; building: number | null; storeys: number[]; ownerHistory: number | null;
  };
  spatial(args: { entity: string; parent: number; name?: string; longName?: string; elevation?: number; placement?: PlacementArgs; items?: number[]; predefinedType?: string }): { element: number };
  extrusion(args: { profile: ProfileArgs; depth: number; position?: PlacementArgs; direction?: [number, number, number] }): { item: number };
  mesh(args: TriangleMesh & { closed?: boolean }): { item: number };
  element(args: { entity: string; name?: string; description?: string; objectType?: string; predefinedType?: string; container?: number; placement?: PlacementArgs; items?: number[] }): ElementIds;
  opening(args: { host: number; items: number[]; name?: string; placement?: PlacementArgs }): ElementIds;
  fill(opening: number, element: number): { relation: number };
  color(args: { items: number[]; color: [number, number, number]; transparency?: number; name?: string }): { styles: number[] };
  properties(args: { objects: number[]; name: string; properties: Record<string, boolean | number | string | null | { type: string; value: unknown }> }): { set: number; relation: number };
  georeference(args: { crs: string | number; latitude: number; longitude: number; height?: number; trueNorth?: number }): {
    crs: number; conversion: number; eastings: number; northings: number; xAxisAbscissa: number; xAxisOrdinate: number; scale: number;
  };
  // Geometry from primitives (docs/authoring.md#geometry-from-primitives). Each returns {item}.
  box(args: { size: [number, number, number]; position?: PlacementArgs }): ItemResult;
  cylinder(args: { radius: number; height: number; position?: PlacementArgs }): ItemResult;
  cone(args: { radius: number; height: number; position?: PlacementArgs }): ItemResult;
  sphere(args: { radius: number; position?: PlacementArgs }): ItemResult;
  pyramid(args: { size: [number, number]; height: number; position?: PlacementArgs }): ItemResult;
  revolution(args: { profile: ProfileArgs; axis: { location?: [number, number]; direction: [number, number] }; angle?: number; position?: PlacementArgs }): ItemResult;
  sweep(args: { profile: ProfileArgs; path: number; fixedReference?: [number, number, number]; position?: PlacementArgs }): ItemResult;
  pipe(args: { path: number; radius: number; innerRadius?: number }): ItemResult;
  polyline(args: { points: number[][]; closed?: boolean }): ItemResult;
  circle(args: { radius: number; center?: number[]; normal?: [number, number, number]; start?: number; end?: number }): ItemResult;
  nurbsCurve(args: { degree: number; points: number[][]; knots?: number[]; weights?: number[] }): ItemResult;
  compositeCurve(args: { segments: number[] }): ItemResult;
  nurbsSurface(args: { degree: [number, number]; points: [number, number, number][][]; knotsU?: number[]; knotsV?: number[]; weights?: number[][] }): ItemResult;
  brep(args: { faces: { outer: [number, number, number][]; holes?: [number, number, number][][] }[]; closed?: boolean }): ItemResult;
  advancedBrep(args: { faces: number[] }): ItemResult;
  transform(args: { item: number } & MotionArgs): ItemResult;
  boolean(args: { op: "difference" | "union" | "intersection"; first: number; second: number }): ItemResult;
  halfSpace(args: { location: [number, number, number]; normal: [number, number, number] }): ItemResult;
  clip(args: { item: number; location: [number, number, number]; normal: [number, number, number] }): ItemResult & { halfSpace: number };
  instance(args: { items?: number[]; map?: number } & MotionArgs): ItemResult & { map: number };
  tessellate(args: { item: number; brep?: boolean }): ItemResult;
  measure(args: { item: number }): Measures;
  itemMesh(args: { item: number }): Measures & { positions: number[]; indices: number[] };
}

/** Coordinate reference systems of the EPSG Dataset (docs/crs.md). */
export interface CrsFunctions {
  info(crs: string | number): Record<string, unknown>;
  find(latitude: number, longitude: number, options?: { allUnits?: boolean; limit?: number }): {
    total: number; crs: { code: number; id: string; name: string; area: string }[]; utm: { code: number; id: string; name: string } | null;
  };
  toLatLon(crs: string | number, easting: number, northing: number): { latitude: number; longitude: number; transformation: number | null; accuracy: number | null; transformed: boolean };
  toMap(crs: string | number, latitude: number, longitude: number): {
    easting: number; northing: number; transformation: number | null; accuracy: number | null; transformed: boolean; convergence: number | null; scaleFactor: number | null;
  };
  mapConversion(crs: string | number, latitude: number, longitude: number, options?: { height?: number; trueNorth?: number; unit?: string | number }): Record<string, unknown>;
}

export interface Ifcforge {
  readonly version: string;
  registry(): { id: string; file_schema: string[]; release: string; status: string; file: string; url: string; sha256: string }[];
  /** The registry id of the schema a file declares (inside ifcZIP too). */
  detectSchema(source: IfcSource): string;
  schemas(): Schemas;
  /** Opens STEP, ifcXML or ifcZIP from any source (files are read a slice at a time). */
  open(source: IfcSource, schemas: Schemas, options?: { strict?: boolean; memoryBudget?: number; progress?: IfcProgress }): Model;
  /** IFC5 (IFCX) files as layers of one model (IFC4.3), the first the weakest. */
  openLayers(sources: IfcSource[], schemas: Schemas, options?: { strict?: boolean; memoryBudget?: number; progress?: IfcProgress }): Model;
  /** An empty model of `schema` ("IFC4X3_ADD2", "IFC4"...). */
  create(schemas: Schemas, schema: string, options?: { memoryBudget?: number }): Model;
  /** What migrating a model of schema `source` to `target` changes, from the schemas alone. */
  migrationPreview(schemas: Schemas, source: string, target: string, options?: { tables?: boolean }): MigrationChange[];
  /** `a op b` of two triangle meshes. */
  meshBoolean(a: TriangleMesh, b: TriangleMesh, op?: "difference" | "union" | "intersection"): MeshResult;
  /** Coordinate reference systems of the EPSG Dataset. */
  readonly crs: CrsFunctions;
}

/** Loads the WebAssembly module (bytes or URL; default: ifcforge.wasm next to the module). */
export function load(source?: Uint8Array | ArrayBuffer | string | URL): Promise<Ifcforge>;
