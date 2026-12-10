// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

// A tour of the ifcforge .NET binding: every example of docs/dotnet.md, run
// on the buildingSMART samples.
//
//   dotnet run --project bindings/dotnet/Ifcforge.Examples -- <repository> <output directory>
//
// Every check throws when it does not hold; the program ends with
// "tour: every example ran".

using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.Json.Nodes;
using Ifcforge;

static class Tour
{
    static string Root = ".";
    static string Out = ".";
    static string Sample = "";
    static string Scene = "";

    static void Check(bool condition, string what)
    {
        if (!condition) throw new Exception("failed: " + what);
    }

    static int Main(string[] args)
    {
        Root = args.Length > 0 ? args[0] : ".";
        Out = args.Length > 1 ? args[1] : Path.Combine(Path.GetTempPath(), "ifcforge-tour");
        Directory.CreateDirectory(Out);
        Sample = Path.Combine(Root, "samples", "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc");
        Scene = Path.Combine(Root, "samples", "4.0.2.1__Simple-Scene__Building-Architecture.ifc");

        Library();
        using var schemas = SchemasExamples();
        using var model = OpenExamples(schemas);
        InfoExamples(model);
        ulong wall = EnumerateExamples(model);
        ReadExamples(model, wall);
        ValueForms(model);
        QueryExamples(model);
        DictionaryExamples(model);
        ulong column = EditExamples(model);
        ValidateExamples(model, column);
        Check((bool)model.Validate()["valid"]!, "the edited model is valid");
        WriteExamples(model, schemas);
        MigrateExamples(model, schemas);
        GeometryExamples(schemas);
        NewModel(schemas).Dispose();
        LargeExamples(schemas);
        Console.WriteLine("tour: every example ran");
        return 0;
    }

    // --- [library] ---------------------------------------------------------
    static void Library()
    {
        Console.WriteLine($"ifcforge {Ifc.Version}");
        foreach (var entry in Ifc.Registry())
            if ((string)entry!["status"]! == "current")
                Console.WriteLine($"{entry["id"]} {entry["file_schema"]!.ToJsonString()} {entry["release"]}");
        Console.WriteLine(Ifc.DetectSchema(Sample));                  // IFC4_ADD2_TC1
        Check(Ifc.DetectSchema(File.ReadAllBytes(Sample)) == "IFC4_ADD2_TC1", "detect from bytes");
    }

    // --- [schemas] ---------------------------------------------------------
    static Schemas SchemasExamples()
    {
        var schemas = new Schemas(Path.Combine(Root, "schemas"));     // <dir>/<id>.exp
        schemas.AddDirectory(Path.Combine(Root, "schemas"));          // more directories
        schemas.AddText("IFC4_ADD2_TC1", File.ReadAllText(Path.Combine(Root, "schemas", "IFC4_ADD2_TC1.exp")));
        return schemas;
    }

    // --- [open] ------------------------------------------------------------
    static Model OpenExamples(Schemas schemas)
    {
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
            Check(false, "a missing file is an error");
        }
        catch (IfcException e)
        {
            Console.WriteLine($"{e.Kind} {e.Code} {e.Message}");      // io 1 ...
            Check(e.Kind == "io", "io error");
        }
        return model;
    }

    // --- [info] ------------------------------------------------------------
    static void InfoExamples(Model model)
    {
        JsonObject info = model.Info;
        Console.WriteLine($"{info["schema"]} {info["format"]} {info["instances"]}");
        foreach (var record in info["header"]!.AsArray())
            Console.WriteLine($"{record!["name"]} {record["params"]!.ToJsonString()}");
        var fileName = info["header"]!.AsArray().First(r => (string)r!["name"]! == "FILE_NAME")!;
        Console.WriteLine($"author: {fileName["params"]![2]!.ToJsonString()} application: {fileName["params"]![5]}");
        Check(model.Schema == "IFC4", "schema");
        Check((long)info["reading_errors"]! == 0 && !(bool)info["read_only"]!, "info");
    }

    // --- [enumerate] -------------------------------------------------------
    static ulong EnumerateExamples(Model model)
    {
        Console.WriteLine(model.Count);                               // every instance
        ulong[] ids = model.Ids();                                    // in file order
        Check(model.Contains(ids[0]) && !model.Contains(999999), "contains");

        ulong[] walls = model.InstancesOf("IfcWall");                 // IfcWall and its subtypes
        ulong[] exact = model.InstancesOf("IfcWall", subtypes: false); // IfcWall only
        ulong[] elements = model.InstancesOf("IfcBuildingElement");   // any abstract supertype
        Console.WriteLine($"{walls.Length} {exact.Length} {elements.Length}");

        ulong wall = walls[0];
        Console.WriteLine(model.EntityName(wall));                    // IfcWall
        Check(model.IsKindOf(wall, "IfcProduct") && !model.IsKindOf(wall, "IfcSpace"), "kind of");

        // A census of the model.
        var census = ids.GroupBy(model.EntityName).OrderByDescending(g => g.Count()).Take(5);
        foreach (var g in census)
            Console.WriteLine($"{g.Count(),6} {g.Key}");
        return wall;
    }

    // --- [read] ------------------------------------------------------------
    static void ReadExamples(Model model, ulong wall)
    {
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

        // Unknown names are errors, not null.
        try
        {
            model.Get(wall, "Nmae");
            Check(false, "unknown attribute");
        }
        catch (IfcException e)
        {
            Check(e.Kind == "value", "unknown attribute kind");
        }
    }

    /// <summary>Tells what a value is.</summary>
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

    static void ValueForms(Model model)
    {
        foreach (ulong prop in model.InstancesOf("IfcPropertySingleValue").Take(3))
            Console.WriteLine($"{model.Get(prop, "Name")} -> {Describe(model, model.Get(prop, "NominalValue"))}");
    }

    // --- [query] -----------------------------------------------------------
    /// <summary>The ids in a reference or a list of references.</summary>
    static IEnumerable<ulong> Refs(JsonNode? value) => value switch
    {
        JsonObject o when o["ref"] is not null => new[] { (ulong)o["ref"]! },
        JsonArray a => a.OfType<JsonObject>().Where(x => x["ref"] is not null).Select(x => (ulong)x["ref"]!),
        _ => Array.Empty<ulong>(),
    };

    /// <summary>
    /// A value as plain .NET: BOOLEAN and LOGICAL items as bool or null,
    /// other items as strings, SELECT values as their inner value.
    /// </summary>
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

    /// <summary>Property sets and quantities of an object.</summary>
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

    static void QueryExamples(Model model)
    {
        // The spatial structure, from the project down.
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
        ulong wall = model.InstancesOf("IfcWall")[0];
        ulong storey = Refs(model.Get(wall, "ContainedInStructure"))
            .Select(rel => (ulong)model.Get(rel, "RelatingStructure")!["ref"]!).First();
        Console.WriteLine($"container: {model.EntityName(storey)}");

        // Property sets and quantities.
        foreach (var (name, values) in PropertySets(model, wall))
            Console.WriteLine($"{name}: " + string.Join(", ", values.Select(kv => $"{kv.Key}={kv.Value}")));

        // The type object, the materials, the openings and what fills them.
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
        Console.WriteLine($"wall origin: {Origin((ulong)model.Get(wall, "ObjectPlacement")!["ref"]!)}");

        // Finding instances by value: GlobalId, name, property value.
        var byGuid = model.InstancesOf("IfcRoot").ToDictionary(i => (string)model.Get(i, "GlobalId")!);
        Check(byGuid[(string)model.Get(wall, "GlobalId")!] == wall, "by GlobalId");
        var named = model.InstancesOf("IfcProduct").Where(i => ((string?)model.Get(i, "Name") ?? "").Contains("Wall")).ToList();
        var external = model.InstancesOf("IfcElement")
            .Where(i => PropertySets(model, i).TryGetValue("Pset_WallCommon", out var p)
                        && p.TryGetValue("IsExternal", out var v) && v is true)
            .ToList();
        Console.WriteLine($"{named.Count} named *Wall*, {external.Count} external");
        Check(external.SequenceEqual(new[] { wall }), "external walls");
    }

    // --- [dictionary] ------------------------------------------------------
    static void DictionaryExamples(Model model)
    {
        foreach (var a in model.Attributes("IfcWall"))
            Console.WriteLine($"{a!["index"]?.ToString() ?? "-"} {a["name"]} {a["kind"]} {a["type"]} {((bool)a["optional"]! ? "OPTIONAL" : "")}");
        var info = model.EntityInfo("IfcWall");
        Console.WriteLine($"{info["supertypes"]!.ToJsonString()} {info["subtypes"]!.ToJsonString()} {info["abstract"]} {info["where_rules"]!.ToJsonString()}");
        Console.WriteLine(model.TypeInfo("IfcWallTypeEnum")["items"]!.ToJsonString());
        Console.WriteLine(model.TypeInfo("IfcValue").ToJsonString());   // select: members
        Console.WriteLine(model.TypeInfo("IfcLabel").ToJsonString());   // defined: underlying
        var schema = model.SchemaInfo();
        Console.WriteLine($"{schema["name"]} {schema["entities"]!.AsArray().Count} entities {schema["types"]!.AsArray().Count} types");
        foreach (var rule in schema["global_rules"]!.AsArray())
            Console.WriteLine($"rule {rule!["name"]} on {rule["entities"]!.ToJsonString()}");
    }

    // --- [edit] ------------------------------------------------------------
    /// <summary>A new IfcGloballyUniqueId: a random GUID in IFC's 22-character base 64.</summary>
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

    static ulong EditExamples(Model model)
    {
        ulong wall = model.InstancesOf("IfcWall")[0];

        // Simple values: the declared type decides how a value is read.
        model.Set(wall, "Name", "Wall W-01");                     // IfcLabel: a string
        model.Set(wall, "Description", (JsonNode?)null);          // null unsets ($)
        model.Unset(wall, "Tag");
        model.Set(wall, "PredefinedType", "SOLIDWALL");           // an enumeration: a string...
        model.Set(wall, "PredefinedType", Ifc.Enum("SOLIDWALL")); // ...or {"enum": ...}
        Check(model.Get(wall, "PredefinedType")!.ToJsonString() == "{\"enum\":\"SOLIDWALL\"}", "enum");

        // Values are checked against the schema.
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
            try
            {
                model.Set(wall, attribute, value);
                Check(false, attribute);
            }
            catch (IfcException e)
            {
                Console.WriteLine($"refused: {e.Message}");
            }
        }

        // New instances: attributes by name; the others start unset.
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

        // SELECT values: a defined type is given with its type name.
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
        Check(PropertySets(model, column)["Pset_ColumnCommon"]["LoadBearing"] is true, "property set");

        // Put the column in the wall's storey: extend the containment relationship.
        ulong rel = Refs(model.Get(wall, "ContainedInStructure")).First();
        model.AggregateAdd(rel, "RelatedElements", Ifc.Ref(column));
        model.AggregateAdd(rel, "RelatedElements", Ifc.Ref(beam));
        // Aggregates element by element.
        model.AggregateInsert(pset, "HasProperties", 0, Ifc.Ref(fire));
        model.AggregateRemove(pset, "HasProperties", 0);
        model.AggregateSet(point, "Coordinates", 1, 250.0);
        Check(model.Get(point, "Coordinates")!.ToJsonString() == "[1000.0,250.0,0.0]", "aggregate set");

        // Deleting removes every reference to the instance.
        model.Delete(beam);
        Check(!Refs(model.Get(rel, "RelatedElements")).Contains(beam), "delete");

        // Transactions: everything between Begin and Rollback is undone.
        long before = model.Count;
        model.Begin();
        model.Create("IfcCartesianPoint", new JsonObject { ["Coordinates"] = new JsonArray(0.0, 0.0) });
        model.Commit();
        Check(model.Count == before + 1, "commit");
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
        Check((string)model.Get(column, "Name")! == "C-01", "rollback");

        // Read-only access refuses every change.
        model.ReadOnly = true;
        try
        {
            model.Set(wall, "Name", "x");
            Check(false, "read-only");
        }
        catch (IfcException e)
        {
            Console.WriteLine($"read-only: {e.Message}");
        }
        model.ReadOnly = false;

        // The header.
        var header = model.Info["header"]!.AsArray();
        foreach (var record in header)
            if ((string)record!["name"]! == "FILE_NAME")
            {
                record["params"]![2] = new JsonArray("Jane Designer");    // author
                record["params"]![3] = new JsonArray("Example Office");   // organization
            }
        model.SetHeader(header);
        return column;
    }

    // --- [new] -------------------------------------------------------------
    static Model NewModel(Schemas schemas)
    {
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
        JsonObject Rooted(string name, JsonObject? more = null)
        {
            var o = new JsonObject { ["GlobalId"] = NewGuid(), ["OwnerHistory"] = Ifc.Ref(owner), ["Name"] = name };
            if (more is not null)
                foreach (var (k, v) in more.ToList())
                {
                    more.Remove(k);
                    o[k] = v;
                }
            return o;
        }
        ulong project = model.Create("IfcProject", Rooted("Tour project", new JsonObject
        {
            ["RepresentationContexts"] = new JsonArray(Ifc.Ref(context)),
            ["UnitsInContext"] = Ifc.Ref(model.Create("IfcUnitAssignment", new JsonObject { ["Units"] = units })),
        }));
        ulong sitePlace = Placement();
        ulong site = model.Create("IfcSite", Rooted("Site", new JsonObject { ["ObjectPlacement"] = Ifc.Ref(sitePlace), ["CompositionType"] = "ELEMENT" }));
        ulong buildingPlace = Placement(sitePlace);
        ulong building = model.Create("IfcBuilding", Rooted("Building", new JsonObject { ["ObjectPlacement"] = Ifc.Ref(buildingPlace), ["CompositionType"] = "ELEMENT" }));
        ulong storeyPlace = Placement(buildingPlace);
        ulong storey = model.Create("IfcBuildingStorey", Rooted("Ground floor", new JsonObject
        {
            ["ObjectPlacement"] = Ifc.Ref(storeyPlace),
            ["CompositionType"] = "ELEMENT",
            ["Elevation"] = 0.0,
        }));
        foreach (var (parent, child) in new[] { (project, site), (site, building), (building, storey) })
            model.Create("IfcRelAggregates", Rooted("", new JsonObject
            {
                ["RelatingObject"] = Ifc.Ref(parent),
                ["RelatedObjects"] = new JsonArray(Ifc.Ref(child)),
            }));
        var walls = new JsonArray();
        for (int i = 0; i < 3; i++)
            walls.Add(Ifc.Ref(model.Create("IfcWall", Rooted($"W-{i + 1:00}", new JsonObject
            {
                ["ObjectPlacement"] = Ifc.Ref(Placement(storeyPlace, 5000.0 * i)),
                ["PredefinedType"] = "STANDARD",
            }))));
        model.Create("IfcRelContainedInSpatialStructure", Rooted("", new JsonObject
        {
            ["RelatedElements"] = walls,
            ["RelatingStructure"] = Ifc.Ref(storey),
        }));
        var report = model.Validate();
        foreach (var f in report["rules"]!["failures"]!.AsArray())
            Console.WriteLine(f!["message"]);
        Check((bool)report["valid"]!, "the new model is valid: " + report.ToJsonString());
        model.Save(Path.Combine(Out, "tour-new.ifc"));
        return model;
    }

    // --- [validate] --------------------------------------------------------
    static void ValidateExamples(Model model, ulong column)
    {
        var report = model.Validate();              // instances against the schema, and every rule
        Console.WriteLine($"valid: {report["valid"]}");
        Console.WriteLine($"{report["instances"]!["checked"]} instances, {report["rules"]!["evaluations"]} rule evaluations");
        var quick = model.Validate(rules: false);   // types, bounds, references only
        Check(quick["valid"] is not null, "quick");

        // A problem of each kind.
        model.Set(column, "GlobalId", (JsonNode?)null);  // mandatory attribute unset
        ulong bad = model.Create("IfcDirection", new JsonObject { ["DirectionRatios"] = new JsonArray(0.0, 0.0, 0.0) });
        report = model.Validate(maxItems: 20);
        foreach (var d in report["instances"]!["diagnostics"]!.AsArray())
            Console.WriteLine($"{d!["severity"]} #{d["instance"]} {d["message"]}");
        foreach (var f in report["rules"]!["failures"]!.AsArray())
            Console.WriteLine($"{f!["kind"]} {f["rule"]} {f["message"]}");
        Check(!(bool)report["valid"]!, "invalid");
        var one = model.ValidateInstance(bad);      // one instance alone
        Check((long)one["rules"]!["violations"]! == 1, "one instance");
        model.Delete(bad);
        model.Set(column, "GlobalId", NewGuid());
    }

    // --- [write] -----------------------------------------------------------
    static void WriteExamples(Model model, Schemas schemas)
    {
        // By extension: .ifc (STEP), .ifcXML, .ifcZIP (holding STEP).
        model.Save(Path.Combine(Out, "tour.ifc"));
        model.Save(Path.Combine(Out, "tour.ifcXML"));
        model.Save(Path.Combine(Out, "tour.ifcZIP"), (s, d, t, x) => { });

        // In memory, any format.
        byte[] step = model.ToBytes();
        byte[] xml = model.ToBytes(IfcFormat.IfcXml);
        byte[] zipped = model.ToBytes(IfcFormat.IfcZip);
        byte[] zippedXml = model.ToBytes(IfcFormat.IfcZipXml);   // ifcZIP holding ifcXML
        Console.WriteLine($"{step.Length} {xml.Length} {zipped.Length} {zippedXml.Length}");

        // Streamed, a piece at a time, to any stream.
        using (var file = File.Create(Path.Combine(Out, "tour-streamed.ifcZIP")))
            model.WriteTo(file, IfcFormat.IfcZip);
        var memory = new MemoryStream();
        model.WriteTo(memory, IfcFormat.Step);
        Check(memory.ToArray().SequenceEqual(step), "streamed STEP");

        // Read back: the same instances.
        using var again = Model.FromBytes(zippedXml, schemas);
        Check(again.Count == model.Count, "read back");
    }

    // --- [geometry] --------------------------------------------------------
    static void GeometryExamples(Schemas schemas)
    {
        using var scene = Model.Open(Scene, schemas);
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
    }

    // --- [migrate] ---------------------------------------------------------
    static void MigrateExamples(Model model, Schemas schemas)
    {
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
    }

    // --- [large] -----------------------------------------------------------
    static void LargeExamples(Schemas schemas)
    {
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
    }
}
