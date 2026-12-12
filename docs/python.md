# ifcforge for Python

This guide explains everything the Python binding can do with an IFC file: open it in any format, find and read every piece of information it holds, change it, create new data, validate it, save it in any format, and migrate it to another IFC version. Every example on this page is part of [`bindings/python/examples/tour.py`](../bindings/python/examples/tour.py), which runs on the buildingSMART samples on every change, so the code here works as written.

The binding has no dependencies: it loads the ifcforge C library with `ctypes`. The same functions exist in [.NET](dotnet.md), [JavaScript](javascript.md) and [C](c-api.md).

- [Install](#install)
- [Concepts](#concepts)
- [Opening a file](#opening-a-file)
- [Model information and header](#model-information-and-header)
- [Finding instances](#finding-instances)
- [Reading attributes](#reading-attributes)
- [Values](#values)
- [Querying a model: recipes](#querying-a-model-recipes)
- [The schema as data](#the-schema-as-data)
- [Changing a model](#changing-a-model)
- [Creating a model from nothing](#creating-a-model-from-nothing)
- [Validating](#validating)
- [Writing](#writing)
- [Migrating to another IFC version](#migrating-to-another-ifc-version)
- [Large files](#large-files)
- [Errors](#errors)
- [Reference](#reference)

## Install

You need Python 3.8 or later, the ifcforge library for your system and the EXPRESS schemas of the IFC versions you read.

1. **The library.** Download `ifcforge-library-<version>-<system>` from the [latest release](https://github.com/dinopierro/ifcforge/releases/latest): it holds `lib/libifcforge.dylib` (macOS), `lib/libifcforge.so` (Linux) or `lib/ifcforge.dll` (Windows), the header, and the bindings, with the library already placed next to the Python package. Or build it: `cargo build --release -p ifcforge-ffi` gives it in `target/release/`.
2. **The package.** Put the `bindings/python/ifcforge` folder on your `PYTHONPATH`, or install it with `pip install bindings/python`.
3. **Where the library is found.** In this order: the path in the `IFCFORGE_LIBRARY` environment variable, a library file next to the package (`ifcforge/libifcforge.dylib`...), then the usual library paths of the system.
4. **The schemas.** The EXPRESS files are copyrighted by buildingSMART and are not distributed with ifcforge. `scripts/fetch-schemas.sh` downloads them into `schemas/` and checks their SHA-256; `ifcforge check` downloads the ones it needs into its cache. `ifcforge.registry()` lists every version with its pinned URL and checksum.

```python
import ifcforge

print("ifcforge", ifcforge.version())
for entry in ifcforge.registry():
    if entry["status"] == "current":
        print(entry["id"], entry["file_schema"], entry["release"])
print(ifcforge.detect_schema(SAMPLE))  # 'IFC4_ADD2_TC1'
with open(SAMPLE, "rb") as f:
    assert ifcforge.detect_schema(f.read()) == "IFC4_ADD2_TC1"
```

`registry()` returns one dictionary per IFC version: `id` (the name of its `.exp` file), `file_schema` (the names a file can declare in `FILE_SCHEMA`), `release`, `status` (`current`, `withdrawn`...), `file`, `url`, `sha256`, and for migrations `generation` (`IFC2X2`, `IFC2X3`, `IFC4`, `IFC4X3`, `IFC4X4`), `generation_index` (0 to 4, oldest first) and `canonical` (whether a migration between generations goes through it). `detect_schema(path_or_bytes)` reads the header of a file (inside an ifcZIP too) and returns the id of the schema it needs.

## Concepts

| Object | What it is |
|---|---|
| `ifcforge.Schemas` | The EXPRESS schemas available: a directory of `<id>.exp` files, and texts you add. Compiled when first needed, shared by every model opened with it. |
| `ifcforge.Model` | One IFC population: the instances of a file you opened, or of a new model. You read, change, validate, write and migrate it. |
| instance id | An integer: the `#123` of the STEP file. Ids are stable while the model lives; new instances get new ids. |
| value | Attribute values are Python values in the JSON form of the C API: `None`, numbers, strings, lists, and small dictionaries for references (`{"ref": 12}`), enumeration items (`{"enum": "ELEMENT"}`) and typed values (`{"type": "IFCLABEL", "value": "a"}`). See [Values](#values). |
| `ifcforge.Error` | Every failure: `code` (an `IFC_ERR_*` number) and `kind` (`io`, `read`, `schema`, `not found`, `decode`, `value`, `evaluation`, `argument`, `internal`). |

Rules that hold everywhere:

- Names of entities, attributes and types are not case-sensitive (`IfcWall`, `IFCWALL`).
- Nothing in the library is IFC-version specific: every registered IFC version (IFC2x3, IFC4, IFC4.3, and the earlier and intermediate releases) works the same way, driven by its schema.
- A `Schemas` and the models opened with it must be used by one thread at a time. Different `Schemas` objects can run in parallel threads.
- `Model` and `Schemas` are context managers; `close()` frees them at once, otherwise the garbage collector does.
- A model never holds the whole file in memory unless you ask for it: the file is indexed (about 20 bytes per instance) and each instance is decoded when you read it. See [Large files](#large-files).

## Opening a file

```python
schemas = ifcforge.Schemas(os.path.join(ROOT, "schemas"))  # <dir>/<id>.exp
schemas.add_directory(os.path.join(ROOT, "schemas"))  # more directories
with open(os.path.join(ROOT, "schemas", "IFC4_ADD2_TC1.exp"), encoding="utf-8") as f:
    schemas.add_text("IFC4_ADD2_TC1", f.read())  # or a text from anywhere
```

`Schemas(directory)` looks for `<directory>/<id>.exp` (the id comes from the registry: `IFC2X3_TC1`, `IFC4_ADD2_TC1`, `IFC4X3_ADD2`...). `add_directory` adds more places, `add_text(id, text)` gives a schema text directly (from a database, a resource, the network). `Schemas()` without a directory starts empty.

A model is opened from a path, from bytes, or from any seekable file object. The format (STEP, ifcXML, ifcZIP holding either) and the schema are recognized from the content, not from the extension.

```python
# From a path: STEP, ifcXML or ifcZIP, recognized from the content.
model = ifcforge.Model.open(SAMPLE, schemas)
print(len(model), "instances")

# With a memory budget and progress.
def progress(stage, done, total, detail):
    if total:
        print(f"\r{stage}: {100 * done // total}%", end="")
    else:
        print(f"\r{stage}: {done}", end="")

big = ifcforge.Model.open(SAMPLE, schemas, memory_budget=64 << 20, progress=progress)
print()
big.close()

# From bytes held in memory.
with open(SAMPLE, "rb") as f:
    data = f.read()
from_bytes = ifcforge.Model.from_bytes(data, schemas)
assert len(from_bytes) == len(model)
from_bytes.close()

# From any seekable binary file object, read a slice at a time.
with open(SAMPLE, "rb") as f:
    with ifcforge.Model.from_file(f, schemas) as streamed:
        assert len(streamed) == len(model)
with ifcforge.Model.from_file(io.BytesIO(data), schemas) as streamed:
    assert len(streamed) == len(model)

# Strict reading: any reading problem is an error.
with ifcforge.Model.open(SAMPLE, schemas, strict=True) as strict:
    assert strict.info["reading_errors"] == 0

# Errors.
try:
    ifcforge.Model.open(os.path.join(OUT, "missing.ifc"), schemas)
except ifcforge.Error as e:
    print(e.kind, e.code, e)  # io 1 ...
```

| Parameter | Meaning |
|---|---|
| `strict` | `False` (default): tolerant reading, problems are counted in `info["reading_errors"]` and `info["reading_warnings"]` and what can be read is read. `True`: the first reading problem is an error. |
| `memory_budget` | Bytes for the structures that grow with the file and with your edits (index, decoded instances, edit log). `0`: no limit. What exceeds it is spilled to temporary files or to the device given with `Schemas.set_spill`. |
| `progress(stage, done, total, detail)` | Called while working. `total` is 0 when unknown. Exceptions raised in it are ignored. |

`from_file` keeps the file object and reads from it while the model lives, a slice at a time: an archive member, a network stream, an encrypted container... Keep it open until the model is closed.

Progress stages you will see:

| Operation | Stages |
|---|---|
| Opening | `reading`; `decompressing` for an ifcZIP whose entry is compressed; `transcoding ifcXML` for ifcXML |
| `validate` | `checking instances`, `indexing references`, `evaluating rules`, `comparing UNIQUE values`, `evaluating global rules` |
| `save`, `write_to` | `writing` (instances written of the total) |
| `migrate` | `converting instances` (the detail names the step, e.g. `IFC4 -> IFC2X3`), `reading`, `opening the result`, and the validation stages when `validate=True` |

## Model information and header

```python
info = model.info
print(info["schema"], info["format"], info["instances"])  # IFC4 STEP (ISO 10303-21) 127
for record in info["header"]:
    print(record["name"], record["params"])
file_name = next(r for r in info["header"] if r["name"] == "FILE_NAME")
print("author:", file_name["params"][2], "application:", file_name["params"][5])
assert model.schema == "IFC4"
```

`model.info` is a dictionary:

| Key | Content |
|---|---|
| `schema` | The schema name (`IFC2X3`, `IFC4`, `IFC4X3_ADD2`...); also `model.schema`. |
| `format` | `STEP (ISO 10303-21)`, `ifcXML (ISO 10303-28)`, `ifcZIP holding ...`, or `new`. |
| `instances` | The number of instances; also `len(model)`. |
| `header` | The header records: `[{"name": "FILE_DESCRIPTION", "params": [...]}, {"name": "FILE_NAME", ...}, {"name": "FILE_SCHEMA", ...}]`, the parameters as [values](#values). |
| `sections` | The DATA sections (several in STEP edition 3): `[{"name": None, "schemas": []}]`. |
| `reading_errors`, `reading_warnings`, `transcoding_errors` | Problems met while reading (tolerant mode). |
| `read_only`, `in_transaction` | The access state (see [Transactions](#transactions-and-read-only-access)). |

`FILE_NAME` parameters are, in order: name, time stamp, authors (list), organizations (list), preprocessor version, originating system, authorization. `FILE_DESCRIPTION`: the descriptions (a list, for example the view definition) and the implementation level. Change the header with `set_header` (see [Changing a model](#the-header)).

## Finding instances

```python
print(len(model))  # every instance
for instance_id in model:  # ids, in file order
    pass
ids = model.ids()
assert ids[0] in model and 999999 not in model

walls = model.instances_of("IfcWall")  # IfcWall and its subtypes
exact = model.instances_of("IfcWall", subtypes=False)  # IfcWall only
elements = model.instances_of("IfcBuildingElement")  # any abstract supertype
print(len(walls), len(exact), len(elements))

wall = walls[0]
print(model.entity_name(wall))  # 'IfcWall'
assert model.is_kind_of(wall, "IfcProduct") and not model.is_kind_of(wall, "IfcSpace")

# A census of the model.
census = {}
for i in model:
    name = model.entity_name(i)
    census[name] = census.get(name, 0) + 1
for name, n in sorted(census.items(), key=lambda x: -x[1])[:5]:
    print(f"{n:6} {name}")
```

| Call | Returns |
|---|---|
| `len(model)` | The number of instances. |
| `model.ids()`, `iter(model)` | Every id, in file order (new instances at the end). |
| `id in model` | Whether the instance exists. |
| `model.instances_of(entity, subtypes=True)` | The ids of the instances of `entity`; with `subtypes=False`, of that entity only. Any entity works, abstract ones included (`IfcElement`, `IfcProduct`, `IfcRoot`, `IfcRepresentationItem`...). An unknown entity name is an error. |
| `model.entity_name(id)` | The entity of an instance, with the schema's spelling (`IfcWall`); `A+B` for a complex instance. |
| `model.is_kind_of(id, entity)` | Whether the instance is an `entity` or one of its subtypes. |

`instances_of` reads only the index, not the instances: it is fast on any file size.

## Reading attributes

```python
# Every explicit attribute at once.
inst = model.instance(wall)
print(inst["id"], inst["type"])
for name, value in inst["attributes"].items():
    print(f"  {name} = {value!r}")

# One attribute: explicit, derived or inverse.
print(model.get(wall, "Name"))  # 'Wall for Test Example'
print(model.get(wall, "ObjectPlacement"))  # {'ref': 46}
print(model.get(wall, "PredefinedType"))  # None ($)
print(model.get(wall, "IsDefinedBy"))  # inverse: [{'ref': 60}]
print(model.get(wall, "IfcRoot.Name"))  # qualified by the declaring entity

# Values as they come back.
placement = model.get(wall, "ObjectPlacement")["ref"]
relative = model.get(placement, "RelativePlacement")["ref"]
location = model.get(relative, "Location")["ref"]
print(model.get(location, "Coordinates"))  # [0.0, 0.0, 0.0]: a list of reals
print(model.get(location, "Dim"))  # 3: a derived attribute, evaluated

# Aggregates element by element.
rel = model.get(wall, "IsDefinedBy")[0]["ref"]
n = model.aggregate_len(rel, "RelatedObjects")
first = model.aggregate_get(rel, "RelatedObjects", 0)
print(n, first)

# Who references an instance.
print(model.used_in(wall))  # every referencing instance
print(model.used_in(wall, "IfcRelContainedInSpatialStructure.RelatedElements"))
```

Output of the first lines on the sample:

```
45 IfcWall
  GlobalId = '3ZYW59sxj8lei475l7EhLU'
  OwnerHistory = {'ref': 2}
  Name = 'Wall for Test Example'
  Description = 'Description of Wall'
  ObjectType = None
  ObjectPlacement = {'ref': 46}
  Representation = {'ref': 48}
  Tag = None
  PredefinedType = None
```

- `model.instance(id)` gives `{"id", "type", "attributes"}` with every **explicit** attribute in schema order, inherited ones first.
- `model.get(id, name)` gives **any** attribute:
  - **explicit** attributes, as stored;
  - **derived** attributes (`DERIVE` in the schema, such as `IfcCartesianPoint.Dim`, `IfcDirection.Dim`, `IfcSIUnit.Dimensions`), evaluated with the EXPRESS functions of the schema;
  - **inverse** attributes (`INVERSE`: `IsDefinedBy`, `ContainedInStructure`, `IsDecomposedBy`, `HasOpenings`, `HasAssociations`, `IsTypedBy`...), found from the references of the whole file. This is how you navigate from an element to its relationships.
- `"ENTITY.Name"` names the attribute of a given supertype, when a subtype redeclares or two supertypes share a name.
- An attribute name that the entity does not have is an error (`kind == "value"`), never a silent `None`.
- `aggregate_len(id, name)` (0 when unset) and `aggregate_get(id, name, index)` read one element of a list, set or array without building the whole list: useful for large coordinate lists.
- `used_in(id)` lists the instances that reference `id` through any attribute; `used_in(id, "ENTITY.attribute")` only through that attribute. This is the SDAI `USEDIN`.

## Values

Every value is a plain Python value:

| In the file | In Python | Notes |
|---|---|---|
| `$` (unset) | `None` | |
| `*` (derived in a subtype) | `{"derived": True}` | Read only. |
| `12` (INTEGER) | `12` | |
| `1.5`, `1.E-05` (REAL) | `1.5`, `1e-05` | |
| `'text'` (STRING) | `'text'` | Decoded: `\X2\...\X0\`, `\S\`, `\P\` and the other directives give Unicode text. |
| `.ELEMENT.` (enumeration) | `{"enum": "ELEMENT"}` | |
| `.T.`, `.F.`, `.U.` (BOOLEAN, LOGICAL) | `{"enum": "T"}`, `{"enum": "F"}`, `{"enum": "U"}` | |
| `#12` (reference) | `{"ref": 12}` | |
| `(1.,2.,3.)` (LIST, SET, BAG, ARRAY) | `[1.0, 2.0, 3.0]` | Nested lists for lists of lists. |
| `IFCLABEL('a')` (a typed value in a SELECT) | `{"type": "IFCLABEL", "value": "a"}` | The type name comes back in upper case. |
| `"1F"` (BINARY) | `{"binary": "1F", "bits": 5}` | Hexadecimal digits and the number of bits. |

This function tells what any value is; the tour prints, for the property values of the sample:

```python
def describe(v):
    if v is None:
        return "unset ($)"
    if isinstance(v, bool):
        return f"boolean {v}"
    if isinstance(v, int):
        return f"integer {v}"
    if isinstance(v, float):
        return f"real {v}"
    if isinstance(v, str):
        return f"string {v!r}"
    if isinstance(v, list):
        return "list of " + ", ".join(describe(x) for x in v)
    if "ref" in v:
        return f"instance #{v['ref']} ({model.entity_name(v['ref'])})"
    if "enum" in v:
        return f"enumeration item {v['enum']}"  # also .T./.F./.U.
    if "type" in v:
        return f"{v['type']} value {describe(v['value'])}"
    if "binary" in v:
        return f"binary {v['binary']} ({v['bits']} bits)"
    if v.get("derived"):
        return "derived (*)"
    return repr(v)
```

```
Reference -> IFCIDENTIFIER value string ''
AcousticRating -> IFCLABEL value string ''
FireRating -> IFCLABEL value string ''
```

When you only want the data, this helper turns BOOLEAN and LOGICAL items into `True`, `False` and `None`, other enumeration items into strings, and typed values into their content:

```python
def plain(v):
    if isinstance(v, dict):
        if "enum" in v and v["enum"] in ("T", "F", "U"):
            return {"T": True, "F": False, "U": None}[v["enum"]]
        if "enum" in v:
            return v["enum"]
        if "type" in v:
            return plain(v["value"])
    if isinstance(v, list):
        return [plain(x) for x in v]
    return v
```

When **setting** values, the declared type of the attribute fills in what is missing, so most values are given plainly (see [Changing a model](#changing-a-model)).

## Querying a model: recipes

IFC keeps most information in relationship instances (`IfcRel...`). The inverse attributes lead from an object to its relationships, and the relationship's attributes lead to the other side. This helper turns a reference or a list of references into ids:

```python
def refs(value):
    """The ids in a reference or a list of references."""
    if value is None:
        return []
    if isinstance(value, dict):
        return [value["ref"]] if "ref" in value else []
    return [x["ref"] for x in value if isinstance(x, dict) and "ref" in x]
```

### The spatial structure

Project, site, building, storeys and spaces are decomposed with `IfcRelAggregates` (`IsDecomposedBy` → `RelatedObjects`); elements are placed in a spatial element with `IfcRelContainedInSpatialStructure` (`ContainsElements` → `RelatedElements`).

```python
def tree(i, depth=0):
    print("  " * depth + f"#{i} {model.entity_name(i)} {model.get(i, 'Name')!r}")
    for rel in refs(model.get(i, "IsDecomposedBy")):
        for child in refs(model.get(rel, "RelatedObjects")):
            tree(child, depth + 1)
    if model.is_kind_of(i, "IfcSpatialStructureElement"):
        for rel in refs(model.get(i, "ContainsElements")):
            for element in refs(model.get(rel, "RelatedElements")):
                print("  " * (depth + 1) + f"#{element} {model.entity_name(element)}")

for project in model.instances_of("IfcProject"):
    tree(project)
```

```
#1 IfcProject 'Default Project'
  #31 IfcSite 'Default Site'
    #34 IfcBuilding 'Default Building'
      #38 IfcBuildingStorey 'Default Building Storey'
        #45 IfcWall
        #102 IfcWindow
```

In IFC4.3, `IfcSpatialStructureElement` also covers facilities (bridges, roads, railways) and their parts; the same code walks them.

The storey (or other spatial element) of an element, going the other way:

```python
def container(element):
    for rel in refs(model.get(element, "ContainedInStructure")):
        return model.get(rel, "RelatingStructure")["ref"]
    return None
```

### Property sets and quantities

Properties are attached with `IfcRelDefinesByProperties` (`IsDefinedBy` → `RelatingPropertyDefinition`), which points to an `IfcPropertySet` (with `HasProperties`) or an `IfcElementQuantity` (with `Quantities`).

```python
def property_sets(obj):
    result = {}
    for rel in refs(model.get(obj, "IsDefinedBy")):
        if not model.is_kind_of(rel, "IfcRelDefinesByProperties"):
            continue
        for pset in refs(plain(model.get(rel, "RelatingPropertyDefinition"))):
            values = {}
            if model.is_kind_of(pset, "IfcPropertySet"):
                for p in refs(model.get(pset, "HasProperties")):
                    if model.is_kind_of(p, "IfcPropertySingleValue"):
                        v = model.get(p, "NominalValue")
                        values[model.get(p, "Name")] = plain(v)
            elif model.is_kind_of(pset, "IfcElementQuantity"):
                for q in refs(model.get(pset, "Quantities")):
                    attrs = model.instance(q)["attributes"]
                    values[attrs["Name"]] = next(
                        v for k, v in attrs.items() if k.endswith("Value")
                    )
            result[model.get(pset, "Name")] = values
    return result

for name, values in property_sets(wall).items():
    print(name, values)
```

```
Pset_WallCommon {'Reference': '', 'AcousticRating': '', 'FireRating': '', 'Combustible': False, 'SurfaceSpreadOfFlame': '', 'ThermalTransmittance': 0.24, 'IsExternal': True, 'ExtendToStructure': False, 'LoadBearing': False, 'Compartmentation': False}
```

`RelatingPropertyDefinition` is a reference in most files; in IFC4 and later it may also be a set of property sets (`IfcPropertySetDefinitionSet`, read as `{"type": "IFCPROPERTYSETDEFINITIONSET", "value": [refs]}`): `refs(plain(value))` gives the ids in both cases. Properties other than single values (`IfcPropertyEnumeratedValue` with `EnumerationValues`, `IfcPropertyBoundedValue` with `UpperBoundValue`/`LowerBoundValue`, `IfcPropertyListValue` with `ListValues`, `IfcPropertyTableValue`, `IfcComplexProperty` with `HasProperties`) are read the same way, by their attributes. Type objects carry property sets too, in their `HasPropertySets` attribute.

### Types, materials, openings, placements

```python
for rel in refs(model.get(wall, "IsTypedBy")):
    print("type:", model.get(model.get(rel, "RelatingType")["ref"], "Name"))
for rel in refs(model.get(wall, "HasAssociations")):
    if model.is_kind_of(rel, "IfcRelAssociatesMaterial"):
        material = model.get(rel, "RelatingMaterial")["ref"]
        print("material:", model.entity_name(material))
for rel in refs(model.get(wall, "HasOpenings")):
    opening = model.get(rel, "RelatedOpeningElement")["ref"]
    for fill in refs(model.get(opening, "HasFillings")):
        filler = model.get(fill, "RelatedBuildingElement")["ref"]
        print("opening filled by", model.entity_name(filler), model.get(filler, "Name"))
```

- **Type**: `IsTypedBy` (IFC4 and later) → `IfcRelDefinesByType.RelatingType`. In IFC2x3 the type relationship is an `IfcRelDefinesByType` among `IsDefinedBy`.
- **Material**: `HasAssociations` → `IfcRelAssociatesMaterial.RelatingMaterial`: an `IfcMaterial`, or a layer set usage, a profile set, a constituent set, a list; follow their attributes (`ForLayerSet` → `MaterialLayers` → `Material`, `LayerThickness`...). Classifications are `IfcRelAssociatesClassification` in the same list.
- **Openings**: `HasOpenings` → `IfcRelVoidsElement.RelatedOpeningElement`, then `HasFillings` → `IfcRelFillsElement.RelatedBuildingElement` (the door or window).

The position of an object is a chain of `IfcLocalPlacement`, each relative to the next (`PlacementRelTo`). This adds up the translations (a full transformation would also use `Axis` and `RefDirection`):

```python
def origin(placement):
    x = y = z = 0.0
    while placement is not None:
        rel = model.get(placement, "RelativePlacement")["ref"]
        p = model.get(model.get(rel, "Location")["ref"], "Coordinates")
        x, y, z = x + p[0], y + p[1], z + (p[2] if len(p) > 2 else 0.0)
        parent = model.get(placement, "PlacementRelTo")
        placement = parent["ref"] if parent else None
    return x, y, z

print("wall origin:", origin(model.get(wall, "ObjectPlacement")["ref"]))
```

The shape is in `Representation` → `IfcProductDefinitionShape.Representations` → `IfcShapeRepresentation` (`RepresentationIdentifier` such as `Body` or `Axis`, `RepresentationType` such as `SweptSolid`, `Tessellation`, `Brep`, and `Items`). ifcforge reads every geometric entity as data; it does not compute meshes.

### Finding instances by value

There is no query language: combine `instances_of` with `get`. Build a dictionary once when you look up many values.

```python
by_guid = {model.get(i, "GlobalId"): i for i in model.instances_of("IfcRoot")}
guid = model.get(wall, "GlobalId")
assert by_guid[guid] == wall
named = [i for i in model.instances_of("IfcProduct") if "Wall" in (model.get(i, "Name") or "")]
external = [
    i
    for i in model.instances_of("IfcElement")
    if property_sets(i).get("Pset_WallCommon", {}).get("IsExternal") is True
]
```

`instances_of` is answered from the index; each `get` decodes one instance (cached), and inverse attributes use a reverse index built once for the model.

## The schema as data

Every entity, type and rule of the schema can be inspected, so programs can work with any IFC version without hard-coding it.

```python
for a in model.attributes("IfcWall"):
    print(a["index"], a["name"], a["kind"], a["type"], "OPTIONAL" if a["optional"] else "")
info = model.entity_info("IfcWall")
print(info["supertypes"], info["subtypes"], info["abstract"], info["where_rules"])
print(model.type_info("IfcWallTypeEnum")["items"])
print(model.type_info("IfcValue"))  # select: members
print(model.type_info("IfcLabel"))  # defined: underlying STRING(255)
schema = model.schema_info()
print(schema["name"], len(schema["entities"]), "entities", len(schema["types"]), "types")
for rule in schema["global_rules"]:
    print("rule", rule["name"], "on", rule["entities"])
```

```
0 GlobalId explicit IfcGloballyUniqueId
1 OwnerHistory explicit IfcOwnerHistory OPTIONAL
2 Name explicit IfcLabel OPTIONAL
...
8 PredefinedType explicit IfcWallTypeEnum OPTIONAL
None ContainedInStructure inverse SET [0:1] OF IfcRelContainedInSpatialStructure FOR RelatedElements OPTIONAL
...
['IfcBuildingElement'] ['IfcWallElementedCase', 'IfcWallStandardCase'] False ['CorrectPredefinedType', 'CorrectTypeAssigned']
['MOVABLE', 'PARAPET', 'PARTITIONING', 'PLUMBINGWALL', 'SHEAR', 'SOLIDWALL', 'STANDARD', 'POLYGONAL', 'ELEMENTEDWALL', 'USERDEFINED', 'NOTDEFINED']
{'kind': 'select', 'members': ['IfcDerivedMeasureValue', 'IfcMeasureValue', 'IfcSimpleValue'], 'name': 'IfcValue', 'where_rules': []}
{'kind': 'defined', 'name': 'IfcLabel', 'underlying': 'STRING(255)', 'where_rules': []}
IFC4 776 entities 397 types
```

| Call | Returns |
|---|---|
| `attributes(entity)` | Every attribute, inherited ones included: `name`, `entity` (where it is declared), `kind` (`explicit`, `derived`, `inverse`), `index` (position in the STEP record, `None` for derived and inverse), `type` (EXPRESS-like text), `optional`. |
| `entity_info(entity)` | `name`, `abstract`, `supertypes`, `subtypes` (direct ones), `attributes` (as above), `where_rules` (labels), `unique_rules` (`label`, `attributes`). |
| `type_info(name)` | `kind`: `defined` with `underlying`, `enumeration` with `items`, `select` with `members`; and `where_rules`. |
| `schema_info()` | `name`, `entities` and `types` (every name), `global_rules` (`name`, `entities`, `where_rules`). |

## Changing a model

Every change is checked against the schema when you make it: types, enumeration items, SELECT members, the entity of referenced instances. Rules that involve several instances (WHERE rules, cardinalities, global rules) are checked by [validation](#validating), so that a model can be built step by step.

Changes are an overlay on the file that was read: the file itself is never modified, and unchanged instances are written back byte for byte when you save.

### Setting attributes

```python
model.set(wall, "Name", "Wall W-01")  # IfcLabel: a string
model.set(wall, "Description", None)  # None unsets ($)
model.unset(wall, "Tag")
model.set(wall, "PredefinedType", "SOLIDWALL")  # an enumeration: a string...
model.set(wall, "PredefinedType", enum("SOLIDWALL"))  # ...or {"enum": ...}
assert model.get(wall, "PredefinedType") == {"enum": "SOLIDWALL"}
```

How to give a value for each declared type:

| Declared type | Give | Example |
|---|---|---|
| STRING and its defined types (`IfcLabel`, `IfcText`, `IfcIdentifier`, `IfcGloballyUniqueId`...) | a `str` | `"Wall W-01"` |
| INTEGER, REAL, NUMBER and their defined types (`IfcLengthMeasure`, `IfcInteger`...) | an `int` or `float` | `3000.0` |
| BOOLEAN, LOGICAL (`IfcBoolean`, `IfcLogical`) | `True`, `False` (`None` is unset); or `enum("T")`, `enum("U")` | `True` |
| an enumeration (`IfcWallTypeEnum`...) | the item as a `str`, or `enum(item)` | `"SOLIDWALL"` |
| an entity (`IfcObjectPlacement`...) | `ref(id)` | `ref(46)` |
| a SELECT of entities (`IfcAxis2Placement`...) | `ref(id)` | `ref(12)` |
| a SELECT with defined types (`IfcValue`, `IfcMeasureValue`...) | `typed(type, value)` | `typed("IfcLabel", "REI 60")` |
| LIST, SET, BAG, ARRAY | a `list` of element values | `[ref(1), ref(2)]`, `[0.0, 0.0, 1.0]` |
| BINARY | `{"binary": "1F", "bits": 5}` | |
| anything optional | `None` to unset | |

`ref`, `enum` and `typed` are helpers that build `{"ref": id}`, `{"enum": item}` and `{"type": name, "value": v}`.

What is refused, with the message you get:

```python
for attribute, value in [
    ("Name", 12),  # not a string
    ("PredefinedType", "ROUND"),  # not an item of IfcWallTypeEnum
    ("GlobalId", "short"),  # IfcGloballyUniqueId is 22 characters
    ("ObjectPlacement", ref(wall)),  # an IfcWall is not an IfcObjectPlacement
    ("IsDefinedBy", []),  # inverse attributes follow the relationships
]:
    try:
        model.set(wall, attribute, value)
    except ifcforge.Error as e:
        print("refused:", e)
```

```
refused: value: Name: expected a STRING, found an integer
refused: value: PredefinedType: '.ROUND.' is not an item of IfcWallTypeEnum
refused: value: GlobalId: string of 5 characters, width 22
refused: value: ObjectPlacement: #45 is IfcWall, not IfcObjectPlacement
refused: value: IsDefinedBy is not an explicit attribute of IfcWall
```

Derived and inverse attributes cannot be set: an inverse attribute changes when you change the relationship that points to the object (for example, add the element to `RelatedElements` of a containment relationship).

### Creating instances

```python
point = model.create("IfcCartesianPoint", Coordinates=[1000.0, 0.0, 0.0])
axis = model.create("IfcAxis2Placement3D", Location=ref(point))
placement = model.create(
    "IfcLocalPlacement",
    PlacementRelTo=model.get(wall, "ObjectPlacement"),
    RelativePlacement=ref(axis),
)
owner = model.get(wall, "OwnerHistory")
column = model.create(
    "IfcColumn",
    GlobalId=new_guid(),
    OwnerHistory=owner,
    Name="C-01",
    ObjectPlacement=ref(placement),
    PredefinedType="COLUMN",
)
# Or with a dictionary (any attribute name, including reserved words).
beam = model.create_from("IfcBeam", {"GlobalId": new_guid(), "Name": "B-01"})
```

`create(entity, **attributes)` and `create_from(entity, dict)` return the new id. Attributes you leave out are unset (`$`). Abstract entities cannot be instantiated. A value read with `get` can be passed back as it is (`PlacementRelTo=model.get(...)`).

Objects derived from `IfcRoot` need a `GlobalId`: 128 bits written in IFC's own base 64 alphabet, 22 characters. This function makes a new one:

```python
def new_guid():
    """A new IfcGloballyUniqueId: a random UUID in IFC's 22-character base 64."""
    chars = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$"
    n = uuid.uuid4().int
    out = []
    for _ in range(22):
        out.append(chars[n & 63])
        n >>= 6
    return "".join(reversed(out))
```

### Adding a property set

```python
height = model.create(
    "IfcPropertySingleValue",
    Name="Height",
    NominalValue=typed("IfcPositiveLengthMeasure", 3000.0),
)
fire = model.create(
    "IfcPropertySingleValue", Name="FireRating", NominalValue=typed("IfcLabel", "REI 60")
)
load_bearing = model.create(
    "IfcPropertySingleValue", Name="LoadBearing", NominalValue=typed("IfcBoolean", True)
)
pset = model.create(
    "IfcPropertySet",
    GlobalId=new_guid(),
    OwnerHistory=owner,
    Name="Pset_ColumnCommon",
    HasProperties=[ref(height), ref(fire), ref(load_bearing)],
)
model.create(
    "IfcRelDefinesByProperties",
    GlobalId=new_guid(),
    OwnerHistory=owner,
    RelatedObjects=[ref(column)],
    RelatingPropertyDefinition=ref(pset),
)
print(property_sets(column))  # {'Pset_ColumnCommon': {'Height': 3000.0, 'FireRating': 'REI 60', 'LoadBearing': True}}
```

`NominalValue` is an `IfcValue`, a SELECT of many defined types: the value says which one with `typed`. To change one property later, set its `NominalValue`; to add a property, create it and `aggregate_add` it to `HasProperties`.

### Lists, sets and arrays

```python
rel = refs(model.get(wall, "ContainedInStructure"))[0]
model.aggregate_add(rel, "RelatedElements", ref(column))
model.aggregate_add(rel, "RelatedElements", ref(beam))
model.aggregate_insert(pset, "HasProperties", 0, ref(fire))  # before index 0
model.aggregate_remove(pset, "HasProperties", 0)
model.aggregate_set(point, "Coordinates", 1, 250.0)  # replace one element
assert model.get(point, "Coordinates") == [1000.0, 250.0, 0.0]
```

Each element is checked against the element type; the size bounds (`SET [1:?]`...) are left to validation, so an aggregate can be built one element at a time. To replace a whole list, `set` it. Indices start at 0.

### Deleting

```python
model.delete(beam)
assert ref(beam) not in model.get(rel, "RelatedElements")
```

`delete(id)` removes the instance and every reference to it, as SDAI does: attributes that referenced it become unset and aggregates lose the element. Delete the objects that only the deleted one used (its placement, shape, property sets) yourself, if you want them gone; [validation](#validating) tells you what a deletion left incomplete (for example a relationship with an empty mandatory list).

### Transactions and read-only access

```python
before = len(model)
with model.transaction():
    model.create("IfcCartesianPoint", Coordinates=[0.0, 0.0])
assert len(model) == before + 1
try:
    with model.transaction():
        model.set(column, "Name", "temporary")
        raise RuntimeError("cancel")
except RuntimeError:
    pass
assert model.get(column, "Name") == "C-01"
model.begin()
model.delete(column)
model.rollback()
assert column in model

model.read_only = True
try:
    model.set(wall, "Name", "x")
except ifcforge.Error as e:
    print("read-only:", e)  # value: the model is open for reading only
model.read_only = False
```

Without a transaction each change is final. Between `begin()` and `commit()`, `rollback()` undoes every change, creations and deletions included. `with model.transaction():` commits at the end of the block, or rolls back if an exception leaves it. `read_only = True` refuses every change (SDAI read-only access), for code that must not alter a model it was given.

### The header

```python
header = model.info["header"]
for record in header:
    if record["name"] == "FILE_NAME":
        record["params"][2] = ["Jane Designer"]  # author
        record["params"][3] = ["Example Office"]  # organization
model.set_header(header)
```

`set_header` replaces every header record. `FILE_SCHEMA` must stay the schema of the model.

## Creating a model from nothing

`Model.new(schemas, schema)` starts an empty model of any registered schema. This builds a valid IFC4.3 project with units, a geometric context, site, building, storey and three walls:

```python
model = ifcforge.Model.new(schemas, "IFC4X3_ADD2")

def point(*xyz):
    return ref(model.create("IfcCartesianPoint", Coordinates=list(xyz)))

def direction(*xyz):
    return ref(model.create("IfcDirection", DirectionRatios=list(xyz)))

def placement(relative_to=None, x=0.0, y=0.0, z=0.0):
    axis = model.create("IfcAxis2Placement3D", Location=point(x, y, z))
    attrs = {"RelativePlacement": ref(axis)}
    if relative_to:
        attrs["PlacementRelTo"] = ref(relative_to)
    return model.create_from("IfcLocalPlacement", attrs)

person = model.create("IfcPerson", FamilyName="Designer")
org = model.create("IfcOrganization", Name="Example Office")
user = model.create("IfcPersonAndOrganization", ThePerson=ref(person), TheOrganization=ref(org))
app = model.create(
    "IfcApplication",
    ApplicationDeveloper=ref(org),
    Version="1.0",
    ApplicationFullName="ifcforge tour",
    ApplicationIdentifier="tour",
)
owner = ref(
    model.create(
        "IfcOwnerHistory",
        OwningUser=ref(user),
        OwningApplication=ref(app),
        CreationDate=1765324800,  # seconds since 1970 (IfcTimeStamp)
    )
)
units = [
    ref(model.create("IfcSIUnit", UnitType="LENGTHUNIT", Prefix="MILLI", Name="METRE")),
    ref(model.create("IfcSIUnit", UnitType="AREAUNIT", Name="SQUARE_METRE")),
    ref(model.create("IfcSIUnit", UnitType="VOLUMEUNIT", Name="CUBIC_METRE")),
    ref(model.create("IfcSIUnit", UnitType="PLANEANGLEUNIT", Name="RADIAN")),
]
world = model.create(
    "IfcAxis2Placement3D",
    Location=point(0.0, 0.0, 0.0),
    Axis=direction(0.0, 0.0, 1.0),  # Axis and RefDirection go together
    RefDirection=direction(1.0, 0.0, 0.0),
)
context = model.create(
    "IfcGeometricRepresentationContext",
    ContextType="Model",
    CoordinateSpaceDimension=3,
    Precision=1e-5,
    WorldCoordinateSystem=ref(world),
)
project = model.create(
    "IfcProject",
    GlobalId=new_guid(),
    OwnerHistory=owner,
    Name="Tour project",
    RepresentationContexts=[ref(context)],
    UnitsInContext=ref(model.create("IfcUnitAssignment", Units=units)),
)
site_place = placement()
site = model.create(
    "IfcSite", GlobalId=new_guid(), OwnerHistory=owner, Name="Site",
    ObjectPlacement=ref(site_place), CompositionType="ELEMENT",
)
building_place = placement(site_place)
building = model.create(
    "IfcBuilding", GlobalId=new_guid(), OwnerHistory=owner, Name="Building",
    ObjectPlacement=ref(building_place), CompositionType="ELEMENT",
)
storey_place = placement(building_place)
storey = model.create(
    "IfcBuildingStorey", GlobalId=new_guid(), OwnerHistory=owner, Name="Ground floor",
    ObjectPlacement=ref(storey_place), CompositionType="ELEMENT", Elevation=0.0,
)
for parent, child in [(project, site), (site, building), (building, storey)]:
    model.create(
        "IfcRelAggregates", GlobalId=new_guid(), OwnerHistory=owner,
        RelatingObject=ref(parent), RelatedObjects=[ref(child)],
    )
walls = [
    ref(model.create(
        "IfcWall", GlobalId=new_guid(), OwnerHistory=owner, Name=f"W-{i + 1:02}",
        ObjectPlacement=ref(placement(storey_place, x=5000.0 * i)), PredefinedType="STANDARD",
    ))
    for i in range(3)
]
model.create(
    "IfcRelContainedInSpatialStructure", GlobalId=new_guid(), OwnerHistory=owner,
    RelatedElements=walls, RelatingStructure=ref(storey),
)
report = model.validate()
assert report["valid"], report
model.save(os.path.join(OUT, "tour-new.ifc"))
```

The new model gets a header with today's time stamp and `ifcforge <version>` as the originating system; change it with `set_header`. Validation tells you exactly what a model still lacks: the first version of this example forgot that `Axis` and `RefDirection` of `IfcAxis2Placement3D` must be given together, and that an owner history with a `ChangeAction` needs a `LastModifiedDate`, and the report named both rules and instances.

## Authoring: one call per building block

`model.author` creates the project structure, extruded solids, meshes, elements with placement, shape and containment, openings, colours, property sets and georeferencing in one call each. Lengths are in metres, and the same calls work on IFC2X3, IFC4 and IFC4.3. Every operation is described in [authoring](authoring.md).

```python
with ifcforge.Model.new(schemas, "IFC4X3") as model:
    a = model.author
    ids = a.project(name="House", unit="mm")
    body = a.extrusion(profile={"rectangle": [5, 0.3]}, depth=3)
    wall = a.element(entity="IfcWall", items=[body["item"]], predefined_type="SOLIDWALL")
    hole = a.extrusion(profile={"rectangle": [1, 0.5]}, depth=2)
    a.opening(host=wall["element"], items=[hole["item"]], placement={"location": [0, 0, 0.9]})
    a.georeference(crs="EPSG:25832", latitude=45.0703, longitude=7.6869)

    mesh = model.mesh(wall["element"], coordinates="project")  # one triangle mesh, metres
    print(round(mesh["volume"], 3))  # 3.9: 4.5 m3 less the 0.6 m3 opening
    cut = ifcforge.mesh_boolean(mesh, other_mesh, "difference")  # also "union", "intersection"

print(ifcforge.crs_to_map("EPSG:25832", 45.0703, 7.6869))  # easting, northing, convergence...
print(ifcforge.crs_find(45.0703, 7.6869)["utm"])            # EPSG:32632
```

## Validating

```python
report = model.validate()  # instances against the schema, and every rule
print("valid:", report["valid"])
print(report["instances"]["checked"], "instances,", report["rules"]["evaluations"], "rule evaluations")
quick = model.validate(rules=False)  # types, bounds, references only

model.set(column, "GlobalId", None)  # mandatory attribute unset
bad = model.create("IfcDirection", DirectionRatios=[0.0, 0.0, 0.0])  # a WHERE rule fails
report = model.validate(max_items=20)
for d in report["instances"]["diagnostics"]:
    print(d["severity"], f"#{d['instance']}", d["message"])
for f in report["rules"]["failures"]:
    print(f["kind"], f["rule"], f"#{f['instance']}" if f["instance"] else "", f["message"])
one = model.validate_instance(bad)  # one instance alone
```

```
error #139 IFCCOLUMN.GlobalId: '$' for an attribute that is not OPTIONAL
WHERE rules MagnitudeGreaterZero #147 #147: IfcDirection.MagnitudeGreaterZero is violated
```

`validate(rules=True, max_items=1000, progress=None)` checks the model as it is now, edits included:

- **instances against the schema**: every attribute's type, enumeration items, SELECT members, aggregate sizes and uniqueness, references to existing instances of the right entity, mandatory attributes;
- **rules** (when `rules=True`): every WHERE rule of entities and types, UNIQUE rules, inverse cardinalities, derived attributes and bounds that depend on values, and every global rule, with the schema's own EXPRESS functions.

The report:

| Key | Content |
|---|---|
| `valid` | `True` when there is no error and no rule is violated. |
| `instances` | `checked`, `errors`, `warnings`, `unknown_types` (entity names the schema lacks), `diagnostics`: `[{"severity": "error" or "warning", "instance": id, "message"}]`. |
| `rules` | `instances`, `evaluations`, `violations`, `unknown` (rules that evaluate to UNKNOWN, which EXPRESS does not count as a violation), `errors` (rules that could not be evaluated), `not_evaluated`, `failures`: `[{"kind", "rule", "declared_in", "instance", "attribute", "outcome", "detail", "message"}]`. `None` with `rules=False`. |

`max_items` limits the diagnostics and failures listed (the counts are always complete). `validate_instance(id)` checks one instance alone, with its WHERE rules, inverse cardinalities and derived values (UNIQUE and global rules need the whole model).

## Writing

```python
# By extension: .ifc (STEP), .ifcXML, .ifcZIP (holding STEP).
model.save(os.path.join(OUT, "tour.ifc"))
model.save(os.path.join(OUT, "tour.ifcXML"))
model.save(os.path.join(OUT, "tour.ifcZIP"), progress=lambda s, d, t, x: None)

# In memory, any format.
step = model.to_bytes()  # STEP
xml = model.to_bytes(IFCXML)
zipped = model.to_bytes(IFCZIP)
zipped_xml = model.to_bytes(IFCZIP_XML)  # ifcZIP holding ifcXML

# Streamed, a piece at a time: to a file object or a function.
with open(os.path.join(OUT, "tour-streamed.ifcZIP"), "wb") as f:
    model.write_to(f, IFCZIP)
pieces = []
model.write_to(pieces.append, STEP)
assert b"".join(pieces) == step
```

| Format | Constant | `save` extension | What is written |
|---|---|---|---|
| STEP (ISO 10303-21) | `ifcforge.STEP` | `.ifc` | Unchanged instances byte for byte, changed ones encoded; the header. |
| ifcXML (ISO 10303-28) | `ifcforge.IFCXML` | `.ifcXML` | The encoding of the schema (IFC4 and later: attributes as XML attributes; IFC2x3: `iso_10303_28` with elements), the official namespace. |
| ifcZIP holding STEP | `ifcforge.IFCZIP` | `.ifcZIP` | One DEFLATE-compressed entry. |
| ifcZIP holding ifcXML | `ifcforge.IFCZIP_XML` | | |
| IFC5 (IFCX, alpha) | `ifcforge.IFCX` | `.ifcx` | The objects, their data and meshes as [IFCX](ifcx.md); migrate the model to IFC4.3 first. Opening IFCX gives an IFC4.3 model. |

- `save(path, progress=None)` picks the format from the extension.
- `to_bytes(format)` holds the whole output in memory: fine for small models.
- `write_to(out, format, progress=None)` streams: `out` is a binary file object or a function called with each piece (`bytes`). A socket, an HTTP response, a cloud upload... Nothing is held whole in memory, whatever the size of the model.

ifcXML numbers instances in document order: reading an ifcXML file back gives ids `1, 2, 3...`, with every reference kept. Strings with control characters cannot be written as ifcXML (XML 1.0 forbids them); see [coverage](coverage.md) for every format detail.

## Geometry

```python
with ifcforge.Model.open("house.ifc", schemas) as scene:
    where = scene.location()
    g = where["georeference"]
    print(where["units"]["lengthName"], where["coordinates"], g["crs"]["name"])
    print(round(g["eastings"], 3), round(g["northings"], 3), round(g["rotation"], 6), g["scale"])

    shapes = scene.geometry()
    triangles = sum(len(p["indices"]) // 3 for s in shapes for p in s["pieces"])
    print(len(shapes), "products,", triangles, "triangles")

    [wall] = scene.geometry(scene.instances_of("IfcWall")[:1])
    m = wall["placement"]  # 16 numbers by column: product -> map coordinates
    piece = wall["pieces"][0]
    x, y, z = piece["positions"][0:3]
    print(scene.entity_name(wall["product"]), piece["color"])
    print([round(v, 3) for v in (
        m[0] * x + m[4] * y + m[8] * z + m[12],
        m[1] * x + m[5] * y + m[9] * z + m[13],
        m[2] * x + m[6] * y + m[10] * z + m[14],
    )])

    # A product at a time, as it is meshed: for viewers and large models.
sizes = []
scene.stream_geometry(lambda s: sizes.append(sum(len(p["indices"]) // 3 for p in s["pieces"])))
print(len(sizes), "products streamed,", sum(sizes), "triangles")

with open(os.path.join(OUT, "scene.glb"), "wb") as f:
        scene.write_geometry_to(f, ifcforge.GEOMETRY_GLB)
    obj = scene.geometry_bytes(ifcforge.GEOMETRY_OBJ, coordinates="project", tolerance=0.005)
    assert obj.startswith(b"#")
    local = scene.geometry(coordinates="project", openings=False)
    assert len(local) == len(shapes)
```

```
MILLIMETRE map EPSG:32760
729013.349 9063992.685 1.047198 0.001
17 products, 1106 triangles
IfcWall [1, 1, 1, 1]
[729012.792, 9064001.32, 4.476]
11 products streamed, 1106 triangles
```

`location(**options)` gives the units, `coordinates` (`"map"` when the results are in map coordinates), `georeference` (`method`, `crs` with `name`, `geodeticDatum`, `verticalDatum`, `mapProjection`, `mapZone`, `wkt`...; `eastings`, `northings`, `orthogonalHeight`, `rotation` in radians, `scale`, `toMap`, `notes`), `site` (reference latitude, longitude, elevation) and `trueNorth`.

`geometry(ids=None, **options)` meshes the products given (every product when `None`): each shape has `product`, `placement` (16 numbers by column, from the product's coordinates to the output ones), `pieces` (`item`, `color` as [r, g, b, a] or `None`, `texture` or `None`, `positions` [x, y, z, ...] in metres, `uv` [s, t, ...] when textured, `indices` [i, j, k, ...]), `lines`, `texts` and `lights` (see [drawings](geometry.md#drawings)) and `errors`. Every product is listed, those with neither a body nor a drawing with `placement` `None` and no pieces (17 here, 11 with a body). Ask in batches to bound memory, or use `stream_geometry(on_shape, progress=None, **options)`, which calls `on_shape` with each product that has a body or a drawing as it is meshed, one engine for the whole model and one product in memory at a time; its `positions` are `array("f")`, `uv` `array("f")` or `None` (with `repeat`, (s, t), when textured) and `indices` `array("I")` (`GeometryParser` reads the same binary stream from any source). `texture(id, **options)` gives a texture's image (PNG or JPEG bytes; image files only with `textureDir`). `geometry_bytes(format, progress=None, **options)` and `write_geometry_to(out, format, progress=None, **options)` give every product as GLB (`GEOMETRY_GLB`) or OBJ (`GEOMETRY_OBJ`).

Options: `coordinates` (`"map"` or `"project"`), `tolerance` (metres, default 0.001), `angle` (radians, default 0.2), `openings` (default `True`), `spaces` (default `False`), `drawings` (lines, texts and lights; default `True`). What is read, and how map coordinates are computed, is in [geometry](geometry.md).

## Migrating to another IFC version

```python
older, report = model.migrate("IFC2X3", validate=True)
print(report["source_schema"], "->", report["target_schema"], report["verdict"])
for step in report["steps"]:
    print(step["from"], "->", step["to"], step["instances_written"], "written")
for change in report["changes"]:
    if change["loss"]:
        print(change["kind"], change["entity"], change.get("attribute"), change["count"], change["examples"])
print("valid after migration:", report["validation"]["valid"])
with open(os.path.join(OUT, "tour-2x3.migration.html"), "w", encoding="utf-8") as f:
    f.write(report["html"])
older.save(os.path.join(OUT, "tour-2x3.ifc"))
older.close()

newer, report = model.migrate("IFC4X3", memory_budget=64 << 20)
newer.close()

for change in ifcforge.migration_preview(schemas, "IFC4", "IFC2X3")[:5]:
    print(change["kind"], change["entity"], change.get("attribute"), "LOSS" if change["loss"] else "")
```

```
IFC4 -> IFC2X3 lossy
IFC4 -> IFC2X3 132 written
entity_dropped IfcRelDeclares None 2 [109, 111]
entity_dropped IfcProjectLibrary None 1 [110]
attribute_dropped IfcWall PredefinedType 1 [45]
valid after migration: True
```

`migrate(target, tables=True, memory_budget=0, validate=False, progress=None)` returns a new model and the report; the original model is unchanged. `target` is `"IFC2X2"`, `"IFC2X3"`, `"IFC4"`, `"IFC4X3"`, `"IFC4X4"`, a registry id or a `FILE_SCHEMA` name. The schemas of the source, the target and the versions in between must be available to `Schemas`.

The report: `source_schema`, `target_schema`, `verdict` (`unchanged`, `lossless`, `lossy`), `losses` and `invalidating` (occurrences), `steps` (one per IFC generation crossed, with `instances_read`, `instances_written`, `instances_created`, `instances_dropped`), `changes` (one per kind, entity and attribute: `kind`, `loss`, `entity`, `attribute`, `from`, `to`, `count`, `examples`, `step`, `explanation`), `validation` (with `validate=True`: `valid`, `errors`, `warnings`, `rules_violated`, `problems`) and `html` (a self-contained page). `migration_preview(schemas, source, target)` lists the changes from the schemas alone. What each kind means and how the conversion works is in [the model runtime](model.md#migrating-between-schema-versions).

## Federating models

```python
fed, report = ifcforge.federate(
    [arch, structure, mep],
    spatial="name",        # "separate", "globalid" (default) or "name"
    elements="globalid",   # "keep", "globalid" (default), "position" or "shape"
    tolerance=0.01,        # metres, for "name" elevations and "position"
    names=["arch.ifc", "structure.ifc", "mep.ifc"],
)
with fed:
    fed.save("project.ifc")
```

`ifcforge.federate(models, ...)` merges models of one project into a new model, the first being the base, and returns `(model, report)`; the models given are unchanged. The schemas of every model, and those of the generations in between, must be in their library. See [federation](federation.md) for what is merged and the keys of the report.

## Large files

A model needs memory for its index (about 20 bytes per instance), the instances you decode, and your edits. `memory_budget` caps all of them: beyond it, data is spilled to temporary files, or to your own device.

```python
class FileSpill:
    """A spill device: what exceeds the memory budget goes to this file."""

    def __init__(self, path):
        self.f = open(path, "w+b")

    def write(self, offset, data):
        self.f.seek(offset)
        self.f.write(data)

    def read(self, offset, size):
        self.f.seek(offset)
        return self.f.read(size)


schemas.set_spill(FileSpill(os.path.join(OUT, "spill.bin")))
with open(SCENE, "rb") as source:
    model = ifcforge.Model.from_file(source, schemas, memory_budget=1 << 20)
    for wall in model.instances_of("IfcWall"):
        model.set(wall, "Name", "renamed")
    with open(os.path.join(OUT, "tour-large.ifcZIP"), "wb") as out:
        model.write_to(out, IFCZIP)
    model.close()
schemas.set_spill(None)  # temporary files again
```

- `Model.open(path)` and `from_file(fileobj)` read the file a slice at a time and never copy it whole; `from_bytes` needs the bytes in memory.
- `set_spill(device)` applies to the models opened or created afterwards: `device.write(offset, data)` and `device.read(offset, size)` (returning exactly `size` bytes). Keep the device alive while those models live.
- Writing streams too (`save`, `write_to`).
- Measured on a 450 MiB IFC4 file (237,200 instances), opening, editing and saving through this binding peaks at about 33 MB; see [the model runtime](model.md#measurements).

## Errors

Every failure raises `ifcforge.Error`, whose `kind` tells what went wrong:

| `code` | `kind` | When |
|---|---|---|
| 1 | `io` | A file cannot be opened, read or written. |
| 2 | `read` | The content cannot be read (not STEP, ifcXML or ifcZIP; in strict mode, any reading problem). |
| 3 | `schema` | The schema is unknown or its file is missing; an entity or type name the schema does not have. |
| 4 | `not found` | No instance with that id. |
| 5 | `decode` | An instance of the file cannot be decoded (tolerant mode keeps going until you read it). |
| 6 | `value` | A value does not fit the attribute; an attribute the entity does not have; a change to a read-only model; a transaction misuse. |
| 7 | `evaluation` | A derived or inverse attribute cannot be evaluated. |
| 8 | `argument` | A wrong argument (bad JSON, a closed model...). |
| 9 | `internal` | A bug of ifcforge: please report it. |

The library never crashes on bad input: malformed files give diagnostics or errors.

## Reference

Module functions and constants:

| Name | Description |
|---|---|
| `version()` | The library version. |
| `registry()` | Every registered IFC schema. |
| `detect_schema(path_or_bytes)` | The registry id of the schema a file declares. |
| `migration_preview(schemas, source, target, tables=True)` | The changes of a migration, from the schemas. |
| `ref(id)`, `enum(item)`, `typed(type, value)` | Value builders. |
| `mesh_boolean(a, b, op="difference")` | Boolean of two triangle meshes ([authoring](authoring.md#meshes-and-booleans)). |
| `crs_info(crs)`, `crs_find(latitude, longitude, all_units=False, limit=20)`, `crs_to_latlon(crs, easting, northing)`, `crs_to_map(crs, latitude, longitude)`, `crs_map_conversion(crs, latitude, longitude, height=0, true_north=0, unit="m")` | Coordinate reference systems of the EPSG Dataset ([crs](crs.md)). |
| `STEP`, `IFCXML`, `IFCZIP`, `IFCZIP_XML`, `IFCX` | Output formats. |
| `Error` | The exception (`code`, `kind`). |

`Schemas(directory=None)`: `add_directory(dir)`, `add_text(id, text)`, `set_spill(device)`, `close()`.

`Model`:

| Member | Description |
|---|---|
| `Model.open(path, schemas, strict=False, memory_budget=0, progress=None)` | Opens a file. |
| `Model.from_bytes(data, schemas, ...)` | Opens bytes. |
| `Model.from_file(fileobj, schemas, ...)` | Opens a seekable file object, read while the model lives. |
| `Model.open_layers(paths, schemas, ...)` | Opens IFC5 (IFCX) files as layers of one IFC4.3 model, the first the weakest. |
| `Model.new(schemas, schema, memory_budget=0)` | An empty model. |
| `info`, `schema`, `set_header(records)` | Information and header. |
| `len(model)`, `ids()`, `iter(model)`, `id in model` | Instances. |
| `instances_of(entity, subtypes=True)`, `entity_name(id)`, `is_kind_of(id, entity)` | Finding instances. |
| `instance(id)`, `get(id, attribute)`, `used_in(id, role="")` | Reading. |
| `aggregate_len`, `aggregate_get`, `aggregate_add`, `aggregate_insert`, `aggregate_set`, `aggregate_remove` | Aggregates element by element. |
| `set(id, attribute, value)`, `unset(id, attribute)` | Changing attributes. |
| `create(entity, **attributes)`, `create_from(entity, dict)`, `delete(id)` | Creating and deleting. |
| `begin()`, `commit()`, `rollback()`, `transaction()`, `read_only` | Transactions and access. |
| `attributes(entity)`, `entity_info(entity)`, `type_info(name)`, `schema_info()` | The schema as data. |
| `validate(rules=True, max_items=1000, progress=None)`, `validate_instance(id, max_items=1000)` | Validation. |
| `save(path, progress=None)`, `to_bytes(format=STEP)`, `write_to(out, format=STEP, progress=None)` | Writing. |
| `migrate(target, tables=True, memory_budget=0, validate=False, progress=None)` | Migration. |
| `author`: `project`, `spatial`, `extrusion`, `mesh`, `element`, `opening`, `fill`, `color`, `properties`, `georeference`; geometry: `box`, `cylinder`, `cone`, `sphere`, `pyramid`, `revolution`, `sweep`, `pipe`, `polyline`, `circle`, `nurbs_curve`, `composite_curve`, `nurbs_surface`, `brep`, `advanced_brep`, `transform`, `boolean`, `half_space`, `clip`, `instance`, `tessellate`, `measure`, `item_mesh`; `run(op, **args)` | High-level authoring ([authoring](authoring.md)). |
| `mesh(product, **options)` | A product's shape as one triangle mesh. |
| `location(**options)`, `geometry(ids=None, **options)`, `geometry_bytes(format=GEOMETRY_GLB, progress=None, **options)`, `write_geometry_to(out, format=GEOMETRY_GLB, progress=None, **options)`, `stream_geometry(on_shape, progress=None, **options)`, `texture(id, **options)` | Geometry: georeferencing, shapes, GLB and OBJ, texture images. |
| `close()`, `with` | Freeing. |
