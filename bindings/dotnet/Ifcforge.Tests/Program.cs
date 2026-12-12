// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors
//
// Tests of the .NET binding on a sample file, without test frameworks:
//   IFCFORGE_LIBRARY=<path of the library> dotnet run -- <repository root>

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Text.Json.Nodes;
using Ifcforge;

int failures = 0;
void Check(bool ok, string what)
{
    if (!ok)
    {
        Console.Error.WriteLine($"FAILED: {what}");
        failures++;
    }
}
void Throws(int code, Action a, string what)
{
    try
    {
        a();
        Check(false, $"{what}: no exception");
    }
    catch (IfcException e)
    {
        Check(e.Code == code, $"{what}: code {e.Code} ({e.Message})");
    }
}

string root = args.Length > 0 ? args[0] : Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "../../../../../.."));
string sample = Path.Combine(root, "samples", "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc");

Console.WriteLine($"ifcforge {Ifc.Version}");
Check(Ifc.Registry().Any(e => (string)e!["id"]! == "IFC4X3_ADD2"), "registry");
Check(Ifc.DetectSchema(sample).StartsWith("IFC4"), "detect schema of a file");
Check(Ifc.DetectSchema(Encoding.ASCII.GetBytes("ISO-10303-21;\nHEADER;FILE_SCHEMA(('IFC2X3'));ENDSEC;")) == "IFC2X3_TC1", "detect schema in memory");

using var schemas = new Schemas(Path.Combine(root, "schemas"));
var stages = new List<string>();
using (var m = Model.Open(sample, schemas, progress: (s, d, t, x) => stages.Add(s)))
{
    Check(stages.Contains("reading"), "progress while opening");
    Check(m.Schema == "IFC4", "schema");
    long n = m.Count;
    Check(n > 0 && m.Ids().Length == n, "ids");
    var walls = m.InstancesOf("IfcWall");
    Check(walls.Length > 0, "walls");
    ulong wall = walls[0];
    Check(m.Contains(wall) && !m.Contains(1_000_000_000_000), "contains");
    Check(m.EntityName(wall).StartsWith("IfcWall"), "entity name");
    Check(m.IsKindOf(wall, "IfcProduct") && !m.IsKindOf(wall, "IfcSlab"), "is kind of");
    var attrs = m.Attributes("IfcWall");
    Check(attrs.Any(a => (string)a!["name"]! == "ContainedInStructure" && (string)a["kind"]! == "inverse"), "attributes");
    Check(m.Instance(wall)["attributes"]!["GlobalId"] is JsonValue, "instance");
    var rels = (JsonArray)m.Get(wall, "ContainedInStructure")!;
    Check(rels.Count == 1, "inverse attribute");
    Check(m.UsedIn(wall).Contains((ulong)rels[0]!["ref"]!), "used in");
    Throws(3, () => m.InstancesOf("NoSuchEntity"), "unknown entity");

    m.Set(wall, "Name", "Wall from .NET é");
    Check((string)m.Get(wall, "Name")! == "Wall from .NET é", "set and get");
    Throws(6, () => m.Set(wall, "Name", 3L), "wrong type");
    m.Unset(wall, "Description");
    Check(m.Get(wall, "Description") is null, "unset");
    ulong point = m.Create("IfcCartesianPoint", new JsonObject { ["Coordinates"] = new JsonArray(1, 2, 3) });
    Check(m.Get(point, "Coordinates")!.ToJsonString() == "[1.0,2.0,3.0]", "created point");
    Check((long)m.Get(point, "Dim")! == 3, "derived attribute");
    ulong prop = m.Create("IfcPropertySingleValue", new JsonObject
    {
        ["Name"] = "Width",
        ["NominalValue"] = Ifc.Typed("IfcLengthMeasure", 0.25),
    });
    Check((string)m.Get(prop, "NominalValue")!["type"]! == "IFCLENGTHMEASURE", "select value");
    m.Delete(prop);
    Check(m.Count == n + 1, "count after edits");

    var stagesValidation = new List<string>();
    var report = m.Validate(true, progress: (s, d, t, x) => stagesValidation.Add(s));
    Check(report["rules"] is JsonObject, "rules evaluated");
    Check(stagesValidation.Contains("checking instances"), "progress while validating");

    // IFCX is not an exchange of the same instances (checked below).
    foreach (IfcFormat f in Enum.GetValues<IfcFormat>().Where(f => f != IfcFormat.Ifcx))
    {
        using var b = Model.FromBytes(m.ToBytes(f), schemas, strict: true);
        Check(b.Count == n + 1, $"round trip {f}");
    }
    string dir = Path.Combine(Path.GetTempPath(), $"ifcforge-dotnet-{Environment.ProcessId}");
    Directory.CreateDirectory(dir);
    string path = Path.Combine(dir, "edited.ifcZIP");
    var written = new List<(string, ulong, ulong)>();
    m.Save(path, (s, d, t, x) => written.Add((s, d, t)));
    Check(written.Count > 0 && written[^1] == ("writing", (ulong)(n + 1), (ulong)(n + 1)), "progress while saving");
    using (var c = Model.Open(path, schemas))
    {
        Check((string)c.Get(wall, "Name")! == "Wall from .NET é", "saved and reopened");
    }
    Directory.Delete(dir, true);
}

using (var m = Model.Open(sample, schemas))
{
    ulong wall = m.InstancesOf("IfcWall")[0];
    ulong p = m.Create("IfcCartesianPoint");
    m.AggregateAdd(p, "Coordinates", 1);
    m.AggregateAdd(p, "Coordinates", 3);
    m.AggregateInsert(p, "Coordinates", 1, 2);
    m.AggregateSet(p, "Coordinates", 2, 4);
    m.AggregateRemove(p, "Coordinates", 0);
    Check(m.AggregateLength(p, "Coordinates") == 2, "aggregate length");
    Check((double)m.AggregateGet(p, "Coordinates", 1)! == 4.0, "aggregate element");
    Throws(6, () => m.AggregateAdd(p, "Coordinates", "x"), "aggregate element type");
    long n = m.Count;
    m.Begin();
    m.Set(wall, "Name", "undone");
    m.Delete(p);
    m.Rollback();
    Check(m.Count == n && m.Contains(p) && (string?)m.Get(wall, "Name") != "undone", "rollback");
    Throws(6, () => m.Commit(), "commit without a transaction");
    m.ReadOnly = true;
    Check(m.ReadOnly, "read only");
    Throws(6, () => m.Set(wall, "Name", "no"), "change refused");
    m.ReadOnly = false;
    ulong rel = m.InstancesOf("IfcRelContainedInSpatialStructure")[0];
    long before = m.AggregateLength(rel, "RelatedElements");
    m.Delete(wall);
    Check(m.AggregateLength(rel, "RelatedElements") == before - 1, "delete removes references");
    Check((bool)m.ValidateInstance(p)["valid"]!, "validate one instance");
    Check(m.EntityInfo("IfcWall")["supertypes"]!.ToJsonString() == "[\"IfcBuildingElement\"]", "entity info");
    Check((string)m.TypeInfo("IfcWallTypeEnum")["kind"]! == "enumeration", "type info");
    Check(m.SchemaInfo()["entities"]!.AsArray().Any(e => (string)e! == "IfcWall"), "schema info");
    using var streamed = new MemoryStream();
    m.WriteTo(streamed, IfcFormat.IfcZip);
    Check(streamed.ToArray().SequenceEqual(m.ToBytes(IfcFormat.IfcZip)), "streamed output");
    string ifcx = System.Text.Encoding.UTF8.GetString(m.ToBytes(IfcFormat.Ifcx));
    Check(ifcx.Contains("\"ifcx_alpha\"") && ifcx.Contains("\"bsi::ifc::class\""), "IFCX");
}

// IFC5 (IFCX) layers: a second layer renames a wall.
using (var m = Model.Open(sample, schemas))
{
    m.Set(m.InstancesOf("IfcWall")[0], "Name", "Wall for layers");
    string ifcx = System.Text.Encoding.UTF8.GetString(m.ToBytes(IfcFormat.Ifcx));
    var doc = JsonNode.Parse(ifcx)!;
    string wallPath = (string)doc["data"]!.AsArray().First(d => (string?)d!["attributes"]?["bsi::ifc::prop::Name"] == "Wall for layers")!["path"]!;
    string dir = Path.Combine(Path.GetTempPath(), $"ifcforge-layers-{Environment.ProcessId}");
    Directory.CreateDirectory(dir);
    File.WriteAllText(Path.Combine(dir, "a.ifcx"), ifcx);
    File.WriteAllText(Path.Combine(dir, "b.ifcx"), $$$"""{"header":{"id":"rename","ifcxVersion":"ifcx_alpha"},"imports":[],"schemas":{},"data":[{"path":"{{{wallPath}}}","attributes":{"bsi::ifc::prop::Name":"Renamed"}}]}""");
    using (var layered = Model.OpenLayers(new[] { Path.Combine(dir, "a.ifcx"), Path.Combine(dir, "b.ifcx") }, schemas))
    {
        var names = layered.InstancesOf("IfcWall").Select(w => (string?)layered.Get(w, "Name")).ToList();
        Check(names.Contains("Renamed") && !names.Contains("Wall for layers"), "IFCX layers");
    }
    Directory.Delete(dir, true);
}

using (var spilled = new Schemas(Path.Combine(root, "schemas")))
{
    string spillPath = Path.Combine(Path.GetTempPath(), $"ifcforge-dotnet-{Environment.ProcessId}.spill");
    using (var device = new FileStream(spillPath, FileMode.Create, FileAccess.ReadWrite))
    {
        spilled.SetSpill(device);
        using (var stream = File.OpenRead(sample))
        using (var m = Model.FromStream(stream, spilled, strict: true, memoryBudget: 1))
        {
            ulong wall = m.InstancesOf("IfcWall")[0];
            for (int i = 0; i < 2000; i++) m.Set(wall, "Name", $"edit {i}");
            Check(device.Length > 0, "edits spilled to the device");
            Check((string)m.Get(wall, "Name")! == "edit 1999", "spilled edit read back");
            Check((bool)m.Validate()["valid"]!, "valid after spilled edits");
        }
    }
    File.Delete(spillPath);
}

using (var fresh = Model.New(schemas, "IFC4X3_ADD2"))
{
    ulong p = fresh.Create("IfcCartesianPoint", new JsonObject { ["Coordinates"] = new JsonArray(0.0, 0.0, 0.0) });
    ulong a = fresh.Create("IfcAxis2Placement3D", new JsonObject { ["Location"] = Ifc.Ref(p) });
    Check((long)fresh.Get(a, "Dim")! == 3, "new model");
    Check(Encoding.UTF8.GetString(fresh.ToBytes()).Contains("#2=IFCAXIS2PLACEMENT3D(#1,$,$);"), "new model written");
}

// Geometry.
{
    using var m = Model.Open(sample, schemas);
    ulong wall = m.InstancesOf("IfcWall")[0];
    var shape = m.Geometry([wall])[0]!;
    Check((ulong)shape["product"]! == wall && shape["placement"]!.AsArray().Count == 16, "geometry of a wall");
    int Triangles(JsonNode s) => s["pieces"]![0]!["indices"]!.AsArray().Count / 3;
    Check(Triangles(shape) > 12, "opening cut from the wall");
    Check(Triangles(m.Geometry([wall], new GeometryOptions { Openings = false })[0]!) == 12, "wall without openings");
    Check(m.Geometry().Count >= 2, "geometry of every product");
    Check((string)m.Location(new GeometryOptions { Coordinates = "project" })["coordinates"]! == "project", "location");
    var steps = new List<string>();
    var glb = m.GeometryBytes(progress: (s, d, t, x) => steps.Add(s));
    Check(Encoding.ASCII.GetString(glb, 0, 4) == "glTF" && steps.Contains("geometry"), "GLB with progress");
    using var obj = new MemoryStream();
    m.WriteGeometryTo(obj, GeometryFormat.Obj);
    Check(obj.ToArray().SequenceEqual(m.GeometryBytes(GeometryFormat.Obj)), "streamed OBJ");
    var streamed = new List<GeometryShape>();
    m.StreamGeometry(streamed.Add);
    var bodies = m.Geometry().Where(s => s!["placement"] is not null).ToList();
    Check(streamed.Select(s => s.Product).SequenceEqual(bodies.Select(s => (ulong)s!["product"]!)), "streamed products");
    Check(streamed.Zip(bodies).All(p => p.First.Pieces.Select(x => x.Indices.Length).SequenceEqual(p.Second!["pieces"]!.AsArray().Select(x => x!["indices"]!.AsArray().Count))), "streamed pieces");
    try
    {
        m.StreamGeometry(_ => throw new InvalidOperationException("stop"));
        Check(false, "a handler's exception stops the stream");
    }
    catch (InvalidOperationException) { }
    Throws(8, () => m.Geometry(options: new GeometryOptions { Tolerance = -1 }), "bad geometry options");
}

// Textures.
{
    string data = Path.Combine(root, "crates", "ifcforge-geometry", "tests", "data");
    using var m = Model.Open(Path.Combine(data, "textures.ifc"), schemas);
    var piece = m.Geometry([100])[0]!["pieces"]![0]!;
    Check((ulong)piece["texture"]! == 20 && piece["uv"]!.AsArray().Count * 3 == piece["positions"]!.AsArray().Count * 2, "texture coordinates");
    var streamed = new List<GeometryShape>();
    m.StreamGeometry(streamed.Add);
    var quad = streamed.Single(s => s.Product == 100).Pieces[0];
    Check(quad.Texture == 20 && quad.Uv!.Length == quad.Positions.Length / 3 * 2 && quad.RepeatS && quad.RepeatT, "streamed texture coordinates");
    var wall = streamed.Single(s => s.Product == 200).Pieces[0];
    Check(wall.Texture == 21 && wall.RepeatS && !wall.RepeatT, "streamed texture repeat");
    Check(m.Texture(21).Take(4).SequenceEqual(new byte[] { 0x89, (byte)'P', (byte)'N', (byte)'G' }), "pixel texture as PNG");
    Throws(4, () => m.Texture(22), "image file without a texture folder");
    Check(m.Texture(22, new GeometryOptions { TextureDir = data }).SequenceEqual(File.ReadAllBytes(Path.Combine(data, "texture.png"))), "image file texture");
}

// Migration between schema versions.
{
    var preview = Ifc.MigrationPreview(schemas, "IFC4", "IFC2X3");
    Check(preview.Any(c => (string)c!["kind"]! == "entity_dropped" && (bool)c!["loss"]!), "migration preview");
    using var m = Model.Open(sample, schemas);
    var steps = new List<string>();
    var old = m.Migrate("IFC2X3", validate: true, progress: (s, d, t, x) => steps.Add(s));
    using (old.Model)
    {
        Check(old.Model.Schema == "IFC2X3" && m.Schema == "IFC4", "migrated to IFC2X3");
        Check(steps.Contains("converting instances"), "migration progress");
        Check((string)old.Report["target_schema"]! == "IFC2X3", "migration report");
        Check((bool)old.Report["validation"]!["valid"]!, "migrated model valid");
        Check(old.Html.Contains("<html"), "migration report in HTML");
        var back = old.Model.Migrate("IFC4X3");
        using (back.Model) Check(back.Model.Schema == "IFC4X3_ADD2", "migrated to IFC4X3");
    }
    Throws(3, () => m.Migrate("IFC9"), "unknown migration target");
}

// Federation.
{
    using var a = Model.Open(sample, schemas);
    using var b = Model.Open(sample, schemas);
    var old = b.Migrate("IFC2X3");
    using (old.Model)
    {
        var fed = Model.Federate([a, old.Model], spatial: "name", names: ["a.ifc", "b.ifc"]);
        using (fed.Model)
        {
            Check(fed.Model.Schema == a.Schema, "federated in the base schema");
            Check(fed.Model.InstancesOf("IfcProject").Length == 1, "one project");
            Check(fed.Model.InstancesOf("IfcProduct").Length == a.InstancesOf("IfcProduct").Length, "products merged");
            Check((string)fed.Report["files"]![1]!["migratedFrom"]! == "IFC2X3", "federation report");
        }
        Throws(8, () => Model.Federate([a, old.Model], spatial: "nope"), "unknown federation option");
    }
}

// Geometry from primitives.
foreach (var schema in new[] { "IFC2X3", "IFC4", "IFC4X3" })
{
    using var m = Model.New(schemas, schema);
    var a = m.Author;
    a.Project(new { Unit = "mm" });
    var block = (ulong)a.Box(new { Size = new[] { 2.0, 2.0, 2.0 } })["item"]!;
    var drill = (ulong)a.Cylinder(new { Radius = 0.5, Height = 3.0, Position = new { Location = new[] { 1.0, 1.0, -0.5 } } })["item"]!;
    var drilled = (ulong)a.Boolean(new { Op = "difference", First = block, Second = drill })["item"]!;
    Check(Math.Abs((double)a.Measure(drilled)["volume"]! - (8 - Math.PI / 2)) < 0.05, $"{schema}: drilled block");
    var clipped = (ulong)a.Clip(new { Item = block, Location = new[] { 0.0, 0.0, 1.0 }, Normal = new[] { 0.0, 0.0, 1.0 } })["item"]!;
    Check(Math.Abs((double)a.Measure(clipped)["volume"]! - 4) < 1e-6, $"{schema}: clipped block");
    var moved = (ulong)a.Transform(new { Item = block, Scale = 0.5, Rotate = new { Angle = 45.0 }, Translate = new[] { 10.0, 0.0, 0.0 } })["item"]!;
    var mm = a.Measure(moved);
    Check(Math.Abs((double)mm["volume"]! - 1) < 1e-6 && Math.Abs((double)mm["centroid"]![0]! - 10) < 1e-6, $"{schema}: moved block");
    foreach (var item in new[] { drilled, clipped, moved })
        a.Element(new { Entity = "IfcBuildingElementProxy", Items = new[] { item } });
    Check((bool)m.Validate()["valid"]!, $"{schema}: geometry valid");
    Throws(8, () => a.Boolean(new { Op = "xor", First = block, Second = drill }), "unknown Boolean");
}

// Authoring, mesh Booleans and coordinate reference systems.
{
    var cube = new JsonObject
    {
        ["positions"] = new JsonArray(-1, -1, -1, 1, -1, -1, 1, 1, -1, -1, 1, -1, -1, -1, 1, 1, -1, 1, 1, 1, 1, -1, 1, 1),
        ["indices"] = new JsonArray(0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7, 6, 3, 0, 4, 3, 4, 7),
    };
    foreach (var schema in new[] { "IFC2X3", "IFC4", "IFC4X3" })
    {
        using var m = Model.New(schemas, schema);
        var a = m.Author;
        var ids = a.Project(new { Name = "Test", Unit = "mm" });
        Check(ids["storeys"]!.AsArray().Count == 1, $"{schema}: project");
        var body = a.Extrusion(new { Profile = new { Rectangle = new[] { 5.0, 0.3 } }, Depth = 3.0 });
        var wall = a.Element(new { Entity = "IfcWall", Items = new[] { (ulong)body["item"]! }, PredefinedType = "SOLIDWALL" });
        var hole = a.Extrusion(new { Profile = new { Rectangle = new[] { 1.0, 0.5 } }, Depth = 2.0 });
        a.Opening(new { Host = (ulong)wall["element"]!, Items = new[] { (ulong)hole["item"]! }, Placement = new { Location = new[] { 0.0, 0.0, 0.5 } } });
        a.Color(new { Items = new[] { (ulong)body["item"]! }, Color = new[] { 0.8, 0.8, 0.8 } });
        a.Properties(new { Objects = new[] { (ulong)wall["element"]! }, Name = "Pset_WallCommon", Properties = new Dictionary<string, object> { ["IsExternal"] = true } });
        var geo = a.Georeference(new { Crs = "EPSG:32632", Latitude = 45.07, Longitude = 7.69, TrueNorth = 10.0 });
        Check((double)geo["eastings"]! > 390000, $"{schema}: georeference");
        var mesh = m.Mesh((ulong)wall["element"]!, new GeometryOptions { Coordinates = "project" });
        Check(Math.Abs((double)mesh["volume"]! - 3.9) < 1e-6, $"{schema}: wall volume {mesh["volume"]}");
        var cut = Ifc.MeshBoolean(mesh, cube, "difference");
        Check((bool)cut["closed"]!, $"{schema}: Boolean closed");
        var item = a.Mesh(new JsonObject { ["positions"] = cut["positions"]!.DeepClone(), ["indices"] = cut["indices"]!.DeepClone() });
        var proxy = a.Element(new { Entity = "IfcBuildingElementProxy", Items = new[] { (ulong)item["item"]! }, Placement = new { Absolute = true } });
        var back = m.Mesh((ulong)proxy["element"]!, new GeometryOptions { Coordinates = "project" });
        Check(Math.Abs((double)back["volume"]! - (double)cut["volume"]!) < 1e-6, $"{schema}: mesh written back");
        Check((bool)m.Validate()["valid"]!, $"{schema}: authored model valid");
        Throws(8, () => a.Run("nothing"), "unknown authoring operation");
    }
    Check((double)Crs.ToMap("EPSG:32632", 45, 9)["easting"]! == 500000, "CRS to map");
    Check((string)Crs.Info("32632")["kind"]! == "Projected CRS", "CRS info");
    Check((int)Crs.Find(45.07, 7.69)["utm"]!["code"]! == 32632, "CRS find");
    var there = Crs.ToMap("EPSG:32632", 45.07, 7.69);
    var latlon = Crs.ToLatLon("EPSG:32632", (double)there["easting"]!, (double)there["northing"]!);
    Check(Math.Abs((double)latlon["latitude"]! - 45.07) < 1e-9, "CRS round trip");
    Check((double)Crs.MapConversion("EPSG:32632", 45.07, 7.69, unit: "mm")["mapConversion"]!["scale"]! == 0.001, "map conversion");
}

if (failures > 0)
{
    Console.Error.WriteLine($"{failures} checks failed");
    return 1;
}
Console.WriteLine(".NET binding: every check passed");
return 0;
