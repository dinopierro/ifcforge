# ifcforge for .NET

This guide explains everything the .NET binding can do with an IFC file: open it in any format, find and read every piece of information it holds, change it, create new data, validate it, save it in any format, and migrate it to another IFC version. Every example on this page is part of [`bindings/dotnet/Ifcforge.Examples/Tour.cs`](../bindings/dotnet/Ifcforge.Examples/Tour.cs), which runs on the buildingSMART samples on every change, so the code here works as written.

The binding is one C# file over the ifcforge C library (P/Invoke), for .NET 10, with no dependency beyond the runtime: values are `System.Text.Json.Nodes` nodes. The same functions exist in [Python](python.md), [JavaScript](javascript.md) and [C](c-api.md).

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

1. **The library.** Download `ifcforge-library-<version>-<system>` from the [latest release](https://github.com/dinopierro/ifcforge/releases/latest): it holds `lib/libifcforge.dylib` (macOS), `lib/libifcforge.so` (Linux) or `lib/ifcforge.dll` (Windows), the header and `bindings/dotnet`. Or build it: `cargo build --release -p ifcforge-ffi` gives it in `target/release/`.
2. **The binding.** Reference `bindings/dotnet/Ifcforge/Ifcforge.csproj` from your project (`<ProjectReference Include=".../Ifcforge.csproj" />`), or copy `Ifcforge.cs` into it.
3. **Where the library is found.** The path in the `IFCFORGE_LIBRARY` environment variable, else the usual .NET native library search (next to your application, then the system paths): copy the library to your output directory, for example with `<None Include="lib/libifcforge.dylib" CopyToOutputDirectory="PreserveNewest" />`.
4. **The schemas.** The EXPRESS files are copyrighted by buildingSMART and are not distributed with ifcforge. `scripts/fetch-schemas.sh` downloads them into `schemas/` and checks their SHA-256; `ifcforge check` downloads the ones it needs into its cache. `Ifc.Registry()` lists every version with its pinned URL and checksum.

Run the tour: `dotnet run --project bindings/dotnet/Ifcforge.Examples -- <repository> <output directory>`.

```csharp
using Ifcforge;
using System.Text.Json.Nodes;

Console.WriteLine($"ifcforge {Ifc.Version}");
foreach (var entry in Ifc.Registry())
    if ((string)entry!["status"]! == "current")
        Console.WriteLine($"{entry["id"]} {entry["file_schema"]!.ToJsonString()} {entry["release"]}");
Console.WriteLine(Ifc.DetectSchema(Sample));                  // IFC4_ADD2_TC1
Check(Ifc.DetectSchema(File.ReadAllBytes(Sample)) == "IFC4_ADD2_TC1", "detect from bytes");
```

```
ifcforge 0.6.0
IFC2X3_TC1 ["IFC2X3","IFC2X3_TC1","IFC2X3_FINAL"] IFC2x3 TC1
IFC4_ADD2_TC1 ["IFC4","IFC4_ADD2_TC1"] IFC4 Addendum 2 TC1 (ISO 16739-1:2018)
IFC4X3_ADD2 ["IFC4X3_ADD2"] IFC4.3 ADD2 (ISO 16739-1:2024)
IFC4_ADD2_TC1
```

`Ifc.Registry()` returns one object per IFC version: `id` (the name of its `.exp` file), `file_schema` (the names a file can declare in `FILE_SCHEMA`), `release`, `status`, `file`, `url`, `sha256`. `Ifc.DetectSchema(path)` and `Ifc.DetectSchema(bytes)` read the header of a file (inside an ifcZIP too) and return the id of the schema it needs. (`Check` in the examples is the tour's own assertion helper.)

## Concepts

| Type | What it is |
|---|---|
| `Schemas` | The EXPRESS schemas available: a directory of `<id>.exp` files, and texts you add. Compiled when first needed, shared by every model opened with it. `IDisposable`. |
| `Model` | One IFC population: the instances of a file you opened, or of a new model. You read, change, validate, write and migrate it. `IDisposable`. |
| instance id | A `ulong`: the `#123` of the STEP file. Ids are stable while the model lives; new instances get new ids. |
| value | A `JsonNode?` in the JSON form of the C API: `null`, numbers, strings, arrays, and small objects for references (`{"ref":12}`), enumeration items (`{"enum":"ELEMENT"}`) and typed values (`{"type":"IFCLABEL","value":"a"}`). See [Values](#values). |
| `IfcException` | Every failure: `Code` (an `IFC_ERR_*` number) and `Kind` (`io`, `read`, `schema`, `not found`, `decode`, `value`, `evaluation`, `argument`, `internal`). |
| `IfcProgress` | `delegate void IfcProgress(string stage, ulong done, ulong total, string detail)`. |
| `IfcFormat` | `Step`, `IfcXml`, `IfcZip`, `IfcZipXml`, `Ifcx`. |

Rules that hold everywhere:

- Names of entities, attributes and types are not case-sensitive (`IfcWall`, `IFCWALL`).
- Nothing in the library is IFC-version specific: every registered IFC version (IFC2x3, IFC4, IFC4.3, and the earlier and intermediate releases) works the same way, driven by its schema.
- A `Schemas` and the models opened with it must be used by one thread at a time. Different `Schemas` objects can run in parallel threads.
- `Dispose` (or `using`) frees a model or a library at once; otherwise the finalizer does.
- A model never holds the whole file in memory unless you ask for it: the file is indexed (about 20 bytes per instance) and each instance is decoded when you read it. See [Large files](#large-files).
- A `JsonNode` can belong to one parent only: when you reuse a node in several new objects, pass `node.DeepClone()`.

## Opening a file

```csharp
var schemas = new Schemas(Path.Combine(Root, "schemas"));     // <dir>/<id>.exp
schemas.AddDirectory(Path.Combine(Root, "schemas"));          // more directories
schemas.AddText("IFC4_ADD2_TC1", File.ReadAllText(Path.Combine(Root, "schemas", "IFC4_ADD2_TC1.exp")));
```

`new Schemas(directory)` looks for `<directory>/<id>.exp` (`IFC2X3_TC1`, `IFC4_ADD2_TC1`, `IFC4X3_ADD2`...). `AddDirectory` adds more places, `AddText(id, text)` gives a schema text directly (from a database, an embedded resource, the network). `new Schemas()` starts empty.

A model is opened from a path, from bytes, or from any seekable stream. The format (STEP, ifcXML, ifcZIP holding either) and the schema are recognized from the content, not from the extension.

```csharp
// From a path: STEP, ifcXML or ifcZIP, recognized from the content.
var model = Model.Open(Sample, schemas);
Console.WriteLine($"{model.Count} instances");

// With a memory budget and progress.
IfcProgress progress = (stage, done, total, detail) =>
    Console.Write(total > 0 ? $"\r{stage}: {100 * done / total}%" : $"\r{stage}: {done}");
using (var big = Model.Open(Sample, schemas, memoryBudget: 64UL << 20, progress: progress))
    Console.WriteLine();

// From bytes held in memory.
using (var fromBytes = Model.FromBytes(File.ReadAllBytes(Sample), schemas))
    Check(fromBytes.Count == model.Count, "from bytes");

// From any seekable stream, read a slice at a time while the model lives.
using (var stream = File.OpenRead(Sample))
using (var streamed = Model.FromStream(stream, schemas))
    Check(streamed.Count == model.Count, "from a stream");

// Strict reading: any reading problem is an error.
using (var strict = Model.Open(Sample, schemas, strict: true))
    Check((long)strict.Info["reading_errors"]! == 0, "strict");

// Errors.
try
{
    Model.Open(Path.Combine(Out, "missing.ifc"), schemas);
}
catch (IfcException e)
{
    Console.WriteLine($"{e.Kind} {e.Code} {e.Message}");      // io 1 i/o: cannot open ...
}
```

| Parameter | Meaning |
|---|---|
| `strict` | `false` (default): tolerant reading, problems are counted in `Info["reading_errors"]` and `Info["reading_warnings"]` and what can be read is read. `true`: the first reading problem is an error. |
| `memoryBudget` | Bytes for the structures that grow with the file and with your edits (index, decoded instances, edit log). `0`: no limit. What exceeds it is spilled to temporary files or to the stream given with `Schemas.SetSpill`. |
| `progress` | Called while working; `total` is 0 when unknown. Exceptions thrown in it are ignored. |

`FromStream` keeps the stream and reads from it while the model lives, a slice at a time: an archive entry, a network stream, a decrypting stream. The stream must be seekable and readable; keep it open until the model is disposed.

Progress stages you will see:

| Operation | Stages |
|---|---|
| Opening | `reading`; `decompressing` for an ifcZIP whose entry is compressed; `transcoding ifcXML` for ifcXML |
| `Validate` | `checking instances`, `indexing references`, `evaluating rules`, `comparing UNIQUE values`, `evaluating global rules` |
| `Save`, `WriteTo` | `writing` (instances written of the total) |
| `Migrate` | `converting instances` (the detail names the step, e.g. `IFC4 -> IFC2X3`), `reading`, `opening the result`, and the validation stages when `validate: true` |

## Model information and header

```csharp
JsonObject info = model.Info;
Console.WriteLine($"{info["schema"]} {info["format"]} {info["instances"]}");
foreach (var record in info["header"]!.AsArray())
    Console.WriteLine($"{record!["name"]} {record["params"]!.ToJsonString()}");
var fileName = info["header"]!.AsArray().First(r => (string)r!["name"]! == "FILE_NAME")!;
Console.WriteLine($"author: {fileName["params"]![2]!.ToJsonString()} application: {fileName["params"]![5]}");
Check(model.Schema == "IFC4", "schema");
```

```
IFC4 STEP (ISO 10303-21) 127
FILE_DESCRIPTION [["ViewDefinition [ReferenceView_V1.2]"],"2;1"]
FILE_NAME ["building_element_configuration_wall.ifc","2011-12-12T22:18:35",["Architect"],["Test Office"],"IFC Engine DLL version 1.03 beta","RDF - Test Application - 0.10","The authorising person"]
FILE_SCHEMA [["IFC4"]]
```

`model.Info` is a `JsonObject`:

| Key | Content |
|---|---|
| `schema` | The schema name (`IFC2X3`, `IFC4`, `IFC4X3_ADD2`...); also `model.Schema`. |
| `format` | `STEP (ISO 10303-21)`, `ifcXML (ISO 10303-28)`, `ifcZIP holding ...`, or `new`. |
| `instances` | The number of instances; also `model.Count`. |
| `header` | The header records: `[{"name":"FILE_DESCRIPTION","params":[...]}, {"name":"FILE_NAME",...}, {"name":"FILE_SCHEMA",...}]`, the parameters as [values](#values). |
| `sections` | The DATA sections (several in STEP edition 3). |
| `reading_errors`, `reading_warnings`, `transcoding_errors` | Problems met while reading (tolerant mode). |
| `read_only`, `in_transaction` | The access state. |

`FILE_NAME` parameters are, in order: name, time stamp, authors (array), organizations (array), preprocessor version, originating system, authorization. Change the header with `SetHeader` (see [The header](#the-header)).

## Finding instances

```csharp
Console.WriteLine(model.Count);                               // every instance
ulong[] ids = model.Ids();                                    // in file order
Check(model.Contains(ids[0]) && !model.Contains(999999), "contains");

ulong[] walls = model.InstancesOf("IfcWall");                 // IfcWall and its subtypes
ulong[] exact = model.InstancesOf("IfcWall", subtypes: false); // IfcWall only
ulong[] elements = model.InstancesOf("IfcBuildingElement");   // any abstract supertype

ulong wall = walls[0];
Console.WriteLine(model.EntityName(wall));                    // IfcWall
Check(model.IsKindOf(wall, "IfcProduct") && !model.IsKindOf(wall, "IfcSpace"), "kind of");

// A census of the model.
var census = ids.GroupBy(model.EntityName).OrderByDescending(g => g.Count()).Take(5);
foreach (var g in census)
    Console.WriteLine($"{g.Count(),6} {g.Key}");
```

| Member | Returns |
|---|---|
| `Count` | The number of instances. |
| `Ids()` | Every id, in file order (new instances at the end). |
| `Contains(id)` | Whether the instance exists. |
| `InstancesOf(entity, subtypes = true)` | The ids of the instances of `entity`; with `subtypes: false`, of that entity only. Any entity works, abstract ones included (`IfcElement`, `IfcProduct`, `IfcRoot`...). An unknown entity name throws. |
| `EntityName(id)` | The entity of an instance (`IfcWall`); `A+B` for a complex instance. |
| `IsKindOf(id, entity)` | Whether the instance is an `entity` or one of its subtypes. |

`InstancesOf` reads only the index: it is fast on any file size. LINQ works directly on the arrays.

## Reading attributes

```csharp
// Every explicit attribute at once.
JsonObject inst = model.Instance(wall);
Console.WriteLine($"{inst["id"]} {inst["type"]}");
foreach (var (name, value) in inst["attributes"]!.AsObject())
    Console.WriteLine($"  {name} = {value?.ToJsonString() ?? "null"}");

// One attribute: explicit, derived or inverse.
Console.WriteLine(model.Get(wall, "Name"));                   // Wall for Test Example
Console.WriteLine(model.Get(wall, "ObjectPlacement")!.ToJsonString()); // {"ref":46}
Console.WriteLine(model.Get(wall, "PredefinedType") is null); // True: $
Console.WriteLine(model.Get(wall, "IsDefinedBy")!.ToJsonString());     // [{"ref":60}]
Console.WriteLine(model.Get(wall, "IfcRoot.Name"));           // qualified by the declaring entity

// Values as they come back.
ulong placement = (ulong)model.Get(wall, "ObjectPlacement")!["ref"]!;
ulong relative = (ulong)model.Get(placement, "RelativePlacement")!["ref"]!;
ulong location = (ulong)model.Get(relative, "Location")!["ref"]!;
double[] xyz = model.Get(location, "Coordinates")!.AsArray().Select(x => (double)x!).ToArray();
Console.WriteLine(string.Join(", ", xyz));                    // 0, 0, 0
Console.WriteLine((long)model.Get(location, "Dim")!);         // 3: derived, evaluated

// Aggregates element by element.
ulong rel = (ulong)model.Get(wall, "IsDefinedBy")![0]!["ref"]!;
Console.WriteLine($"{model.AggregateLength(rel, "RelatedObjects")} {model.AggregateGet(rel, "RelatedObjects", 0)!.ToJsonString()}");

// Who references an instance.
Console.WriteLine(string.Join(" ", model.UsedIn(wall)));
Console.WriteLine(string.Join(" ", model.UsedIn(wall, "IfcRelContainedInSpatialStructure.RelatedElements")));
```

```
45 IfcWall
  GlobalId = "3ZYW59sxj8lei475l7EhLU"
  OwnerHistory = {"ref":2}
  Name = "Wall for Test Example"
  Description = "Description of Wall"
  ObjectType = null
  ObjectPlacement = {"ref":46}
  Representation = {"ref":48}
  Tag = null
  PredefinedType = null
```

- `Instance(id)` gives `{"id", "type", "attributes"}` with every **explicit** attribute in schema order, inherited ones first.
- `Get(id, name)` gives **any** attribute:
  - **explicit** attributes, as stored;
  - **derived** attributes (`DERIVE`: `IfcCartesianPoint.Dim`, `IfcSIUnit.Dimensions`...), evaluated with the EXPRESS functions of the schema;
  - **inverse** attributes (`INVERSE`: `IsDefinedBy`, `ContainedInStructure`, `IsDecomposedBy`, `HasOpenings`, `HasAssociations`, `IsTypedBy`...), found from the references of the whole file. This is how you navigate from an element to its relationships.
- `"ENTITY.Name"` names the attribute of a given supertype.
- An attribute name that the entity does not have throws (`Kind == "value"`), never a silent `null`.
- `AggregateLength` (0 when unset) and `AggregateGet(id, name, index)` read one element of a list without building the whole list.
- `UsedIn(id)` lists the instances that reference `id` through any attribute; `UsedIn(id, "ENTITY.attribute")` only through that attribute (SDAI `USEDIN`).

Reading typed .NET values from nodes: `(string?)node`, `(double)node`, `(long)node`, `(ulong)node["ref"]!`, `node.AsArray()`, `node.AsObject()`.

## Values

| In the file | `JsonNode` | Notes |
|---|---|---|
| `$` (unset) | `null` | |
| `*` (derived in a subtype) | `{"derived":true}` | Read only. |
| `12` (INTEGER) | `12` | `(long)node` |
| `1.5` (REAL) | `1.5` | `(double)node` |
| `'text'` (STRING) | `"text"` | Decoded to Unicode. `(string)node` |
| `.ELEMENT.` (enumeration) | `{"enum":"ELEMENT"}` | |
| `.T.`, `.F.`, `.U.` (BOOLEAN, LOGICAL) | `{"enum":"T"}`, `{"enum":"F"}`, `{"enum":"U"}` | |
| `#12` (reference) | `{"ref":12}` | `(ulong)node["ref"]!` |
| `(1.,2.,3.)` (LIST, SET, BAG, ARRAY) | `[1.0,2.0,3.0]` | Nested arrays for lists of lists. |
| `IFCLABEL('a')` (a typed value in a SELECT) | `{"type":"IFCLABEL","value":"a"}` | The type name comes back in upper case. |
| BINARY | `{"binary":"1F","bits":5}` | |

This function tells what any value is:

```csharp
static string Describe(Model model, JsonNode? v) => v switch
{
    null => "unset ($)",
    JsonArray a => "list of " + string.Join(", ", a.Select(x => Describe(model, x))),
    JsonObject o when o["ref"] is not null => $"instance #{o["ref"]} ({model.EntityName((ulong)o["ref"]!)})",
    JsonObject o when o["enum"] is not null => $"enumeration item {o["enum"]}",
    JsonObject o when o["type"] is not null => $"{o["type"]} value {Describe(model, o["value"])}",
    JsonObject o when o["binary"] is not null => $"binary {o["binary"]} ({o["bits"]} bits)",
    JsonObject o when o["derived"] is not null => "derived (*)",
    JsonValue x when x.TryGetValue(out string? s) => $"string \"{s}\"",
    JsonValue x when x.ToJsonString().Contains('.') || x.ToJsonString().Contains('E') => $"real {x}",
    JsonValue x => $"integer {x}",
    _ => v.ToJsonString(),
};
```

```
Reference -> IFCIDENTIFIER value string ""
AcousticRating -> IFCLABEL value string ""
FireRating -> IFCLABEL value string ""
```

When you only want the data, this helper gives plain .NET values: BOOLEAN and LOGICAL items as `bool` or `null`, other enumeration items as strings, typed values as their content:

```csharp
static object? Plain(JsonNode? v) => v switch
{
    null => null,
    JsonObject o when o["enum"] is not null => (string)o["enum"]! switch
    {
        "T" => true,
        "F" => false,
        "U" => null,
        var item => item,
    },
    JsonObject o when o["type"] is not null => Plain(o["value"]),
    JsonArray a => a.Select(Plain).ToList(),
    JsonValue x when x.TryGetValue(out string? s) => s,
    JsonValue x when x.TryGetValue(out long l) => l,
    JsonValue x => (double)x,
    _ => v.ToJsonString(),
};
```

When **setting** values, the declared type of the attribute fills in what is missing, so most values are given plainly (see [Changing a model](#changing-a-model)).

## Querying a model: recipes

IFC keeps most information in relationship instances (`IfcRel...`). The inverse attributes lead from an object to its relationships, and the relationship's attributes lead to the other side. This helper gives the ids in a reference or an array of references:

```csharp
static IEnumerable<ulong> Refs(JsonNode? value) => value switch
{
    JsonObject o when o["ref"] is not null => new[] { (ulong)o["ref"]! },
    JsonArray a => a.OfType<JsonObject>().Where(x => x["ref"] is not null).Select(x => (ulong)x["ref"]!),
    _ => Array.Empty<ulong>(),
};
```

### The spatial structure

Project, site, building, storeys and spaces are decomposed with `IfcRelAggregates` (`IsDecomposedBy` → `RelatedObjects`); elements are placed in a spatial element with `IfcRelContainedInSpatialStructure` (`ContainsElements` → `RelatedElements`).

```csharp
void Tree(ulong i, int depth)
{
    Console.WriteLine($"{new string(' ', 2 * depth)}#{i} {model.EntityName(i)} {model.Get(i, "Name")}");
    foreach (ulong rel in Refs(model.Get(i, "IsDecomposedBy")))
        foreach (ulong child in Refs(model.Get(rel, "RelatedObjects")))
            Tree(child, depth + 1);
    if (model.IsKindOf(i, "IfcSpatialStructureElement"))
        foreach (ulong rel in Refs(model.Get(i, "ContainsElements")))
            foreach (ulong e in Refs(model.Get(rel, "RelatedElements")))
                Console.WriteLine($"{new string(' ', 2 * depth + 2)}#{e} {model.EntityName(e)}");
}
foreach (ulong project in model.InstancesOf("IfcProject"))
    Tree(project, 0);

// Where an element is: its storey (or other spatial element).
ulong storey = Refs(model.Get(wall, "ContainedInStructure"))
    .Select(rel => (ulong)model.Get(rel, "RelatingStructure")!["ref"]!).First();
```

```
#1 IfcProject Default Project
  #31 IfcSite Default Site
    #34 IfcBuilding Default Building
      #38 IfcBuildingStorey Default Building Storey
        #45 IfcWall
        #102 IfcWindow
```

In IFC4.3, `IfcSpatialStructureElement` also covers facilities (bridges, roads, railways) and their parts; the same code walks them.

### Property sets and quantities

Properties are attached with `IfcRelDefinesByProperties` (`IsDefinedBy` → `RelatingPropertyDefinition`), which points to an `IfcPropertySet` (`HasProperties`) or an `IfcElementQuantity` (`Quantities`).

```csharp
static Dictionary<string, Dictionary<string, object?>> PropertySets(Model model, ulong obj)
{
    var result = new Dictionary<string, Dictionary<string, object?>>();
    foreach (ulong rel in Refs(model.Get(obj, "IsDefinedBy")))
    {
        if (!model.IsKindOf(rel, "IfcRelDefinesByProperties")) continue;
        // A reference, or (IFC4 and later) a typed set of references.
        var definition = model.Get(rel, "RelatingPropertyDefinition");
        foreach (ulong pset in Refs(definition is JsonObject d && d["type"] is not null ? d["value"] : definition))
        {
            var values = new Dictionary<string, object?>();
            if (model.IsKindOf(pset, "IfcPropertySet"))
            {
                foreach (ulong p in Refs(model.Get(pset, "HasProperties")))
                    if (model.IsKindOf(p, "IfcPropertySingleValue"))
                        values[(string)model.Get(p, "Name")!] = Plain(model.Get(p, "NominalValue"));
            }
            else if (model.IsKindOf(pset, "IfcElementQuantity"))
            {
                foreach (ulong q in Refs(model.Get(pset, "Quantities")))
                {
                    var attrs = model.Instance(q)["attributes"]!.AsObject();
                    values[(string)attrs["Name"]!] = Plain(attrs.First(a => a.Key.EndsWith("Value")).Value);
                }
            }
            result[(string)model.Get(pset, "Name")!] = values;
        }
    }
    return result;
}
```

```
Pset_WallCommon: Reference=, AcousticRating=, FireRating=, Combustible=False, SurfaceSpreadOfFlame=, ThermalTransmittance=0.24, IsExternal=True, ExtendToStructure=False, LoadBearing=False, Compartmentation=False
```

`RelatingPropertyDefinition` is a reference in most files; in IFC4 and later it may be a set of property sets (`IfcPropertySetDefinitionSet`, read as `{"type":"IFCPROPERTYSETDEFINITIONSET","value":[refs]}`), which the code above handles. Other property kinds (`IfcPropertyEnumeratedValue.EnumerationValues`, `IfcPropertyBoundedValue.UpperBoundValue`/`LowerBoundValue`, `IfcPropertyListValue.ListValues`, `IfcPropertyTableValue`, `IfcComplexProperty.HasProperties`) are read by their attributes. Type objects carry property sets in `HasPropertySets`.

### Types, materials, openings, placements

```csharp
foreach (ulong rel in Refs(model.Get(wall, "IsTypedBy")))
    Console.WriteLine($"type: {model.Get((ulong)model.Get(rel, "RelatingType")!["ref"]!, "Name")}");
foreach (ulong rel in Refs(model.Get(wall, "HasAssociations")))
    if (model.IsKindOf(rel, "IfcRelAssociatesMaterial"))
        Console.WriteLine($"material: {model.EntityName((ulong)model.Get(rel, "RelatingMaterial")!["ref"]!)}");
foreach (ulong rel in Refs(model.Get(wall, "HasOpenings")))
{
    ulong opening = (ulong)model.Get(rel, "RelatedOpeningElement")!["ref"]!;
    foreach (ulong fill in Refs(model.Get(opening, "HasFillings")))
    {
        ulong filler = (ulong)model.Get(fill, "RelatedBuildingElement")!["ref"]!;
        Console.WriteLine($"opening filled by {model.EntityName(filler)} {model.Get(filler, "Name")}");
    }
}

// The absolute position of a placement (translations only).
(double, double, double) Origin(ulong? placement)
{
    double x = 0, y = 0, z = 0;
    while (placement is ulong p)
    {
        ulong rel = (ulong)model.Get(p, "RelativePlacement")!["ref"]!;
        var c = model.Get((ulong)model.Get(rel, "Location")!["ref"]!, "Coordinates")!.AsArray();
        x += (double)c[0]!;
        y += (double)c[1]!;
        z += c.Count > 2 ? (double)c[2]! : 0;
        placement = Refs(model.Get(p, "PlacementRelTo")).Cast<ulong?>().FirstOrDefault();
    }
    return (x, y, z);
}
```

- **Type**: `IsTypedBy` (IFC4 and later) → `IfcRelDefinesByType.RelatingType`; in IFC2x3 the `IfcRelDefinesByType` is among `IsDefinedBy`.
- **Material**: `HasAssociations` → `IfcRelAssociatesMaterial.RelatingMaterial`: an `IfcMaterial`, a layer set usage, a profile set, a constituent set or a list; follow their attributes. Classifications are `IfcRelAssociatesClassification` in the same list.
- **Openings**: `HasOpenings` → `IfcRelVoidsElement.RelatedOpeningElement` → `HasFillings` → `IfcRelFillsElement.RelatedBuildingElement`.
- **Placement**: a chain of `IfcLocalPlacement`; a full transformation also uses `Axis` and `RefDirection`.
- **Shape**: `Representation` → `IfcProductDefinitionShape.Representations` → `IfcShapeRepresentation` (`RepresentationIdentifier`, `RepresentationType`, `Items`). ifcforge reads every geometric entity as data; it does not compute meshes.

### Finding instances by value

```csharp
var byGuid = model.InstancesOf("IfcRoot").ToDictionary(i => (string)model.Get(i, "GlobalId")!);
Check(byGuid[(string)model.Get(wall, "GlobalId")!] == wall, "by GlobalId");
var named = model.InstancesOf("IfcProduct").Where(i => ((string?)model.Get(i, "Name") ?? "").Contains("Wall")).ToList();
var external = model.InstancesOf("IfcElement")
    .Where(i => PropertySets(model, i).TryGetValue("Pset_WallCommon", out var p)
                && p.TryGetValue("IsExternal", out var v) && v is true)
    .ToList();
```

There is no query language: combine `InstancesOf` with `Get` and LINQ. Build a dictionary once when you look up many values. `InstancesOf` is answered from the index; each `Get` decodes one instance (cached), and inverse attributes use a reverse index built once.

## The schema as data

```csharp
foreach (var a in model.Attributes("IfcWall"))
    Console.WriteLine($"{a!["index"]?.ToString() ?? "-"} {a["name"]} {a["kind"]} {a["type"]} {((bool)a["optional"]! ? "OPTIONAL" : "")}");
var info = model.EntityInfo("IfcWall");
Console.WriteLine($"{info["supertypes"]!.ToJsonString()} {info["subtypes"]!.ToJsonString()} {info["abstract"]} {info["where_rules"]!.ToJsonString()}");
Console.WriteLine(model.TypeInfo("IfcWallTypeEnum")["items"]!.ToJsonString());
Console.WriteLine(model.TypeInfo("IfcValue").ToJsonString());   // select: members
Console.WriteLine(model.TypeInfo("IfcLabel").ToJsonString());   // defined: underlying
var schema = model.SchemaInfo();
foreach (var rule in schema["global_rules"]!.AsArray())
    Console.WriteLine($"rule {rule!["name"]} on {rule["entities"]!.ToJsonString()}");
```

```
0 GlobalId explicit IfcGloballyUniqueId
1 OwnerHistory explicit IfcOwnerHistory OPTIONAL
...
- ContainedInStructure inverse SET [0:1] OF IfcRelContainedInSpatialStructure FOR RelatedElements OPTIONAL
["IfcBuildingElement"] ["IfcWallElementedCase","IfcWallStandardCase"] false ["CorrectPredefinedType","CorrectTypeAssigned"]
["MOVABLE","PARAPET","PARTITIONING","PLUMBINGWALL","SHEAR","SOLIDWALL","STANDARD","POLYGONAL","ELEMENTEDWALL","USERDEFINED","NOTDEFINED"]
{"kind":"select","members":["IfcDerivedMeasureValue","IfcMeasureValue","IfcSimpleValue"],"name":"IfcValue","where_rules":[]}
{"kind":"defined","name":"IfcLabel","underlying":"STRING(255)","where_rules":[]}
rule IfcRepresentationContextSameWCS on ["IfcGeometricRepresentationContext"]
rule IfcSingleProjectInstance on ["IfcProject"]
```

| Member | Returns |
|---|---|
| `Attributes(entity)` | Every attribute, inherited ones included: `name`, `entity` (where declared), `kind` (`explicit`, `derived`, `inverse`), `index` (position in the STEP record, `null` for derived and inverse), `type`, `optional`. |
| `EntityInfo(entity)` | `name`, `abstract`, `supertypes`, `subtypes`, `attributes`, `where_rules`, `unique_rules` (`label`, `attributes`). |
| `TypeInfo(name)` | `kind`: `defined` with `underlying`, `enumeration` with `items`, `select` with `members`; and `where_rules`. |
| `SchemaInfo()` | `name`, `entities`, `types`, `global_rules` (`name`, `entities`, `where_rules`). |

## Changing a model

Every change is checked against the schema when you make it: types, enumeration items, SELECT members, the entity of referenced instances. Rules that involve several instances are checked by [validation](#validating), so that a model can be built step by step. Changes are an overlay on the file that was read: unchanged instances are written back byte for byte.

### Setting attributes

```csharp
model.Set(wall, "Name", "Wall W-01");                     // IfcLabel: a string
model.Set(wall, "Description", (JsonNode?)null);          // null unsets ($)
model.Unset(wall, "Tag");
model.Set(wall, "PredefinedType", "SOLIDWALL");           // an enumeration: a string...
model.Set(wall, "PredefinedType", Ifc.Enum("SOLIDWALL")); // ...or {"enum": ...}
```

`Set` has overloads for `string`, `long`, `double` and `JsonNode?`; cast `null` to `JsonNode?` to unset, or call `Unset`.

| Declared type | Give | Example |
|---|---|---|
| STRING and its defined types (`IfcLabel`, `IfcText`, `IfcIdentifier`, `IfcGloballyUniqueId`...) | a `string` | `"Wall W-01"` |
| INTEGER, REAL, NUMBER and their defined types | a `long` or `double` | `3000.0` |
| BOOLEAN, LOGICAL | `JsonValue.Create(true)`, or `Ifc.Enum("T")`, `Ifc.Enum("U")` | |
| an enumeration | the item as a `string`, or `Ifc.Enum(item)` | `"SOLIDWALL"` |
| an entity, or a SELECT of entities | `Ifc.Ref(id)` | `Ifc.Ref(46)` |
| a SELECT with defined types (`IfcValue`...) | `Ifc.Typed(type, value)` | `Ifc.Typed("IfcLabel", "REI 60")` |
| LIST, SET, BAG, ARRAY | a `JsonArray` | `new JsonArray(0.0, 0.0, 1.0)` |
| BINARY | `new JsonObject { ["binary"] = "1F", ["bits"] = 5 }` | |
| anything optional | `null` | |

What is refused, with the message you get:

```csharp
var refused = new (string, JsonNode?)[]
{
    ("Name", 12),                             // not a string
    ("PredefinedType", "ROUND"),              // not an item of IfcWallTypeEnum
    ("GlobalId", "short"),                    // IfcGloballyUniqueId is 22 characters
    ("ObjectPlacement", Ifc.Ref(wall)),       // an IfcWall is not an IfcObjectPlacement
    ("IsDefinedBy", new JsonArray()),         // inverse attributes follow the relationships
};
foreach (var (attribute, value) in refused)
{
    try { model.Set(wall, attribute, value); }
    catch (IfcException e) { Console.WriteLine($"refused: {e.Message}"); }
}
```

```
refused: value: Name: expected a STRING, found an integer
refused: value: PredefinedType: '.ROUND.' is not an item of IfcWallTypeEnum
refused: value: GlobalId: string of 5 characters, width 22
refused: value: ObjectPlacement: #45 is IfcWall, not IfcObjectPlacement
refused: value: IsDefinedBy is not an explicit attribute of IfcWall
```

Derived and inverse attributes cannot be set: an inverse attribute changes when you change the relationship that points to the object.

### Creating instances

```csharp
ulong point = model.Create("IfcCartesianPoint", new JsonObject { ["Coordinates"] = new JsonArray(1000.0, 0.0, 0.0) });
ulong axis = model.Create("IfcAxis2Placement3D", new JsonObject { ["Location"] = Ifc.Ref(point) });
ulong placement = model.Create("IfcLocalPlacement", new JsonObject
{
    ["PlacementRelTo"] = model.Get(wall, "ObjectPlacement"),
    ["RelativePlacement"] = Ifc.Ref(axis),
});
JsonNode owner = model.Get(wall, "OwnerHistory")!;
ulong column = model.Create("IfcColumn", new JsonObject
{
    ["GlobalId"] = NewGuid(),
    ["OwnerHistory"] = owner.DeepClone(),      // a node goes in one object only
    ["Name"] = "C-01",
    ["ObjectPlacement"] = Ifc.Ref(placement),
    ["PredefinedType"] = "COLUMN",
});
ulong beam = model.Create("IfcBeam", new JsonObject { ["GlobalId"] = NewGuid(), ["Name"] = "B-01" });
```

`Create(entity, attributes)` returns the new id; attributes you leave out are unset. Abstract entities cannot be instantiated. A value read with `Get` can be passed back as it is.

Objects derived from `IfcRoot` need a `GlobalId`: 128 bits in IFC's base 64 alphabet, 22 characters:

```csharp
static string NewGuid()
{
    const string chars = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$";
    var n = new System.Numerics.BigInteger(Guid.NewGuid().ToByteArray(), isUnsigned: true);
    var c = new char[22];
    for (int i = 21; i >= 0; i--)
    {
        c[i] = chars[(int)(n & 63)];
        n >>= 6;
    }
    return new string(c);
}
```

### Adding a property set

```csharp
ulong height = model.Create("IfcPropertySingleValue", new JsonObject
{
    ["Name"] = "Height",
    ["NominalValue"] = Ifc.Typed("IfcPositiveLengthMeasure", 3000.0),
});
ulong fire = model.Create("IfcPropertySingleValue", new JsonObject
{
    ["Name"] = "FireRating",
    ["NominalValue"] = Ifc.Typed("IfcLabel", "REI 60"),
});
ulong loadBearing = model.Create("IfcPropertySingleValue", new JsonObject
{
    ["Name"] = "LoadBearing",
    ["NominalValue"] = Ifc.Typed("IfcBoolean", true),
});
ulong pset = model.Create("IfcPropertySet", new JsonObject
{
    ["GlobalId"] = NewGuid(),
    ["OwnerHistory"] = owner.DeepClone(),
    ["Name"] = "Pset_ColumnCommon",
    ["HasProperties"] = new JsonArray(Ifc.Ref(height), Ifc.Ref(fire), Ifc.Ref(loadBearing)),
});
model.Create("IfcRelDefinesByProperties", new JsonObject
{
    ["GlobalId"] = NewGuid(),
    ["OwnerHistory"] = owner.DeepClone(),
    ["RelatedObjects"] = new JsonArray(Ifc.Ref(column)),
    ["RelatingPropertyDefinition"] = Ifc.Ref(pset),
});
```

`NominalValue` is an `IfcValue`, a SELECT of many defined types: `Ifc.Typed` says which one. To change one property later, `Set` its `NominalValue`; to add one, create it and `AggregateAdd` it to `HasProperties`.

### Lists, sets and arrays

```csharp
ulong rel = Refs(model.Get(wall, "ContainedInStructure")).First();
model.AggregateAdd(rel, "RelatedElements", Ifc.Ref(column));
model.AggregateAdd(rel, "RelatedElements", Ifc.Ref(beam));
model.AggregateInsert(pset, "HasProperties", 0, Ifc.Ref(fire));
model.AggregateRemove(pset, "HasProperties", 0);
model.AggregateSet(point, "Coordinates", 1, 250.0);
// Coordinates are now [1000.0,250.0,0.0]
```

Each element is checked against the element type; size bounds are left to validation, so an aggregate can be built one element at a time. Indices start at 0. To replace a whole list, `Set` it.

### Deleting

```csharp
model.Delete(beam);
// beam is no longer in RelatedElements
```

`Delete(id)` removes the instance and every reference to it (SDAI): attributes that referenced it become unset and aggregates lose the element. Delete what only the deleted object used (its placement, shape, property sets) yourself if you want it gone; validation tells you what a deletion left incomplete.

### Transactions and read-only access

```csharp
long before = model.Count;
model.Begin();
model.Create("IfcCartesianPoint", new JsonObject { ["Coordinates"] = new JsonArray(0.0, 0.0) });
model.Commit();
model.Begin();
try
{
    model.Set(column, "Name", "temporary");
    throw new InvalidOperationException("cancel");
}
catch (InvalidOperationException)
{
    model.Rollback();
}
// Name is "C-01" again

model.ReadOnly = true;
try { model.Set(wall, "Name", "x"); }
catch (IfcException e) { Console.WriteLine($"read-only: {e.Message}"); }  // value: the model is open for reading only
model.ReadOnly = false;
```

Without a transaction each change is final. Between `Begin()` and `Commit()`, `Rollback()` undoes every change, creations and deletions included. `ReadOnly = true` refuses every change.

### The header

```csharp
var header = model.Info["header"]!.AsArray();
foreach (var record in header)
    if ((string)record!["name"]! == "FILE_NAME")
    {
        record["params"]![2] = new JsonArray("Jane Designer");    // author
        record["params"]![3] = new JsonArray("Example Office");   // organization
    }
model.SetHeader(header);
```

`SetHeader` replaces every header record; `FILE_SCHEMA` must stay the schema of the model.

## Creating a model from nothing

`Model.New(schemas, schema)` starts an empty model of any registered schema. The tour builds a valid IFC4.3 project with units, a geometric context, site, building, storey and three walls; the main steps:

```csharp
var model = Model.New(schemas, "IFC4X3_ADD2");
JsonNode Point(params double[] xyz) =>
    Ifc.Ref(model.Create("IfcCartesianPoint", new JsonObject { ["Coordinates"] = new JsonArray(xyz.Select(v => (JsonNode)v).ToArray()) }));
JsonNode Direction(params double[] xyz) =>
    Ifc.Ref(model.Create("IfcDirection", new JsonObject { ["DirectionRatios"] = new JsonArray(xyz.Select(v => (JsonNode)v).ToArray()) }));
ulong Placement(ulong? relativeTo = null, double x = 0)
{
    ulong axis = model.Create("IfcAxis2Placement3D", new JsonObject { ["Location"] = Point(x, 0, 0) });
    var attrs = new JsonObject { ["RelativePlacement"] = Ifc.Ref(axis) };
    if (relativeTo is ulong r) attrs["PlacementRelTo"] = Ifc.Ref(r);
    return model.Create("IfcLocalPlacement", attrs);
}

ulong person = model.Create("IfcPerson", new JsonObject { ["FamilyName"] = "Designer" });
ulong org = model.Create("IfcOrganization", new JsonObject { ["Name"] = "Example Office" });
ulong user = model.Create("IfcPersonAndOrganization", new JsonObject { ["ThePerson"] = Ifc.Ref(person), ["TheOrganization"] = Ifc.Ref(org) });
ulong app = model.Create("IfcApplication", new JsonObject
{
    ["ApplicationDeveloper"] = Ifc.Ref(org),
    ["Version"] = "1.0",
    ["ApplicationFullName"] = "ifcforge tour",
    ["ApplicationIdentifier"] = "tour",
});
ulong owner = model.Create("IfcOwnerHistory", new JsonObject
{
    ["OwningUser"] = Ifc.Ref(user),
    ["OwningApplication"] = Ifc.Ref(app),
    ["CreationDate"] = 1765324800,            // seconds since 1970 (IfcTimeStamp)
});
var units = new JsonArray(
    Ifc.Ref(model.Create("IfcSIUnit", new JsonObject { ["UnitType"] = "LENGTHUNIT", ["Prefix"] = "MILLI", ["Name"] = "METRE" })),
    Ifc.Ref(model.Create("IfcSIUnit", new JsonObject { ["UnitType"] = "AREAUNIT", ["Name"] = "SQUARE_METRE" })),
    Ifc.Ref(model.Create("IfcSIUnit", new JsonObject { ["UnitType"] = "VOLUMEUNIT", ["Name"] = "CUBIC_METRE" })),
    Ifc.Ref(model.Create("IfcSIUnit", new JsonObject { ["UnitType"] = "PLANEANGLEUNIT", ["Name"] = "RADIAN" })));
ulong world = model.Create("IfcAxis2Placement3D", new JsonObject
{
    ["Location"] = Point(0, 0, 0),
    ["Axis"] = Direction(0, 0, 1),             // Axis and RefDirection go together
    ["RefDirection"] = Direction(1, 0, 0),
});
ulong context = model.Create("IfcGeometricRepresentationContext", new JsonObject
{
    ["ContextType"] = "Model",
    ["CoordinateSpaceDimension"] = 3,
    ["Precision"] = 1e-5,
    ["WorldCoordinateSystem"] = Ifc.Ref(world),
});
// IfcProject, IfcSite, IfcBuilding, IfcBuildingStorey with GlobalId, OwnerHistory,
// Name and ObjectPlacement; IfcRelAggregates between them; three IfcWall in an
// IfcRelContainedInSpatialStructure (see Tour.cs, NewModel).
var report = model.Validate();
Check((bool)report["valid"]!, "the new model is valid");
model.Save(Path.Combine(Out, "tour-new.ifc"));
```

The new model gets a header with the current time stamp and `ifcforge <version>` as the originating system. Validation names any rule a new model still breaks, with the instance: for example `IfcAxis2Placement3D.AxisAndRefDirProvision` when only one of `Axis` and `RefDirection` is given, or `IfcOwnerHistory.CorrectChangeAction` when a `ChangeAction` comes without a `LastModifiedDate`.

## Authoring: one call per building block

`model.Author` creates the project structure, extruded solids, meshes, elements with placement, shape and containment, openings, colours, property sets and georeferencing in one call each. Lengths are in metres, and the same calls work on IFC2X3, IFC4 and IFC4.3. The arguments are any object, an anonymous one included, serialized with camelCase names, or a `JsonNode`. Every operation is described in [authoring](authoring.md).

```csharp
using var model = Model.New(schemas, "IFC4X3_ADD2");
var a = model.Author;
var ids = a.Project(new { Name = "House", Unit = "mm" });
var body = a.Extrusion(new { Profile = new { Rectangle = new[] { 5.0, 0.3 } }, Depth = 3.0 });
var wall = a.Element(new { Entity = "IfcWall", Items = new[] { (ulong)body["item"]! }, PredefinedType = "SOLIDWALL" });
var hole = a.Extrusion(new { Profile = new { Rectangle = new[] { 1.0, 0.5 } }, Depth = 2.0 });
a.Opening(new { Host = (ulong)wall["element"]!, Items = new[] { (ulong)hole["item"]! }, Placement = new { Location = new[] { 0.0, 0.0, 0.9 } } });
a.Georeference(new { Crs = "EPSG:25832", Latitude = 45.0703, Longitude = 7.6869 });

var mesh = model.Mesh((ulong)wall["element"]!, new GeometryOptions { Coordinates = "project" });
var cut = Ifc.MeshBoolean(mesh, otherMesh, "difference");   // also "union", "intersection"
Console.WriteLine(Crs.ToMap("EPSG:25832", 45.0703, 7.6869)["easting"]);
```

## Validating

```csharp
var report = model.Validate();              // instances against the schema, and every rule
Console.WriteLine($"valid: {report["valid"]}");
var quick = model.Validate(rules: false);   // types, bounds, references only

model.Set(column, "GlobalId", (JsonNode?)null);  // mandatory attribute unset
ulong bad = model.Create("IfcDirection", new JsonObject { ["DirectionRatios"] = new JsonArray(0.0, 0.0, 0.0) });
report = model.Validate(maxItems: 20);
foreach (var d in report["instances"]!["diagnostics"]!.AsArray())
    Console.WriteLine($"{d!["severity"]} #{d["instance"]} {d["message"]}");
foreach (var f in report["rules"]!["failures"]!.AsArray())
    Console.WriteLine($"{f!["kind"]} {f["rule"]} {f["message"]}");
var one = model.ValidateInstance(bad);      // one instance alone
```

```
error #139 IFCCOLUMN.GlobalId: '$' for an attribute that is not OPTIONAL
WHERE rules MagnitudeGreaterZero #147: IfcDirection.MagnitudeGreaterZero is violated
```

`Validate(rules = true, maxItems = 1000, progress = null)` checks the model as it is now, edits included:

- **instances against the schema**: every attribute's type, enumeration items, SELECT members, aggregate sizes and uniqueness, references to existing instances of the right entity, mandatory attributes;
- **rules** (when `rules` is true): every WHERE rule of entities and types, UNIQUE rules, inverse cardinalities, derived attributes and bounds that depend on values, and every global rule, with the schema's own EXPRESS functions.

| Key | Content |
|---|---|
| `valid` | `true` when there is no error and no rule is violated. |
| `instances` | `checked`, `errors`, `warnings`, `unknown_types`, `diagnostics`: `[{"severity", "instance", "message"}]`. |
| `rules` | `instances`, `evaluations`, `violations`, `unknown`, `errors`, `not_evaluated`, `failures`: `[{"kind", "rule", "declared_in", "instance", "attribute", "outcome", "detail", "message"}]`; `null` without rules. |

`maxItems` limits the diagnostics and failures listed (the counts are complete). `ValidateInstance(id)` checks one instance alone (UNIQUE and global rules need the whole model).

## Writing

```csharp
// By extension: .ifc (STEP), .ifcXML, .ifcZIP (holding STEP).
model.Save(Path.Combine(Out, "tour.ifc"));
model.Save(Path.Combine(Out, "tour.ifcXML"));
model.Save(Path.Combine(Out, "tour.ifcZIP"), (s, d, t, x) => { });

// In memory, any format.
byte[] step = model.ToBytes();
byte[] xml = model.ToBytes(IfcFormat.IfcXml);
byte[] zipped = model.ToBytes(IfcFormat.IfcZip);
byte[] zippedXml = model.ToBytes(IfcFormat.IfcZipXml);   // ifcZIP holding ifcXML

// Streamed, a piece at a time, to any stream.
using (var file = File.Create(Path.Combine(Out, "tour-streamed.ifcZIP")))
    model.WriteTo(file, IfcFormat.IfcZip);
```

| Format | `IfcFormat` | `Save` extension | What is written |
|---|---|---|---|
| STEP (ISO 10303-21) | `Step` | `.ifc` | Unchanged instances byte for byte, changed ones encoded; the header. |
| ifcXML (ISO 10303-28) | `IfcXml` | `.ifcXML` | The encoding of the schema, the official namespace. |
| ifcZIP holding STEP | `IfcZip` | `.ifcZIP` | One DEFLATE-compressed entry. |
| ifcZIP holding ifcXML | `IfcZipXml` | | |
| IFC5 (IFCX, alpha) | `Ifcx` | `.ifcx` | The objects, their data and meshes as [IFCX](ifcx.md); migrate the model to IFC4.3 first. Opening IFCX gives an IFC4.3 model. |

`WriteTo(stream, format, progress)` streams to any `Stream` (a file, a `MemoryStream`, an HTTP response body, a cloud upload stream): nothing is held whole in memory, whatever the size of the model; an exception thrown by the stream is rethrown as `IOException`. `ToBytes` holds the whole output in memory.

ifcXML numbers instances in document order: reading an ifcXML file back gives ids `1, 2, 3...`, every reference kept. See [coverage](coverage.md) for every format detail.

## Geometry

```csharp
using var scene = Model.Open("house.ifc", schemas);
var where = scene.Location();
var g = where["georeference"]!;
Console.WriteLine($"{where["units"]!["lengthName"]} {where["coordinates"]} {g["crs"]!["name"]}");
Console.WriteLine(FormattableString.Invariant($"{(double)g["eastings"]!:F3} {(double)g["northings"]!:F3} {(double)g["rotation"]!:F6} {g["scale"]}"));

var shapes = scene.Geometry();
int triangles = shapes.Sum(s => s!["pieces"]!.AsArray().Sum(p => p!["indices"]!.AsArray().Count / 3));
Console.WriteLine($"{shapes.Count} products, {triangles} triangles");

var wall = scene.Geometry(scene.InstancesOf("IfcWall").Take(1))[0]!;
var m = wall["placement"]!.AsArray().Select(v => (double)v!).ToArray(); // by column: product -> map
var positions = wall["pieces"]![0]!["positions"]!.AsArray();
double x = (double)positions[0]!, y = (double)positions[1]!, z = (double)positions[2]!;
Console.WriteLine($"{scene.EntityName((ulong)wall["product"]!)} {wall["pieces"]![0]!["color"]!.ToJsonString()}");
Console.WriteLine(FormattableString.Invariant($"[{m[0] * x + m[4] * y + m[8] * z + m[12]:F3}, {m[1] * x + m[5] * y + m[9] * z + m[13]:F3}, {m[2] * x + m[6] * y + m[10] * z + m[14]:F3}]"));

// A product at a time, as it is meshed: for viewers and large models.
var sizes = new List<int>();
scene.StreamGeometry(s => sizes.Add(s.Pieces.Sum(p => p.Indices.Length / 3)));
Console.WriteLine($"{sizes.Count} products streamed, {sizes.Sum()} triangles");

using (var file = File.Create(Path.Combine(Out, "scene.glb")))
    scene.WriteGeometryTo(file, GeometryFormat.Glb);
var obj = scene.GeometryBytes(GeometryFormat.Obj, new GeometryOptions { Coordinates = "project", Tolerance = 0.005 });
Check(obj[0] == (byte)'#', "OBJ written");
var local = scene.Geometry(options: new GeometryOptions { Coordinates = "project", Openings = false });
Check(local.Count == shapes.Count, "geometry in project coordinates");
```

```
MILLIMETRE map EPSG:32760
729013.349 9063992.685 1.047198 0.001
17 products, 1106 triangles
IfcWall [1,1,1,1]
[729012.792, 9064001.320, 4.476]
11 products streamed, 1106 triangles
```

`Location(options)` gives the units, `coordinates` (`"map"` when the results are in map coordinates), `georeference` (`method`, `crs` with `name`, `geodeticDatum`, `verticalDatum`, `mapProjection`, `mapZone`, `wkt`...; `eastings`, `northings`, `orthogonalHeight`, `rotation` in radians, `scale`, `toMap`, `notes`), `site` and `trueNorth`.

`Geometry(ids, options)` meshes the products given (every product when `ids` is null): each shape has `product`, `placement` (16 numbers by column, from the product's coordinates to the output ones), `pieces` (`item`, `color` as [r, g, b, a] or null, `texture` or null, `positions` [x, y, z, ...] in metres, `uv` [s, t, ...] when textured, `indices` [i, j, k, ...]), `lines`, `texts` and `lights` (see [drawings](geometry.md#drawings)) and `errors`. Every product is listed, those with neither a body nor a drawing with `placement` null and no pieces (17 here, 11 with a body). Ask in batches to bound memory, or use `StreamGeometry(onShape, options, progress)`, which calls `onShape` with a `GeometryShape` (`Product`, `Placement`, `Pieces` with `Positions` as `float[]`, `Indices` as `uint[]` and, when textured, `Texture`, `Uv`, `RepeatS` and `RepeatT`, `Lines`, `Texts`, `Lights`, `Errors`) for each product that has a body or a drawing as it is meshed, one engine for the whole model and one product in memory at a time (`GeometryParser` reads the same binary stream from any source). `Texture(id, options)` gives a texture's image (PNG or JPEG bytes; image files only with `TextureDir`). `GeometryBytes(format, options, progress)` and `WriteGeometryTo(stream, format, options, progress)` give every product as GLB (`GeometryFormat.Glb`) or OBJ (`GeometryFormat.Obj`).

`GeometryOptions` (null fields keep the defaults): `Coordinates` (`"map"` or `"project"`), `Tolerance` (metres, default 0.001), `Angle` (radians, default 0.2), `Openings` (default true), `Spaces` (default false), `Drawings` (lines, texts and lights; default true). What is read, and how map coordinates are computed, is in [geometry](geometry.md).

## Migrating to another IFC version

```csharp
var migration = model.Migrate("IFC2X3", validate: true);
var report = migration.Report;
Console.WriteLine($"{report["source_schema"]} -> {report["target_schema"]} {report["verdict"]}");
foreach (var step in report["steps"]!.AsArray())
    Console.WriteLine($"{step!["from"]} -> {step["to"]} {step["instances_written"]} written");
foreach (var change in report["changes"]!.AsArray())
    if ((bool)change!["loss"]!)
        Console.WriteLine($"{change["kind"]} {change["entity"]} {change["attribute"]} {change["count"]} {change["examples"]!.ToJsonString()}");
Console.WriteLine($"valid after migration: {report["validation"]!["valid"]}");
File.WriteAllText(Path.Combine(Out, "tour-2x3.migration.html"), migration.Html);
migration.Model.Save(Path.Combine(Out, "tour-2x3.ifc"));
migration.Model.Dispose();

using (var newer = model.Migrate("IFC4X3", memoryBudget: 64UL << 20).Model)
    Check(newer.Schema == "IFC4X3_ADD2", "to IFC4X3");

foreach (var change in Ifc.MigrationPreview(schemas, "IFC4", "IFC2X3").Take(5))
    Console.WriteLine($"{change!["kind"]} {change["entity"]} {change["attribute"]} {((bool)change["loss"]! ? "LOSS" : "")}");
```

```
IFC4 -> IFC2X3 lossy
IFC4 -> IFC2X3 132 written
entity_dropped IfcRelDeclares  2 [109,111]
entity_dropped IfcProjectLibrary  1 [110]
attribute_dropped IfcWall PredefinedType 1 [45]
valid after migration: true
```

`Migrate(target, tables = true, memoryBudget = 0, validate = false, progress = null)` returns a `Migration(Model, Report, Html)`; the original model is unchanged. `target` is `"IFC2X2"`, `"IFC2X3"`, `"IFC4"`, `"IFC4X3"`, `"IFC4X4"`, a registry id or a `FILE_SCHEMA` name; the schemas along the way must be available. The report: `source_schema`, `target_schema`, `verdict` (`unchanged`, `lossless`, `lossy`), `losses`, `invalidating`, `steps` (`instances_read`, `instances_written`, `instances_created`, `instances_dropped`), `changes` (`kind`, `loss`, `entity`, `attribute`, `from`, `to`, `count`, `examples`, `step`, `explanation`) and `validation`. `Ifc.MigrationPreview` lists the changes from the schemas alone. See [the model runtime](model.md#migrating-between-schema-versions).

## Federating models

```csharp
var fed = Model.Federate([arch, structure, mep],
    spatial: "name",        // "separate", "globalid" (default) or "name"
    elements: "globalid",   // "keep", "globalid" (default), "position" or "shape"
    tolerance: 0.01,        // metres, for "name" elevations and "position"
    names: ["arch.ifc", "structure.ifc", "mep.ifc"]);
using (fed.Model) fed.Model.Save("project.ifc");
```

`Model.Federate(models, ...)` merges models of one project into a new model, the first being the base, and returns a `Federation(Model, Report)`; the models given are unchanged. The schemas of every model, and those of the generations in between, must be in their library. See [federation](federation.md) for what is merged and the keys of the report.

## Large files

```csharp
using var spill = new FileStream(Path.Combine(Out, "spill.bin"), FileMode.Create, FileAccess.ReadWrite);
schemas.SetSpill(spill);
using (var source = File.OpenRead(Scene))
using (var model = Model.FromStream(source, schemas, memoryBudget: 1UL << 20))
{
    foreach (ulong wall in model.InstancesOf("IfcWall"))
        model.Set(wall, "Name", "renamed");
    using var output = File.Create(Path.Combine(Out, "tour-large.ifcZIP"));
    model.WriteTo(output, IfcFormat.IfcZip);
}
schemas.SetSpill(null);                      // temporary files again
```

- `Model.Open(path)` and `FromStream` read the file a slice at a time and never copy it whole; `FromBytes` needs the bytes in memory.
- `memoryBudget` caps the memory of the index, the decoded instances and the edits; beyond it, data goes to temporary files or to the stream given with `SetSpill` (seekable, readable and writable), for the models opened or created afterwards. Keep it open while they live.
- Writing streams too (`Save`, `WriteTo`).
- Measured on a 450 MiB IFC4 file (237,200 instances), opening, editing and saving through the C API (with the Python binding) peaks at about 33 MB; see [the model runtime](model.md#measurements).

## Errors

Every failure throws `IfcException`:

| `Code` | `Kind` | When |
|---|---|---|
| 1 | `io` | A file cannot be opened, read or written. |
| 2 | `read` | The content cannot be read (not STEP, ifcXML or ifcZIP; in strict mode, any reading problem). |
| 3 | `schema` | The schema is unknown or its file is missing; an entity or type name the schema does not have. |
| 4 | `not found` | No instance with that id. |
| 5 | `decode` | An instance of the file cannot be decoded. |
| 6 | `value` | A value does not fit; an attribute the entity does not have; a change to a read-only model; a transaction misuse. |
| 7 | `evaluation` | A derived or inverse attribute cannot be evaluated. |
| 8 | `argument` | A wrong argument. |
| 9 | `internal` | A bug of ifcforge: please report it. |

Using a disposed model or library throws `ObjectDisposedException`. The library never crashes on bad input.

## Reference

`Ifc` (static): `Version`, `Registry()`, `DetectSchema(path)`, `DetectSchema(bytes)`, `MigrationPreview(schemas, source, target, tables = true)`, `Ref(id)`, `Enum(item)`, `Typed(type, value)`, `MeshBoolean(a, b, op = "difference")`.

`Crs` (static, [crs](crs.md)): `Info(crs)`, `Find(latitude, longitude, allUnits = false, limit = 20)`, `ToLatLon(crs, easting, northing)`, `ToMap(crs, latitude, longitude)`, `MapConversion(crs, latitude, longitude, height = 0, trueNorth = 0, unit = "m")`.

`Schemas`: `new Schemas(directory = null)`, `AddDirectory(dir)`, `AddText(id, express)`, `SetSpill(stream)`, `Dispose()`.

`Model`:

| Member | Description |
|---|---|
| `Model.Open(path, schemas, strict = false, memoryBudget = 0, progress = null)` | Opens a file. |
| `Model.FromBytes(bytes, schemas, ...)` | Opens bytes. |
| `Model.FromStream(stream, schemas, ...)` | Opens a seekable stream, read while the model lives. |
| `Model.OpenLayers(paths, schemas, ...)` | Opens IFC5 (IFCX) files as layers of one IFC4.3 model, the first the weakest. |
| `Model.New(schemas, schema, memoryBudget = 0)` | An empty model. |
| `Info`, `Schema`, `SetHeader(records)` | Information and header. |
| `Count`, `Ids()`, `Contains(id)` | Instances. |
| `InstancesOf(entity, subtypes = true)`, `EntityName(id)`, `IsKindOf(id, entity)` | Finding instances. |
| `Instance(id)`, `Get(id, attribute)`, `UsedIn(id, role = "")` | Reading. |
| `AggregateLength`, `AggregateGet`, `AggregateAdd`, `AggregateInsert`, `AggregateSet`, `AggregateRemove` | Aggregates element by element. |
| `Set(id, attribute, value)` (`string`, `long`, `double`, `JsonNode?`), `Unset(id, attribute)` | Changing attributes. |
| `Create(entity, attributes = null)`, `Delete(id)` | Creating and deleting. |
| `Begin()`, `Commit()`, `Rollback()`, `ReadOnly` | Transactions and access. |
| `Attributes(entity)`, `EntityInfo(entity)`, `TypeInfo(name)`, `SchemaInfo()` | The schema as data. |
| `Validate(rules = true, maxItems = 1000, progress = null)`, `ValidateInstance(id, maxItems = 1000)` | Validation. |
| `Save(path, progress = null)`, `ToBytes(format = Step)`, `WriteTo(stream, format = Step, progress = null)` | Writing. |
| `Migrate(target, tables = true, memoryBudget = 0, validate = false, progress = null)` | Migration, returning `Migration(Model, Report, Html)`. |
| `Author`: `Project`, `Spatial`, `Extrusion`, `Mesh`, `Element`, `Opening`, `Fill`, `Color`, `Properties`, `Georeference`; geometry: `Box`, `Cylinder`, `Cone`, `Sphere`, `Pyramid`, `Revolution`, `Sweep`, `Pipe`, `Polyline`, `Circle`, `NurbsCurve`, `CompositeCurve`, `NurbsSurface`, `Brep`, `AdvancedBrep`, `Transform`, `Boolean`, `HalfSpace`, `Clip`, `Instance`, `Tessellate`, `Measure`, `ItemMesh`; `Run(op, args)` | High-level authoring ([authoring](authoring.md)). |
| `Mesh(product, options = null)` | A product's shape as one triangle mesh. |
| `Location(options = null)`, `Geometry(ids = null, options = null)`, `GeometryBytes(format = Glb, options = null, progress = null)`, `WriteGeometryTo(stream, format = Glb, options = null, progress = null)`, `StreamGeometry(onShape, options = null, progress = null)`, `Texture(id, options = null)` | Geometry: georeferencing, shapes, GLB and OBJ, texture images. |
| `Dispose()` | Freeing. |
