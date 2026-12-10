# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""A tour of the ifcforge Python binding: every example of docs/python.md,
run on the buildingSMART samples.

    python3 bindings/python/examples/tour.py <repository> <output directory>

The repository holds schemas/ (scripts/fetch-schemas.sh) and samples/
(scripts/fetch-samples.sh). Every check is an assert: the script ends
with "tour: every example ran" when they all hold.
"""

import io
import json
import os
import sys
import tempfile
import uuid

import ifcforge
from ifcforge import IFCXML, IFCZIP, IFCZIP_XML, STEP, enum, ref, typed

ROOT = sys.argv[1] if len(sys.argv) > 1 else "."
OUT = sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp(prefix="ifcforge-tour-")
os.makedirs(OUT, exist_ok=True)
SAMPLE = os.path.join(
    ROOT, "samples", "4.0.2.1__ISO_Spec_-_ReferenceView_V1.2__wall-with-opening-and-window.ifc"
)
SCENE = os.path.join(ROOT, "samples", "4.0.2.1__Simple-Scene__Building-Architecture.ifc")


# --- [library] -------------------------------------------------------------
def library():
    print("ifcforge", ifcforge.version())
    for entry in ifcforge.registry():
        if entry["status"] == "current":
            print(entry["id"], entry["file_schema"], entry["release"])
    print(ifcforge.detect_schema(SAMPLE))  # 'IFC4_ADD2_TC1'
    with open(SAMPLE, "rb") as f:
        assert ifcforge.detect_schema(f.read()) == "IFC4_ADD2_TC1"


# --- [schemas] -------------------------------------------------------------
def schemas_examples():
    schemas = ifcforge.Schemas(os.path.join(ROOT, "schemas"))  # <dir>/<id>.exp
    schemas.add_directory(os.path.join(ROOT, "schemas"))  # more directories
    with open(os.path.join(ROOT, "schemas", "IFC4_ADD2_TC1.exp"), encoding="utf-8") as f:
        schemas.add_text("IFC4_ADD2_TC1", f.read())  # or a text from anywhere
    return schemas


# --- [open] ----------------------------------------------------------------
def open_examples(schemas):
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
        assert e.kind == "io"
    return model


# --- [info] ----------------------------------------------------------------
def info_examples(model):
    info = model.info
    print(info["schema"], info["format"], info["instances"])  # IFC4 STEP (ISO 10303-21) 127
    for record in info["header"]:
        print(record["name"], record["params"])
    file_name = next(r for r in info["header"] if r["name"] == "FILE_NAME")
    print("author:", file_name["params"][2], "application:", file_name["params"][5])
    assert model.schema == "IFC4"
    assert info["reading_errors"] == 0 and not info["read_only"]


# --- [enumerate] -----------------------------------------------------------
def enumerate_examples(model):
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
    return wall


# --- [read] ----------------------------------------------------------------
def read_examples(model, wall):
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

    # Unknown names are errors, not None.
    try:
        model.get(wall, "Nmae")
    except ifcforge.Error as e:
        assert e.kind == "value"


def value_forms(model):
    """Reads every kind of value and tells what it is."""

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

    for prop in model.instances_of("IfcPropertySingleValue")[:3]:
        print(model.get(prop, "Name"), "->", describe(model.get(prop, "NominalValue")))
    return describe


# --- [query] ---------------------------------------------------------------
def query_examples(model):
    def refs(value):
        """The ids in a reference or a list of references."""
        if value is None:
            return []
        if isinstance(value, dict):
            return [value["ref"]] if "ref" in value else []
        return [x["ref"] for x in value if isinstance(x, dict) and "ref" in x]

    # The spatial structure, from the project down.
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

    # Where an element is: its storey (or other spatial element).
    def container(element):
        for rel in refs(model.get(element, "ContainedInStructure")):
            return model.get(rel, "RelatingStructure")["ref"]
        return None

    wall = model.instances_of("IfcWall")[0]
    print("container:", model.entity_name(container(wall)))

    # BOOLEAN and LOGICAL values are enumeration items (.T. .F. .U.), and a
    # SELECT value carries its type: plain() gives Python values.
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

    # Property sets and quantities of an object, as dictionaries.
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

    # The type object, the materials, the openings and what fills them.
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

    # The absolute position of a placement (translations only).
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

    # Finding instances by value: GlobalId, name, property value.
    by_guid = {model.get(i, "GlobalId"): i for i in model.instances_of("IfcRoot")}
    guid = model.get(wall, "GlobalId")
    assert by_guid[guid] == wall
    named = [i for i in model.instances_of("IfcProduct") if "Wall" in (model.get(i, "Name") or "")]
    external = [
        i
        for i in model.instances_of("IfcElement")
        if property_sets(i).get("Pset_WallCommon", {}).get("IsExternal") is True
    ]
    print(len(named), "named *Wall*,", len(external), "external")
    assert external == [wall]
    return refs, property_sets


# --- [dictionary] ----------------------------------------------------------
def dictionary_examples(model):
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


# --- [edit] ----------------------------------------------------------------
def new_guid():
    """A new IfcGloballyUniqueId: a random UUID in IFC's 22-character base 64."""
    chars = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz_$"
    n = uuid.uuid4().int
    out = []
    for _ in range(22):
        out.append(chars[n & 63])
        n >>= 6
    return "".join(reversed(out))


def edit_examples(model, refs, property_sets):
    wall = model.instances_of("IfcWall")[0]

    # Simple values: the declared type decides how a value is read.
    model.set(wall, "Name", "Wall W-01")  # IfcLabel: a string
    model.set(wall, "Description", None)  # None unsets ($)
    model.unset(wall, "Tag")
    model.set(wall, "PredefinedType", "SOLIDWALL")  # an enumeration: a string...
    model.set(wall, "PredefinedType", enum("SOLIDWALL"))  # ...or {"enum": ...}
    assert model.get(wall, "PredefinedType") == {"enum": "SOLIDWALL"}

    # Values are checked against the schema.
    for attribute, value in [
        ("Name", 12),  # not a string
        ("PredefinedType", "ROUND"),  # not an item of IfcWallTypeEnum
        ("GlobalId", "short"),  # IfcGloballyUniqueId is 22 characters
        ("ObjectPlacement", ref(wall)),  # an IfcWall is not an IfcObjectPlacement
        ("IsDefinedBy", []),  # inverse attributes follow the relationships
    ]:
        try:
            model.set(wall, attribute, value)
            raise AssertionError(attribute)
        except ifcforge.Error as e:
            print("refused:", e)

    # New instances: attributes by name; the others start unset.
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

    # SELECT values: a defined type is given with its type name.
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
    print(property_sets(column))  # {'Pset_ColumnCommon': {'Height': 3000.0, ...}}
    assert property_sets(column)["Pset_ColumnCommon"]["LoadBearing"] is True

    # Put the column in the wall's storey: extend the containment relationship.
    rel = refs(model.get(wall, "ContainedInStructure"))[0]
    model.aggregate_add(rel, "RelatedElements", ref(column))
    model.aggregate_add(rel, "RelatedElements", ref(beam))
    # Aggregates element by element.
    model.aggregate_insert(pset, "HasProperties", 0, ref(fire))  # before index 0
    model.aggregate_remove(pset, "HasProperties", 0)
    model.aggregate_set(point, "Coordinates", 1, 250.0)  # replace one element
    assert model.get(point, "Coordinates") == [1000.0, 250.0, 0.0]

    # Deleting removes every reference to the instance.
    model.delete(beam)
    assert ref(beam) not in model.get(rel, "RelatedElements")

    # Transactions: everything between begin and rollback is undone.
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

    # Read-only access refuses every change.
    model.read_only = True
    try:
        model.set(wall, "Name", "x")
    except ifcforge.Error as e:
        print("read-only:", e)
    model.read_only = False

    # The header.
    header = model.info["header"]
    for record in header:
        if record["name"] == "FILE_NAME":
            record["params"][2] = ["Jane Designer"]  # author
            record["params"][3] = ["Example Office"]  # organization
    model.set_header(header)
    return column


# --- [new] -----------------------------------------------------------------
def new_model(schemas):
    """A minimal IFC4.3 project, from nothing."""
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
    for d in report["instances"]["diagnostics"]:
        print(d)
    for f in report["rules"]["failures"]:
        print(f["message"])
    assert report["valid"], report
    model.save(os.path.join(OUT, "tour-new.ifc"))
    return model


# --- [validate] ------------------------------------------------------------
def validate_examples(model, column):
    report = model.validate()  # instances against the schema, and every rule
    print("valid:", report["valid"])
    print(report["instances"]["checked"], "instances,", report["rules"]["evaluations"], "rule evaluations")
    quick = model.validate(rules=False)  # types, bounds, references only
    assert "valid" in quick

    # A problem of each kind.
    model.set(column, "GlobalId", None)  # mandatory attribute unset
    bad = model.create("IfcDirection", DirectionRatios=[0.0, 0.0, 0.0])  # a WHERE rule fails
    report = model.validate(max_items=20)
    for d in report["instances"]["diagnostics"]:
        print(d["severity"], f"#{d['instance']}", d["message"])
    for f in report["rules"]["failures"]:
        print(f["kind"], f["rule"], f"#{f['instance']}" if f["instance"] else "", f["message"])
    assert not report["valid"]
    one = model.validate_instance(bad)  # one instance alone
    assert one["rules"]["violations"] == 1
    model.delete(bad)
    model.set(column, "GlobalId", new_guid())


# --- [write] ---------------------------------------------------------------
def write_examples(model):
    # By extension: .ifc (STEP), .ifcXML, .ifcZIP (holding STEP).
    model.save(os.path.join(OUT, "tour.ifc"))
    model.save(os.path.join(OUT, "tour.ifcXML"))
    model.save(os.path.join(OUT, "tour.ifcZIP"), progress=lambda s, d, t, x: None)

    # In memory, any format.
    step = model.to_bytes()  # STEP
    xml = model.to_bytes(IFCXML)
    zipped = model.to_bytes(IFCZIP)
    zipped_xml = model.to_bytes(IFCZIP_XML)  # ifcZIP holding ifcXML
    print(len(step), len(xml), len(zipped), len(zipped_xml))

    # Streamed, a piece at a time: to a file object or a function.
    with open(os.path.join(OUT, "tour-streamed.ifcZIP"), "wb") as f:
        model.write_to(f, IFCZIP)
    pieces = []
    model.write_to(pieces.append, STEP)
    assert b"".join(pieces) == step

    # Read back: the same instances.
    again = ifcforge.Model.from_bytes(zipped_xml, model._schemas)
    assert len(again) == len(model)
    again.close()


# --- [migrate] -------------------------------------------------------------
def migrate_examples(model, schemas):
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
    assert report["verdict"] in ("lossless", "lossy")
    newer.close()

    for change in ifcforge.migration_preview(schemas, "IFC4", "IFC2X3")[:5]:
        print(change["kind"], change["entity"], change.get("attribute"), "LOSS" if change["loss"] else "")


# --- [geometry] ------------------------------------------------------------
def geometry_examples(schemas):
    with ifcforge.Model.open(SCENE, schemas) as scene:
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


# --- [large] ---------------------------------------------------------------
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


def large_examples(schemas):
    schemas.set_spill(FileSpill(os.path.join(OUT, "spill.bin")))
    with open(SCENE, "rb") as source:
        model = ifcforge.Model.from_file(source, schemas, memory_budget=1 << 20)
        for wall in model.instances_of("IfcWall"):
            model.set(wall, "Name", "renamed")
        with open(os.path.join(OUT, "tour-large.ifcZIP"), "wb") as out:
            model.write_to(out, IFCZIP)
        model.close()
    schemas.set_spill(None)  # temporary files again


def main():
    library()
    schemas = schemas_examples()
    model = open_examples(schemas)
    info_examples(model)
    wall = enumerate_examples(model)
    read_examples(model, wall)
    value_forms(model)
    refs, property_sets = query_examples(model)
    dictionary_examples(model)
    column = edit_examples(model, refs, property_sets)
    validate_examples(model, column)
    assert model.validate()["valid"]
    write_examples(model)
    migrate_examples(model, schemas)
    geometry_examples(schemas)
    new_model(schemas).close()
    large_examples(schemas)
    model.close()
    schemas.close()
    print("tour: every example ran")


if __name__ == "__main__":
    main()
