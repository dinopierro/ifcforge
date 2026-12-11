# Authoring models

Next to the low-level editing every binding has (create an instance, set an attribute, see [Python](python.md#changing-a-model), [.NET](dotnet.md#changing-a-model), [JavaScript](javascript.md#changing-a-model)), ifcforge has high-level authoring operations: one call creates the project structure, an extruded solid, a wall with its placement, shape and containment, an opening, a colour, a property set or the georeferencing. Mesh Booleans and the coordinate reference systems of the EPSG Dataset are available in the same way.

The same operations work on IFC2X3, IFC4 and IFC4.3 models. What differs between versions is read from the schema, never from the version's name. For example, a triangle mesh becomes an `IfcTriangulatedFaceSet` where the schema has one, and an `IfcFacetedBrep` in IFC2X3. Colours go through an `IfcPresentationStyleAssignment` where `IfcStyledItem` needs one.

Rules for every operation:

- **Lengths are in metres**, like every ifcforge result, and are written in the project's length unit.
- **Directions** are vectors with no unit.
- **Angles** are in degrees.
- Each operation returns the ids of the instances it created.

## An example

Python:

```python
import ifcforge

schemas = ifcforge.Schemas("schemas")
with ifcforge.Model.new(schemas, "IFC4X3") as model:
    a = model.author
    ids = a.project(name="House", unit="mm",
                    storeys=[{"name": "Ground floor", "elevation": 0},
                             {"name": "First floor", "elevation": 3}])
    ground = ids["storeys"][0]

    # A wall of 5 x 0.3 x 3 m, with a 1 x 2 m opening and a window in it.
    body = a.extrusion(profile={"rectangle": [5, 0.3]}, depth=3)
    wall = a.element(entity="IfcWall", name="South wall", container=ground,
                     items=[body["item"]], predefined_type="SOLIDWALL")
    hole = a.extrusion(profile={"rectangle": [1, 0.5]}, depth=2)
    opening = a.opening(host=wall["element"], items=[hole["item"]],
                        placement={"location": [1, 0, 0.9]})
    window = a.element(entity="IfcWindow", name="W1", container=ground)
    a.fill(opening["element"], window["element"])

    a.color(items=[body["item"]], color=[0.85, 0.8, 0.7])
    a.properties([wall["element"]], "Pset_WallCommon", {
        "IsExternal": True,
        "Reference": {"type": "IfcIdentifier", "value": "W-01"},
        "ThermalTransmittance": {"type": "IfcThermalTransmittanceMeasure", "value": 0.28},
    })
    a.georeference(crs="EPSG:25832", latitude=45.0703, longitude=7.6869, height=239, true_north=12)

    assert model.validate()["valid"]
    model.save("house.ifc")
```

JavaScript (keys in camelCase):

```js
const model = ifc.create(schemas, "IFC4X3_ADD2");
const a = model.author;
const { storeys } = a.project({ name: "House", unit: "mm" });
const body = a.extrusion({ profile: { rectangle: [5, 0.3] }, depth: 3 });
const wall = a.element({ entity: "IfcWall", container: storeys[0], items: [body.item], predefinedType: "SOLIDWALL" });
a.georeference({ crs: 25832, latitude: 45.0703, longitude: 7.6869, trueNorth: 12 });
```

.NET (any object, its names in camelCase, or a `JsonNode`):

```csharp
using var model = Model.New(schemas, "IFC4X3_ADD2");
var a = model.Author;
var ids = a.Project(new { Name = "House", Unit = "mm" });
var body = a.Extrusion(new { Profile = new { Rectangle = new[] { 5.0, 0.3 } }, Depth = 3.0 });
var wall = a.Element(new { Entity = "IfcWall", Items = new[] { (ulong)body["item"]! }, PredefinedType = "SOLIDWALL" });
a.Georeference(new { Crs = "EPSG:25832", Latitude = 45.0703, Longitude = 7.6869, TrueNorth = 12.0 });
```

C:

```c
char *r = ifc_model_author_json(model, "project", "{\"unit\": \"mm\"}");
/* {"project":12,"units":5,...,"storeys":[31]} */
ifc_string_free(r);
```

Python takes keyword arguments in snake_case (`predefined_type`, `true_north`, `ref_direction`) and turns them into the camelCase the library reads; the names in a `properties` mapping are kept as given.

## Operations

The arguments of every operation are a JSON object (a dict, an object, an anonymous object). An unknown name is an error, so a misspelt argument is never ignored.

### `project`

Creates the project, its units, the 3D model context with its `Body` subcontext, a site, a building and storeys. Each spatial element is placed relative to its parent and joined to it by `IfcRelAggregates`.

| Argument | Default | |
|---|---|---|
| `name` | `"Project"` | |
| `unit` | `"m"` | `m`, `mm`, `cm` (SI units), `ft`, `in` (conversion-based units); areas in m², volumes in m³, angles in radians |
| `site` | `"Site"` | the site's name; no site when empty |
| `building` | `"Building"` | the building's name; no building when empty |
| `storeys` | one, `"Level 0"` at 0 | `[{"name", "elevation"}]`, elevations in metres; `[]` for none |

Returns `project`, `units`, `context`, `body` (the subcontext shapes go in), `site`, `building`, `storeys` and `ownerHistory`. A model that already has a project is refused.

### `spatial`

Adds a spatial element as a part of `parent`: a building, a storey, an `IfcSpace`, an IFC4.3 facility part...

Arguments:

- `entity` and `parent` (required);
- `name`, `longName` and `predefinedType`;
- `elevation`: in metres, the height of the placement for a storey;
- `placement`;
- `items`: the shape.

Returns `element`. The buildingSMART rules want every `IfcSpace` to have a body: give it `items`.

### `extrusion`

An `IfcExtrudedAreaSolid`.

| Argument | |
|---|---|
| `profile` | exactly one of `{"rectangle": [x, y]}` (centred on the origin), `{"circle": r}`, `{"polygon": [[x, y], ...], "holes": [[[x, y], ...]]}`; `name` optional |
| `depth` | metres, positive |
| `position` | the profile's plane in the element's coordinates (a placement), default the origin |
| `direction` | the extrusion direction in the profile's coordinates, default `[0, 0, 1]` |

Returns `item`.

### `mesh`

A triangle mesh as a shape item:

- an `IfcTriangulatedFaceSet` where the schema has one;
- else an `IfcFacetedBrep` when the mesh is closed;
- else an `IfcShellBasedSurfaceModel`.

Arguments:

- `positions`: `[x, y, z, ...]` in metres.
- `indices`: three per triangle, from 0, facing outward.
- `closed`: whether the mesh encloses a volume. When it is not given, it is found from the edges.

Triangles that repeat a vertex are dropped. Returns `item`.

### `element`

A product: `IfcWall`, `IfcSlab`, `IfcBeam`, `IfcColumn`, `IfcDoor`, `IfcWindow`, `IfcFurniture`, `IfcBuildingElementProxy`, or any other product of the schema.

| Argument | |
|---|---|
| `entity` | required |
| `name`, `description`, `objectType` | without a name, the entity's name without `Ifc` (IFC2X3 requires one on some entities) |
| `predefinedType` | written where the entity has the attribute; otherwise reported in `notes` |
| `container` | the spatial element that contains it; when not given, the only storey (or building, or site) of the model |
| `placement` | relative to the container's placement |
| `items` | shape items (from `extrusion`, `mesh` or created by hand) in the element's coordinates, which become its `Body` representation |

The element is contained in the container (`IfcRelContainedInSpatialStructure`, one per container, extended by each new element). A spatial element, such as a space, is aggregated instead. Returns `element`, `placement`, `shape`, `relation` and `notes`.

### `opening`, `fill`

`opening` cuts an `IfcOpeningElement` in `host`, with `items` and a `placement` relative to the host, and adds the `IfcRelVoidsElement`. The geometry engine subtracts it from the host. Returns what `element` returns.

`fill` fills an `opening` with an `element` (a door or a window) through an `IfcRelFillsElement`.

### `color`

Colours shape `items`.

Arguments:

- `color`: `[r, g, b]`, each from 0 to 1;
- `transparency`: from 0 to 1;
- `name`.

Creates one `IfcSurfaceStyle` and an `IfcStyledItem` per item, and returns the `styles`.

### `properties`

A property set (`IfcPropertySet` of `IfcPropertySingleValue`) for `objects`, with its `IfcRelDefinesByProperties`.

`properties` maps names to values:

| Value given | Type written |
|---|---|
| `true` / `false` | `IfcBoolean` |
| an integer | `IfcInteger` |
| a number | `IfcReal` |
| a text | `IfcLabel` |
| `{"type": "IfcLengthMeasure", "value": 2.5}` | the given type |

Typed values are written as given, not converted.

The standard property sets (`Pset_...`) define the type of each property, and the buildingSMART rules check it. For example, `Reference` is an `IfcIdentifier`, so give such values with their type.

Returns `set` and `relation`.

### `georeference`

Georeferences the project on a projected CRS of the [EPSG Dataset](crs.md).

| Argument | |
|---|---|
| `crs` | `"EPSG:25832"`, `25832` or a name |
| `latitude`, `longitude` | WGS 84 degrees of the project origin |
| `height` | metres above the vertical datum, default 0 |
| `trueNorth` | degrees, counter-clockwise from the project's Y axis to true north, default 0 |

What it writes:

- **IFC4 and IFC4.3:** `IfcProjectedCRS` (name, description, datums, map unit) and `IfcMapConversion` from the model context, with the eastings, northings, height, rotation and scale computed by [ifcforge-crs](crs.md).
- **IFC2X3:** the same values in the `ePset_ProjectedCRS` and `ePset_MapConversion` property sets of the project.
- **Every version:** the site's `RefLatitude`, `RefLongitude` and `RefElevation`, and the context's `TrueNorth`.

Returns `crs`, `conversion`, `eastings`, `northings`, `xAxisAbscissa`, `xAxisOrdinate` and `scale`. A project that is already georeferenced is refused.

### Placements

A placement is `{"location": [x, y, z], "axis": [0, 0, 1], "refDirection": [1, 0, 0]}`:

- `location` is in metres.
- `axis` (local Z) and `refDirection` (local X) go together, or are both left out.

It is relative to:

- the container (`element`);
- the parent (`spatial`);
- the host (`opening`);
- another placement or product, with `"relativeTo": id`;
- the world coordinate system, with `"absolute": true`.

### `setup`

Bindings call `setup` once before the first authoring call:

- **`seed`:** 32 hexadecimal digits of randomness for the `GlobalId`s, version 4 UUIDs written in IFC's 22 characters;
- **`time`:** seconds since 1970, for the owner history.

Native code also seeds the generator from the system. WebAssembly has no source of randomness, which is why the JavaScript binding passes one.

Each rooted instance gets an `IfcOwnerHistory`:

- it is required in IFC2X3;
- the original IFC4 requires it on `IfcProject`;
- in later versions it is optional and always valid.

The first owner history of the model is reused.

## Meshes and Booleans

`mesh(product, options)` gives the shape of a product as one triangle mesh: `{"positions", "indices", "closed", "volume", "area"}`, in metres, in the coordinates the [geometry options](geometry.md) ask for. Use `"coordinates": "project"` to write the result back into the same model.

`mesh_boolean(a, b, op)` (`meshBoolean`, `Ifc.MeshBoolean`, `ifc_mesh_boolean_json`) computes `a op b` of two triangle meshes. `op` is `difference`, `union` or `intersection`, and the result has the same form. It is the engine that cuts openings: exact BSP Booleans, with T-junctions split so that a closed result is a closed mesh. If `b` is open (a surface), `a` is left as it is.

A wall cut by a box, written back as a new element (Python):

```python
mesh = model.mesh(wall["element"], coordinates="project")
cut = ifcforge.mesh_boolean(mesh, box, "difference")
item = model.author.mesh(positions=cut["positions"], indices=cut["indices"])
model.author.element(entity="IfcBuildingElementProxy", items=[item["item"]],
                     placement={"absolute": True})
```

## Coordinate reference systems

The functions of [ifcforge-crs](crs.md) are available from every binding:

| Function | |
|---|---|
| `crs_info(crs)` / `crs.info` / `Crs.Info` | kind, datum, ellipsoid, projection method and parameters, unit, axes, area of use, transformation to WGS 84 |
| `crs_find(latitude, longitude, all_units, limit)` | the projected CRS usable at a place, the most local first, and the UTM zone |
| `crs_to_latlon(crs, easting, northing)` | map coordinates to WGS 84 |
| `crs_to_map(crs, latitude, longitude)` | WGS 84 to map coordinates, with the meridian convergence and the scale factor |
| `crs_map_conversion(crs, latitude, longitude, height, true_north, unit)` | the `IfcProjectedCRS`, `IfcMapConversion` and `IfcSite` values for a project origin at a place |

The function names above are Python's. JavaScript has them under `ifc.crs`, .NET under the static class `Crs`. In C, `ifc_crs_json(op, args)` takes `info`, `find`, `toLatLon`, `toMap` or `mapConversion`, with the arguments as JSON.

## Verification

`crates/ifcforge-author/tests/author.rs` builds the same model in IFC2X3, IFC4 and IFC4.3 with every operation. It is then checked against:

- every rule of the schema;
- the buildingSMART rules: no error;
- the geometry engine: the volumes of the wall with its opening, of a mesh and of a slab with a hole;
- the georeferencing found;
- unique `GlobalId`s.

The bindings' tests repeat it from Python, .NET, JavaScript and C, including a Boolean written back as an element. In IFC4.3, the buildingSMART rules only warn that extruded solids are outside the scope of the Reference View; they are part of the Design Transfer View.
