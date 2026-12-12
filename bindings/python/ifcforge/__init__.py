# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""ifcforge for Python: open, navigate, edit, validate and write IFC models
(STEP, ifcXML, ifcZIP) through the ifcforge C library, with ctypes only.

    import ifcforge
    schemas = ifcforge.Schemas("schemas")          # <id>.exp files
    with ifcforge.Model.open("house.ifc", schemas) as model:
        for wall in model.instances_of("IfcWall"):
            print(wall, model.get(wall, "Name"))
        model.set(wall, "Name", "Renamed")
        print(model.validate()["valid"])
        model.save("house.ifcZIP")

Values follow the JSON form of the C API (see ``ifcforge.h``): ``None``
for ``$``, numbers, strings, lists, ``{"ref": 12}`` for a reference,
``{"enum": "ELEMENT"}``, ``{"type": "IFCLABEL", "value": "a"}`` for a
SELECT value. The helpers :func:`ref`, :func:`enum` and :func:`typed`
build them.

The native library is looked for in ``IFCFORGE_LIBRARY`` (a path), next
to this package, then in the usual library paths.
"""

import array
import ctypes
import ctypes.util
import json
import os
import struct
import sys

__all__ = [
    "Error",
    "Model",
    "Schemas",
    "STEP",
    "IFCXML",
    "IFCZIP",
    "IFCZIP_XML",
    "IFCX",
    "GEOMETRY_GLB",
    "GEOMETRY_OBJ",
    "GeometryParser",
    "crs_find",
    "crs_info",
    "crs_map_conversion",
    "crs_to_latlon",
    "crs_to_map",
    "mesh_boolean",
    "detect_schema",
    "enum",
    "ref",
    "registry",
    "typed",
    "version",
]

STEP, IFCXML, IFCZIP, IFCZIP_XML, IFCX = 0, 1, 2, 3, 4
GEOMETRY_GLB, GEOMETRY_OBJ = 0, 1

_ERRORS = {
    1: "io",
    2: "read",
    3: "schema",
    4: "not found",
    5: "decode",
    6: "value",
    7: "evaluation",
    8: "argument",
    9: "internal",
}


class Error(Exception):
    """An error of the library: ``code`` is one of the IFC_ERR_* codes."""

    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.kind = _ERRORS.get(code, "unknown")


def _library_names():
    if sys.platform == "win32":
        return ["ifcforge.dll"]
    if sys.platform == "darwin":
        return ["libifcforge.dylib"]
    return ["libifcforge.so"]


def _load():
    env = os.environ.get("IFCFORGE_LIBRARY")
    if env:
        return ctypes.CDLL(env)
    here = os.path.dirname(os.path.abspath(__file__))
    for name in _library_names():
        path = os.path.join(here, name)
        if os.path.exists(path):
            return ctypes.CDLL(path)
    found = ctypes.util.find_library("ifcforge")
    if found:
        return ctypes.CDLL(found)
    raise OSError(
        "the ifcforge library was not found: set IFCFORGE_LIBRARY to the path of "
        + " or ".join(_library_names())
    )


_lib = _load()

_c = ctypes.c_char_p
_vp = ctypes.c_void_p
_u64 = ctypes.c_uint64
_i64 = ctypes.c_int64
_i32 = ctypes.c_int32
_size = ctypes.c_size_t
_PROGRESS = ctypes.CFUNCTYPE(None, _c, _u64, _u64, _c, _vp)
_READ = ctypes.CFUNCTYPE(_i64, _vp, _u64, ctypes.POINTER(ctypes.c_uint8), _size)
_SPILL_WRITE = ctypes.CFUNCTYPE(_i32, _vp, _u64, ctypes.POINTER(ctypes.c_uint8), _size)
_SPILL_READ = ctypes.CFUNCTYPE(_i32, _vp, _u64, ctypes.POINTER(ctypes.c_uint8), _size)
_WRITE = ctypes.CFUNCTYPE(_i32, _vp, ctypes.POINTER(ctypes.c_uint8), _size)


def _sig(name, res, *args):
    f = getattr(_lib, name)
    f.restype = res
    f.argtypes = list(args)
    return f


_sig("ifc_version", _c)
_sig("ifc_last_error_code", _i32)
_sig("ifc_last_error", _c)
_sig("ifc_string_free", None, _vp)
_sig("ifc_bytes_free", None, _vp, _size)
_sig("ifc_schema_registry_json", _vp)
_sig("ifc_detect_schema", _vp, _c, _size)
_sig("ifc_detect_schema_file", _vp, _c)
_sig("ifc_schemas_new", _vp, _c)
_sig("ifc_schemas_add_dir", _i32, _vp, _c)
_sig("ifc_schemas_add_text", _i32, _vp, _c, _c, _size)
_sig("ifc_schemas_free", None, _vp)
_sig("ifc_schemas_set_spill", _i32, _vp, _SPILL_WRITE, _SPILL_READ, _vp)
_sig("ifc_model_open_reader", _vp, _vp, _u64, _READ, _vp, _i32, _u64, _PROGRESS, _vp)
_sig("ifc_model_open", _vp, _vp, _c, _i32, _u64, _PROGRESS, _vp)
_sig("ifc_model_open_layers", _vp, _vp, ctypes.POINTER(_c), ctypes.c_uint32, _i32, _u64, _PROGRESS, _vp)
_sig("ifc_model_open_memory", _vp, _vp, _c, _size, _i32, _u64, _PROGRESS, _vp)
_sig("ifc_model_new", _vp, _vp, _c, _u64)
_sig(
    "ifc_model_migrate",
    _vp,
    _vp,
    _vp,
    _c,
    _i32,
    _u64,
    _i32,
    _PROGRESS,
    _vp,
    ctypes.POINTER(_vp),
    ctypes.POINTER(_vp),
)
_sig("ifc_migration_preview_json", _vp, _vp, _c, _c, _i32)
_sig(
    "ifc_model_federate",
    _vp,
    ctypes.POINTER(_vp),
    ctypes.c_uint32,
    _vp,
    _c,
    _u64,
    _PROGRESS,
    _vp,
    ctypes.POINTER(_vp),
)
_sig("ifc_model_free", None, _vp)
_sig("ifc_model_info_json", _vp, _vp)
_sig("ifc_model_set_header_json", _i32, _vp, _c)
_sig("ifc_model_count", _i64, _vp)
_sig("ifc_model_ids", _i64, _vp, ctypes.POINTER(_u64), _size)
_sig("ifc_model_instances_of", _i64, _vp, _c, _i32, ctypes.POINTER(_u64), _size)
_sig("ifc_model_contains", _i32, _vp, _u64)
_sig("ifc_model_entity_name", _vp, _vp, _u64)
_sig("ifc_model_is_kind_of", _i32, _vp, _u64, _c)
_sig("ifc_model_attributes_json", _vp, _vp, _c)
_sig("ifc_model_instance_json", _vp, _vp, _u64)
_sig("ifc_model_get_json", _vp, _vp, _u64, _c)
_sig("ifc_model_set_json", _i32, _vp, _u64, _c, _c)
_sig("ifc_model_unset", _i32, _vp, _u64, _c)
_sig("ifc_model_create_json", _u64, _vp, _c, _c)
_sig("ifc_model_delete", _i32, _vp, _u64)
_sig("ifc_model_used_in", _i64, _vp, _u64, _c, ctypes.POINTER(_u64), _size)
_sig("ifc_model_validate_json", _vp, _vp, _i32, ctypes.c_uint32, _PROGRESS, _vp)
_sig("ifc_model_write", _i32, _vp, _i32, ctypes.POINTER(_vp), ctypes.POINTER(_size))
_sig("ifc_model_save", _i32, _vp, _c, _PROGRESS, _vp)
_sig("ifc_model_write_to", _i32, _vp, _i32, _WRITE, _vp, _PROGRESS, _vp)
_sig("ifc_model_set_read_only", _i32, _vp, _i32)
_sig("ifc_model_begin", _i32, _vp)
_sig("ifc_model_commit", _i32, _vp)
_sig("ifc_model_rollback", _i32, _vp)
_sig("ifc_model_aggregate_len", _i64, _vp, _u64, _c)
_sig("ifc_model_aggregate_get_json", _vp, _vp, _u64, _c, _size)
_sig("ifc_model_aggregate_add_json", _i32, _vp, _u64, _c, _c)
_sig("ifc_model_aggregate_insert_json", _i32, _vp, _u64, _c, _size, _c)
_sig("ifc_model_aggregate_set_json", _i32, _vp, _u64, _c, _size, _c)
_sig("ifc_model_aggregate_remove", _i32, _vp, _u64, _c, _size)
_sig("ifc_model_validate_instance_json", _vp, _vp, _u64, ctypes.c_uint32)
_sig("ifc_model_schema_json", _vp, _vp)
_sig("ifc_model_entity_info_json", _vp, _vp, _c)
_sig("ifc_model_type_info_json", _vp, _vp, _c)
_sig(
    "ifc_model_geometry_write",
    _i32,
    _vp,
    _i32,
    _c,
    ctypes.POINTER(_vp),
    ctypes.POINTER(_size),
    _PROGRESS,
    _vp,
)
_sig("ifc_model_geometry_write_to", _i32, _vp, _i32, _c, _WRITE, _vp, _PROGRESS, _vp)
_sig("ifc_model_geometry_json", _vp, _vp, ctypes.POINTER(_u64), _size, _c)
_sig("ifc_model_location_json", _vp, _vp, _c)
_sig("ifc_model_author_json", _vp, _vp, _c, _c)
_sig("ifc_model_mesh_json", _vp, _vp, _u64, _c)
_sig("ifc_mesh_boolean_json", _vp, _c, _c, _c)
_sig("ifc_crs_json", _vp, _c, _c)
_sig("ifc_model_geometry_stream", _i32, _vp, _c, _WRITE, _vp, _PROGRESS, _vp)
_sig("ifc_model_texture", _i32, _vp, _u64, _c, ctypes.POINTER(_vp), ctypes.POINTER(_size))

_NO_PROGRESS = _PROGRESS()
_NO_SPILL_WRITE = _SPILL_WRITE()
_NO_SPILL_READ = _SPILL_READ()


def _raise():
    code = _lib.ifc_last_error_code()
    raise Error(code, _lib.ifc_last_error().decode("utf-8", "replace"))


def _check(status):
    if status != 0:
        _raise()


def _text(ptr):
    """A string returned by the library, freed."""
    if not ptr:
        _raise()
    try:
        return ctypes.string_at(ptr).decode("utf-8")
    finally:
        _lib.ifc_string_free(ptr)


def _json(ptr):
    return json.loads(_text(ptr))


def _options(options):
    """Geometry options as the JSON the library takes (None: defaults)."""
    return _b(json.dumps(options)) if options else None


def _b(s):
    return s.encode("utf-8")


def _ids(call):
    """Calls ``call(buffer, capacity)`` twice: for the size, then the ids."""
    n = call(None, 0)
    if n < 0:
        _raise()
    buf = (_u64 * max(n, 1))()
    m = call(buf, n)
    if m < 0:
        _raise()
    return list(buf[: min(n, m)])


def _progress(fn):
    if fn is None:
        return _NO_PROGRESS

    def call(stage, done, total, detail, _user):
        try:
            fn(stage.decode("utf-8", "replace"), done, total, detail.decode("utf-8", "replace"))
        except Exception:  # noqa: BLE001 - never raise into C
            pass

    return _PROGRESS(call)


def version():
    return _lib.ifc_version().decode()


def registry():
    """The registered IFC schemas: id, FILE_SCHEMA names, release, URL, sha256."""
    return _json(_lib.ifc_schema_registry_json())


def detect_schema(path_or_bytes):
    """The registry id of the schema a file declares (inside ifcZIP too)."""
    if isinstance(path_or_bytes, (bytes, bytearray)):
        data = bytes(path_or_bytes)
        return _text(_lib.ifc_detect_schema(data, len(data)))
    return _text(_lib.ifc_detect_schema_file(_b(os.fspath(path_or_bytes))))


def _camel_key(key):
    head, *rest = key.split("_")
    return head + "".join(w[:1].upper() + w[1:] for w in rest)


def _camel(value, keep_keys=False):
    """Keys in snake_case as the library's camelCase; the names of a
    ``properties`` mapping are kept as given."""
    if isinstance(value, dict):
        out = {}
        for k, v in value.items():
            key = k if keep_keys else _camel_key(k)
            out[key] = _camel(v, keep_keys=key == "properties" and not keep_keys)
        return out
    if isinstance(value, (list, tuple)):
        return [_camel(v) for v in value]
    return value


def _mesh(mesh):
    return {"positions": [float(v) for v in mesh["positions"]], "indices": [int(i) for i in mesh["indices"]]}


def mesh_boolean(a, b, op="difference"):
    """``a op b`` of two triangle meshes (dicts with ``positions`` [x, y, z,
    ...] and ``indices``, as ``Model.mesh`` gives them): ``op`` is
    "difference", "union" or "intersection". Returns the same form with
    ``closed``, ``volume`` and ``area``."""
    return _json(
        _lib.ifc_mesh_boolean_json(_b(json.dumps(_mesh(a))), _b(json.dumps(_mesh(b))), _b(op))
    )


def federate(
    models,
    spatial=None,
    elements=None,
    tolerance=None,
    names=None,
    memory_budget=0,
    progress=None,
):
    """Models of one project merged into a new model, the first being the
    base (docs/federation.md): ``(model, report)``. ``spatial``:
    "separate", "globalid" or "name"; ``elements``: "keep", "globalid",
    "position" or "shape"; ``tolerance`` in metres; ``names`` of the files, for the
    report. The models are unchanged."""
    models = list(models)
    if not models:
        raise ValueError("no model to federate")
    options = {
        k: v
        for k, v in (
            ("spatial", spatial),
            ("elements", elements),
            ("tolerance", tolerance),
            ("names", names),
        )
        if v is not None
    }
    handles = (_vp * len(models))(*[m._h for m in models])
    cb = _progress(progress)
    rj = _vp()
    h = _lib.ifc_model_federate(
        handles,
        len(models),
        models[0]._schemas._h,
        _b(json.dumps(options)),
        memory_budget,
        cb,
        None,
        ctypes.byref(rj),
    )
    if not h:
        _raise()
    return Model(h, models[0]._schemas), _json(rj.value)


def _crs(op, args):
    return _json(_lib.ifc_crs_json(_b(op), _b(json.dumps(_camel(args)))))


def crs_info(crs):
    """A coordinate reference system of the EPSG Dataset (``"EPSG:32632"``,
    ``32632`` or a name): kind, datum, ellipsoid, projection, unit, axes,
    area of use, transformation to WGS 84."""
    return _crs("info", {"crs": str(crs)})


def crs_find(latitude, longitude, all_units=False, limit=20):
    """The projected CRS usable at a place, the most local first, and the
    UTM zone."""
    return _crs("find", {"latitude": latitude, "longitude": longitude, "all_units": all_units, "limit": limit})


def crs_to_latlon(crs, easting, northing):
    """Map coordinates of a CRS to WGS 84 latitude and longitude."""
    return _crs("toLatLon", {"crs": str(crs), "easting": easting, "northing": northing})


def crs_to_map(crs, latitude, longitude):
    """WGS 84 latitude and longitude to map coordinates of a CRS, with the
    meridian convergence and the scale factor there."""
    return _crs("toMap", {"crs": str(crs), "latitude": latitude, "longitude": longitude})


def crs_map_conversion(crs, latitude, longitude, height=0.0, true_north=0.0, unit="m"):
    """The ``IfcProjectedCRS``, ``IfcMapConversion`` and ``IfcSite`` values
    that place a project origin at a place; ``true_north`` in degrees
    counter-clockwise from the project's Y axis, ``unit`` the project's
    length unit (m, mm, cm, ft, in or metres per unit)."""
    return _crs(
        "mapConversion",
        {"crs": str(crs), "latitude": latitude, "longitude": longitude, "height": height, "true_north": true_north, "unit": unit},
    )


class Author:
    """Authoring on a model (docs/authoring.md): each method creates
    instances and returns their ids as a dict. Lengths in metres. Keyword
    arguments may be in snake_case (``predefined_type``)."""

    def __init__(self, model):
        self._model = model
        self._ready = False

    def run(self, operation, args=None, /, **kwargs):
        """Runs any authoring operation (positional, so that an argument
        may be called ``op``)."""
        op = operation
        if not self._ready:
            self._ready = True
            seed = {"seed": os.urandom(16).hex(), "time": int(__import__("time").time())}
            _json(_lib.ifc_model_author_json(self._model._h, b"setup", _b(json.dumps(seed))))
        a = dict(args or {})
        a.update(kwargs)
        # An argument left as None is one not given.
        a = {k: v for k, v in a.items() if v is not None}
        return _json(_lib.ifc_model_author_json(self._model._h, _b(op), _b(json.dumps(_camel(a)))))

    def project(self, **kwargs):
        """Project, units, contexts, site, building and storeys: ``name``,
        ``unit`` (m, mm, cm, ft, in), ``site``, ``building``, ``storeys``
        [{``name``, ``elevation``}]."""
        return self.run("project", **kwargs)

    def spatial(self, **kwargs):
        """A spatial element (storey, space...) part of ``parent``."""
        return self.run("spatial", **kwargs)

    def extrusion(self, **kwargs):
        """An extruded solid: ``profile`` ({``rectangle``: [x, y]},
        {``circle``: r} or {``polygon``: [[x, y], ...], ``holes``}),
        ``depth``, ``position``, ``direction``. Returns {``item``}."""
        return self.run("extrusion", **kwargs)

    def mesh(self, **kwargs):
        """A triangle mesh (``positions``, ``indices``) as a shape item."""
        if "positions" in kwargs:
            kwargs["positions"] = [float(v) for v in kwargs["positions"]]
        if "indices" in kwargs:
            kwargs["indices"] = [int(i) for i in kwargs["indices"]]
        return self.run("mesh", **kwargs)

    def element(self, **kwargs):
        """A product (``entity``: IfcWall, IfcSlab...) with ``items``,
        ``placement`` and ``container``."""
        return self.run("element", **kwargs)

    def opening(self, **kwargs):
        """An opening in ``host`` with ``items``."""
        return self.run("opening", **kwargs)

    def fill(self, opening, element):
        """Fills an opening with a door or a window."""
        return self.run("fill", opening=opening, element=element)

    def color(self, **kwargs):
        """Colours shape ``items``: ``color`` [r, g, b] from 0 to 1,
        ``transparency``."""
        return self.run("color", **kwargs)

    def properties(self, objects, name, properties):
        """A property set: ``properties`` maps names to values."""
        return self.run("properties", objects=list(objects), name=name, properties=properties)

    def georeference(self, **kwargs):
        """Georeferences the project: ``crs``, ``latitude``, ``longitude``,
        ``height``, ``true_north``."""
        return self.run("georeference", **kwargs)


def _geometry_op(op, doc):
    def method(self, args=None, /, **kwargs):
        return self.run(op, args, **kwargs)

    method.__doc__ = doc
    return method


# Geometry from primitives (docs/authoring.md#geometry-from-primitives).
for _name, _op, _doc in [
    ("box", "box", "A block: ``size`` [x, y, z] from the origin, ``position``."),
    ("cylinder", "cylinder", "A cylinder: ``radius``, ``height``, base centred on the origin."),
    ("cone", "cone", "A cone: ``radius``, ``height``, base centred on the origin."),
    ("sphere", "sphere", "A sphere: ``radius``, centred on the origin."),
    ("pyramid", "pyramid", "A rectangular pyramid: ``size`` [x, y], ``height``."),
    ("revolution", "revolution", "A ``profile`` revolved about ``axis`` {location, direction} of its plane by ``angle`` degrees."),
    ("sweep", "sweep", "A ``profile`` swept along the curve ``path`` (IFC4 and later)."),
    ("pipe", "pipe", "A disk of ``radius`` (hollow with ``inner_radius``) swept along the curve ``path``."),
    ("polyline", "polyline", "A polyline through ``points`` ([x, y] or [x, y, z]), ``closed``."),
    ("circle", "circle", "A circle of ``radius`` at ``center``, an arc with ``start`` and ``end`` degrees."),
    ("nurbs_curve", "nurbsCurve", "A NURBS curve: ``degree``, ``points``, ``knots``, ``weights``."),
    ("composite_curve", "compositeCurve", "Curves joined end to start: ``segments``."),
    ("nurbs_surface", "nurbsSurface", "A NURBS surface: ``degree`` [u, v], rows of ``points``, ``knots_u``, ``knots_v``, ``weights``."),
    ("brep", "brep", "A faceted brep: ``faces`` [{outer, holes}], ``closed``."),
    ("advanced_brep", "advancedBrep", "A closed solid bounded by NURBS surfaces: ``faces``."),
    ("transform", "transform", "A moved copy of ``item``: ``scale``, ``rotate`` {axis, angle, center}, ``translate``."),
    ("boolean", "boolean", "``first`` ``op`` (difference, union, intersection) ``second``."),
    ("half_space", "halfSpace", "The half space on the side ``normal`` points to, from ``location``."),
    ("clip", "clip", "Cuts away what is on the ``normal``'s side of a plane through ``location``."),
    ("instance", "instance", "A mapped copy of ``items`` (or of ``map``), moved like ``transform``."),
    ("tessellate", "tessellate", "``item``'s mesh as a new item; a faceted brep with ``brep=True``."),
    ("measure", "measure", "``item``'s volume, area, bounds, centroid, closed, triangles."),
    ("item_mesh", "itemMesh", "``item``'s triangle mesh: positions, indices and the measures."),
]:
    setattr(Author, _name, _geometry_op(_op, _doc))


def ref(instance_id):
    return {"ref": int(instance_id)}


def enum(item):
    return {"enum": item}


def typed(type_name, value):
    return {"type": type_name, "value": value}


class Schemas:
    """The EXPRESS schemas available to models: ``<dir>/<id>.exp`` files
    (scripts/fetch-schemas.sh) or texts given with :meth:`add_text`."""

    def __init__(self, directory=None):
        self._h = None
        d = _b(os.fspath(directory)) if directory is not None else None
        self._h = _lib.ifc_schemas_new(d)
        if not self._h:
            _raise()

    def add_directory(self, directory):
        _check(_lib.ifc_schemas_add_dir(self._h, _b(os.fspath(directory))))

    def set_spill(self, device):
        """Where the models opened or created from now on spill beyond
        their memory budget: an object with ``write(offset, data)`` and
        ``read(offset, size) -> bytes``; ``None`` for temporary files (the
        default)."""
        # Every device given stays referenced while the library lives: the
        # models opened with it keep calling it.
        if not hasattr(self, "_spills"):
            self._spills = []
        if device is None:
            _check(_lib.ifc_schemas_set_spill(self._h, _NO_SPILL_WRITE, _NO_SPILL_READ, None))
            return

        def write(_user, offset, data, size):
            try:
                device.write(offset, ctypes.string_at(data, size))
                return 0
            except Exception:  # noqa: BLE001 - never raise into C
                return -1

        def read(_user, offset, buf, size):
            try:
                got = device.read(offset, size)
                if len(got) != size:
                    return -1
                ctypes.memmove(buf, got, size)
                return 0
            except Exception:  # noqa: BLE001
                return -1

        kept = (_SPILL_WRITE(write), _SPILL_READ(read), device)
        self._spills.append(kept)
        _check(_lib.ifc_schemas_set_spill(self._h, kept[0], kept[1], None))

    def add_text(self, schema_id, express):
        data = express.encode("utf-8") if isinstance(express, str) else bytes(express)
        _check(_lib.ifc_schemas_add_text(self._h, _b(schema_id), data, len(data)))

    def close(self):
        if self._h:
            _lib.ifc_schemas_free(self._h)
            self._h = None

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def __del__(self):
        self.close()


def migration_preview(schemas, source, target, tables=True):
    """What migrating a model of schema ``source`` to ``target`` changes,
    from the schemas alone: a list of changes (``kind``, ``loss``,
    ``entity``, ``attribute``, ``from``, ``to``, ``step``...)."""
    return _json(
        _lib.ifc_migration_preview_json(schemas._h, _b(source), _b(target), int(tables))
    )


class Model:
    """An IFC population: open one with :meth:`open`, :meth:`from_bytes` or
    start one with :meth:`new`. A model keeps its :class:`Schemas` alive
    and must be used by one thread at a time, like its schemas."""

    def __init__(self, handle, schemas):
        self._h = None  # set first: close() runs even if this raises
        if not handle:
            _raise()
        self._h = handle
        self._schemas = schemas

    @classmethod
    def open(cls, path, schemas, strict=False, memory_budget=0, progress=None):
        """Opens STEP, ifcXML or ifcZIP. ``memory_budget`` in bytes (0: no
        limit); ``progress(stage, done, total, detail)`` is called as it
        reads."""
        cb = _progress(progress)
        h = _lib.ifc_model_open(
            schemas._h, _b(os.fspath(path)), int(strict), memory_budget, cb, None
        )
        return cls(h, schemas)

    @classmethod
    def open_layers(cls, paths, schemas, strict=False, memory_budget=0, progress=None):
        """Opens IFC5 (IFCX) files as layers of one model (IFC4.3): the
        first the weakest, a later one adding to and overriding the earlier
        ones."""
        paths = [_b(os.fspath(p)) for p in paths]
        array = (_c * len(paths))(*paths)
        cb = _progress(progress)
        h = _lib.ifc_model_open_layers(
            schemas._h, array, len(paths), int(strict), memory_budget, cb, None
        )
        return cls(h, schemas)

    @classmethod
    def from_bytes(cls, data, schemas, strict=False, memory_budget=0, progress=None):
        data = bytes(data)
        cb = _progress(progress)
        h = _lib.ifc_model_open_memory(
            schemas._h, data, len(data), int(strict), memory_budget, cb, None
        )
        return cls(h, schemas)

    @classmethod
    def from_file(cls, fileobj, schemas, strict=False, memory_budget=0, progress=None):
        """Opens a seekable binary file object (an archive member, a
        network stream...), read a slice at a time while the model lives."""
        fileobj.seek(0, os.SEEK_END)
        size = fileobj.tell()

        def read(_user, offset, buf, n):
            try:
                fileobj.seek(offset)
                data = fileobj.read(n)
                ctypes.memmove(buf, data, len(data))
                return len(data)
            except Exception:  # noqa: BLE001 - never raise into C
                return -1

        reader = _READ(read)
        cb = _progress(progress)
        h = _lib.ifc_model_open_reader(
            schemas._h, size, reader, None, int(strict), memory_budget, cb, None
        )
        model = cls(h, schemas)
        model._reader = (reader, fileobj)
        return model

    @classmethod
    def new(cls, schemas, schema, memory_budget=0):
        """An empty model of ``schema`` (``"IFC4X3_ADD2"``, ``"IFC4"``...)."""
        return cls(_lib.ifc_model_new(schemas._h, _b(schema), memory_budget), schemas)

    def close(self):
        if self._h:
            _lib.ifc_model_free(self._h)
            self._h = None

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def __del__(self):
        self.close()

    def __len__(self):
        n = _lib.ifc_model_count(self._h)
        if n < 0:
            _raise()
        return n

    def __contains__(self, instance_id):
        r = _lib.ifc_model_contains(self._h, int(instance_id))
        if r < 0:
            _raise()
        return r == 1

    def __iter__(self):
        return iter(self.ids())

    @property
    def info(self):
        """Schema, format, number of instances, header and sections."""
        return _json(_lib.ifc_model_info_json(self._h))

    @property
    def schema(self):
        return self.info["schema"]

    def set_header(self, records):
        """Replaces the header: ``[{"name": "FILE_NAME", "params": [...]}, ...]``."""
        _check(_lib.ifc_model_set_header_json(self._h, _b(json.dumps(records))))

    def ids(self):
        return _ids(lambda buf, cap: _lib.ifc_model_ids(self._h, buf, cap))

    def instances_of(self, entity, subtypes=True):
        e = _b(entity)
        return _ids(
            lambda buf, cap: _lib.ifc_model_instances_of(self._h, e, int(subtypes), buf, cap)
        )

    def entity_name(self, instance_id):
        return _text(_lib.ifc_model_entity_name(self._h, int(instance_id)))

    def is_kind_of(self, instance_id, entity):
        r = _lib.ifc_model_is_kind_of(self._h, int(instance_id), _b(entity))
        if r < 0:
            _raise()
        return r == 1

    def attributes(self, entity):
        """The attributes of an entity: name, declaring entity, kind
        (explicit, derived, inverse), index, type, optional."""
        return _json(_lib.ifc_model_attributes_json(self._h, _b(entity)))

    def instance(self, instance_id):
        """``{"id", "type", "attributes": {name: value}}``."""
        return _json(_lib.ifc_model_instance_json(self._h, int(instance_id)))

    def get(self, instance_id, attribute):
        """Any attribute: explicit, derived or inverse (``ENTITY.name`` allowed)."""
        return _json(_lib.ifc_model_get_json(self._h, int(instance_id), _b(attribute)))

    def set(self, instance_id, attribute, value):
        """Sets an explicit attribute (``None`` unsets it), checked against
        the schema."""
        _check(
            _lib.ifc_model_set_json(
                self._h, int(instance_id), _b(attribute), _b(json.dumps(value))
            )
        )

    def unset(self, instance_id, attribute):
        _check(_lib.ifc_model_unset(self._h, int(instance_id), _b(attribute)))

    def create(self, entity, **attributes):
        """Creates an instance; returns its id."""
        return self.create_from(entity, attributes)

    def create_from(self, entity, attributes):
        i = _lib.ifc_model_create_json(self._h, _b(entity), _b(json.dumps(attributes)))
        if i == 0:
            _raise()
        return i

    def delete(self, instance_id):
        """Deletes an instance and removes the references to it."""
        _check(_lib.ifc_model_delete(self._h, int(instance_id)))

    def aggregate_len(self, instance_id, attribute):
        n = _lib.ifc_model_aggregate_len(self._h, int(instance_id), _b(attribute))
        if n < 0:
            _raise()
        return n

    def aggregate_get(self, instance_id, attribute, index):
        return _json(
            _lib.ifc_model_aggregate_get_json(self._h, int(instance_id), _b(attribute), index)
        )

    def aggregate_add(self, instance_id, attribute, value):
        """Appends an element, checked against the element type (size
        bounds are left to validation)."""
        _check(
            _lib.ifc_model_aggregate_add_json(
                self._h, int(instance_id), _b(attribute), _b(json.dumps(value))
            )
        )

    def aggregate_insert(self, instance_id, attribute, index, value):
        _check(
            _lib.ifc_model_aggregate_insert_json(
                self._h, int(instance_id), _b(attribute), index, _b(json.dumps(value))
            )
        )

    def aggregate_set(self, instance_id, attribute, index, value):
        _check(
            _lib.ifc_model_aggregate_set_json(
                self._h, int(instance_id), _b(attribute), index, _b(json.dumps(value))
            )
        )

    def aggregate_remove(self, instance_id, attribute, index):
        _check(_lib.ifc_model_aggregate_remove(self._h, int(instance_id), _b(attribute), index))

    @property
    def read_only(self):
        return self.info["read_only"]

    @read_only.setter
    def read_only(self, value):
        _check(_lib.ifc_model_set_read_only(self._h, int(bool(value))))

    def begin(self):
        """Starts a transaction, undone as a whole by :meth:`rollback`."""
        _check(_lib.ifc_model_begin(self._h))

    def commit(self):
        _check(_lib.ifc_model_commit(self._h))

    def rollback(self):
        _check(_lib.ifc_model_rollback(self._h))

    def transaction(self):
        """``with model.transaction():`` commits, or rolls back on an exception."""
        return _Transaction(self)

    def validate_instance(self, instance_id, max_items=1000):
        """One instance alone: schema, WHERE rules, inverse cardinalities..."""
        return _json(_lib.ifc_model_validate_instance_json(self._h, int(instance_id), max_items))

    def schema_info(self):
        """The schema: name, entities, types, global rules."""
        return _json(_lib.ifc_model_schema_json(self._h))

    def entity_info(self, entity):
        return _json(_lib.ifc_model_entity_info_json(self._h, _b(entity)))

    def type_info(self, name):
        return _json(_lib.ifc_model_type_info_json(self._h, _b(name)))

    def write_to(self, out, format=STEP, progress=None):
        """Streams the model to ``out``: a binary file object or a
        function taking each chunk. ``progress("writing", done, total,
        detail)`` counts the instances written."""
        sink = out if callable(out) else out.write
        failure = []

        def write(_user, data, n):
            try:
                sink(ctypes.string_at(data, n))
                return 0
            except Exception as e:  # noqa: BLE001 - never raise into C
                failure.append(e)
                return -1

        cb = _WRITE(write)
        status = _lib.ifc_model_write_to(self._h, format, cb, None, _progress(progress), None)
        if failure:
            raise failure[0]
        _check(status)

    def used_in(self, instance_id, role=""):
        """Instances referencing ``instance_id`` (through ``role``,
        ``"ENTITY.attribute"``, if given)."""
        r = _b(role)
        return _ids(
            lambda buf, cap: _lib.ifc_model_used_in(self._h, int(instance_id), r, buf, cap)
        )

    def migrate(self, target, tables=True, memory_budget=0, validate=False, progress=None):
        """The model migrated to another schema version (``"IFC2X3"``,
        ``"IFC4"``, ``"IFC4X3"`` or a registry id): ``(model, report)``,
        where ``report`` says what changed and what was lost (a dict; its
        HTML form is ``report["html"]``). This model is unchanged.
        ``validate`` also validates the result into the report."""
        cb = _progress(progress)
        rj, rh = _vp(), _vp()
        h = _lib.ifc_model_migrate(
            self._h,
            self._schemas._h,
            _b(target),
            int(tables),
            memory_budget,
            int(validate),
            cb,
            None,
            ctypes.byref(rj),
            ctypes.byref(rh),
        )
        if not h:
            _raise()
        model = Model(h, self._schemas)
        report = _json(rj.value)
        report["html"] = _text(rh.value)
        return model, report

    def validate(self, rules=True, max_items=1000, progress=None):
        """The validation report (instances against the schema and, when
        ``rules``, every rule of the schema)."""
        cb = _progress(progress)
        return _json(_lib.ifc_model_validate_json(self._h, int(rules), max_items, cb, None))

    def to_bytes(self, format=STEP):
        data = _vp()
        size = _size()
        _check(_lib.ifc_model_write(self._h, format, ctypes.byref(data), ctypes.byref(size)))
        try:
            return ctypes.string_at(data, size.value)
        finally:
            _lib.ifc_bytes_free(data, size)

    def save(self, path, progress=None):
        """Writes the model; the extension gives the format (.ifc, .ifcXML,
        .ifcZIP). ``progress`` counts the instances written."""
        _check(_lib.ifc_model_save(self._h, _b(os.fspath(path)), _progress(progress), None))

    # --- Geometry ---------------------------------------------------------

    def geometry(self, ids=None, **options):
        """The shapes of products (``ids``, or every product): a list of
        dicts with ``product``, ``placement`` (16 numbers by column, to the
        coordinates of the results), and ``pieces`` (``item``, ``color``
        [r, g, b, a] or None, ``texture`` (an ``IfcSurfaceTexture`` id, see
        ``texture``) or None, ``positions`` [x, y, z, ...] in product
        coordinates, metres, ``uv`` [s, t, ...] when textured, ``indices``
        [i, j, k, ...]) and ``errors``. Options: ``coordinates`` ("map" or
        "project"), ``tolerance`` (metres), ``angle`` (radians),
        ``openings``, ``spaces``, ``textureDir`` (the folder image textures
        are read from)."""
        ids = [] if ids is None else [int(i) for i in ids]
        buf = (_u64 * len(ids))(*ids) if ids else None
        return _json(
            _lib.ifc_model_geometry_json(self._h, buf, len(ids), _options(options))
        )

    def texture(self, texture, **options):
        """The image of a texture (an ``IfcSurfaceTexture`` id): PNG or JPEG
        bytes."""
        data = _vp()
        size = _size()
        _check(
            _lib.ifc_model_texture(
                self._h, int(texture), _options(options), ctypes.byref(data), ctypes.byref(size)
            )
        )
        try:
            return ctypes.string_at(data, size.value)
        finally:
            _lib.ifc_bytes_free(data, size)

    @property
    def author(self):
        """Authoring operations on this model (see ``Author``)."""
        if getattr(self, "_author", None) is None:
            self._author = Author(self)
        return self._author

    def mesh(self, product, **options):
        """The shape of a product as one triangle mesh: ``positions`` [x, y,
        z, ...] in metres in the coordinates the options ask for,
        ``indices``, ``closed``, ``volume``, ``area``."""
        return _json(_lib.ifc_model_mesh_json(self._h, int(product), _options(options)))

    def location(self, **options):
        """Units, georeferencing (map conversion, CRS, offsets, rotation,
        scale), site and the frame of the results."""
        return _json(_lib.ifc_model_location_json(self._h, _options(options)))

    def geometry_bytes(self, format=GEOMETRY_GLB, progress=None, **options):
        """Every product's geometry as GLB (``GEOMETRY_GLB``) or OBJ
        (``GEOMETRY_OBJ``) bytes. ``progress("geometry", done, total,
        detail)`` counts the products."""
        data = _vp()
        size = _size()
        _check(
            _lib.ifc_model_geometry_write(
                self._h,
                format,
                _options(options),
                ctypes.byref(data),
                ctypes.byref(size),
                _progress(progress),
                None,
            )
        )
        try:
            return ctypes.string_at(data, size.value)
        finally:
            _lib.ifc_bytes_free(data, size)

    def stream_geometry(self, on_shape, progress=None, **options):
        """Calls ``on_shape`` with each product's shape as it is meshed, one
        product at a time (see ``GeometryParser``): one engine serves the
        whole model and only one product is held at a time."""
        parser = GeometryParser(on_shape)
        failure = []

        def write(_user, data, n):
            try:
                parser.push(ctypes.string_at(data, n))
                return 0
            except Exception as e:  # noqa: BLE001 - never raise into C
                failure.append(e)
                return -1

        cb = _WRITE(write)
        status = _lib.ifc_model_geometry_stream(
            self._h, _options(options), cb, None, _progress(progress), None
        )
        if failure:
            raise failure[0]
        _check(status)
        parser.end()

    def write_geometry_to(self, out, format=GEOMETRY_GLB, progress=None, **options):
        """Streams the geometry to ``out``: a binary file object or a
        function taking each chunk."""
        sink = out if callable(out) else out.write
        failure = []

        def write(_user, data, n):
            try:
                sink(ctypes.string_at(data, n))
                return 0
            except Exception as e:  # noqa: BLE001 - never raise into C
                failure.append(e)
                return -1

        cb = _WRITE(write)
        status = _lib.ifc_model_geometry_write_to(
            self._h, format, _options(options), cb, None, _progress(progress), None
        )
        if failure:
            raise failure[0]
        _check(status)


class GeometryParser:
    """A parser of the binary geometry stream (ifcforge.h,
    ifc_model_geometry_stream): ``push(chunk)`` takes the bytes as they come
    and calls ``on_shape`` with each complete product, a dict with
    ``product``, ``placement`` (16 floats by column), ``pieces`` (``item``,
    ``color`` or None, ``texture`` or None, ``repeat`` (s, t) when
    textured, ``positions`` as ``array('f')`` in product coordinates,
    ``uv`` as ``array('f')`` (s, t, t up) or None, ``indices`` as
    ``array('I')``), ``lines`` (``item``, ``color``, ``points`` as
    ``array('f')``), ``texts`` (``item``, ``color``, ``text``,
    ``placement``, ``size``, ``extent``, ``path``, ``alignment``,
    ``font``), ``lights`` (``item``, ``kind``, ``name``, ``color``,
    ``intensity``, ``position``, ``direction``...) and ``errors``."""

    def __init__(self, on_shape):
        self._on_shape = on_shape
        self._buf = bytearray()
        self._header = False
        self._need = 16

    def _measure(self, b, at):
        """The length of the record at ``at``, or None if incomplete."""
        end = len(b)
        p = at + 136
        if p + 4 > end:
            return None
        pieces = struct.unpack_from("<I", b, p)[0]
        p += 4
        for _ in range(pieces):
            if p + 44 > end:
                return None
            flags, v, t = struct.unpack_from("<III", b, p + 32)
            p += 44 + v * 12 + (v * 8 if flags & 1 else 0) + t * 12

        def strings(p, k):
            for _ in range(k):
                if p + 4 > end:
                    return None
                n = struct.unpack_from("<I", b, p)[0]
                p += 4 + ((n + 3) & ~3)
            return p

        # Lines, texts (104 bytes and 3 strings), lights (92 bytes and a
        # name), errors (an instance and a message).
        if p + 4 > end:
            return None
        lines = struct.unpack_from("<I", b, p)[0]
        p += 4
        for _ in range(lines):
            if p + 28 > end:
                return None
            p += 28 + struct.unpack_from("<I", b, p + 24)[0] * 12
        for fixed, k in ((104, 3), (92, 1), (8, 1)):
            if p + 4 > end:
                return None
            count = struct.unpack_from("<I", b, p)[0]
            p += 4
            for _ in range(count):
                p = strings(p + fixed, k)
                if p is None:
                    return None
        if p > end:
            return None
        return p - at

    @staticmethod
    def _string(b, p):
        n = struct.unpack_from("<I", b, p)[0]
        return bytes(b[p + 4 : p + 4 + n]).decode("utf-8", "replace"), p + 4 + ((n + 3) & ~3)

    def _parse(self, b, at):
        product = struct.unpack_from("<Q", b, at)[0]
        placement = list(struct.unpack_from("<16d", b, at + 8))
        p = at + 136
        pieces = []
        count = struct.unpack_from("<I", b, p)[0]
        p += 4
        for _ in range(count):
            item = struct.unpack_from("<Q", b, p)[0]
            color = list(struct.unpack_from("<4f", b, p + 8))
            texture, flags, v, t = struct.unpack_from("<QIII", b, p + 24)
            p += 44
            positions = array.array("f")
            positions.frombytes(bytes(b[p : p + v * 12]))
            p += v * 12
            uv = None
            if flags & 1:
                uv = array.array("f")
                uv.frombytes(bytes(b[p : p + v * 8]))
                p += v * 8
            indices = array.array("I")
            indices.frombytes(bytes(b[p : p + t * 12]))
            p += t * 12
            if sys.byteorder == "big":
                positions.byteswap()
                indices.byteswap()
                if uv is not None:
                    uv.byteswap()
            piece = {
                "item": item,
                "color": None if color[3] < 0 else color,
                "texture": texture if flags & 1 else None,
                "positions": positions,
                "uv": uv,
                "indices": indices,
            }
            if flags & 1:
                piece["repeat"] = (bool(flags & 2), bool(flags & 4))
            pieces.append(piece)

        def opt(v):
            return None if v < 0 else v

        lines = []
        count = struct.unpack_from("<I", b, p)[0]
        p += 4
        for _ in range(count):
            item = struct.unpack_from("<Q", b, p)[0]
            color = list(struct.unpack_from("<4f", b, p + 8))
            n = struct.unpack_from("<I", b, p + 24)[0]
            points = array.array("f")
            points.frombytes(bytes(b[p + 28 : p + 28 + n * 12]))
            if sys.byteorder == "big":
                points.byteswap()
            lines.append({"item": item, "color": None if color[3] < 0 else color, "points": points})
            p += 28 + n * 12
        texts = []
        count = struct.unpack_from("<I", b, p)[0]
        p += 4
        for _ in range(count):
            item = struct.unpack_from("<Q", b, p)[0]
            color = list(struct.unpack_from("<4f", b, p + 8))
            placement_t = list(struct.unpack_from("<16f", b, p + 24))
            size, w, h = struct.unpack_from("<3f", b, p + 88)
            path = struct.unpack_from("<I", b, p + 100)[0]
            literal, p = self._string(b, p + 104)
            alignment, p = self._string(b, p)
            font, p = self._string(b, p)
            texts.append(
                {
                    "item": item,
                    "color": None if color[3] < 0 else color,
                    "text": literal,
                    "placement": placement_t,
                    "size": opt(size),
                    "extent": None if w < 0 else (w, h),
                    "path": ("left", "right", "up", "down")[path] if path < 4 else "right",
                    "alignment": alignment or None,
                    "font": font or None,
                }
            )
        lights = []
        count = struct.unpack_from("<I", b, p)[0]
        p += 4
        kinds = ("ambient", "directional", "positional", "spot", "goniometric")
        for _ in range(count):
            item, kind = struct.unpack_from("<QI", b, p)
            v = struct.unpack_from("<20f", b, p + 12)
            name, p = self._string(b, p + 92)
            lights.append(
                {
                    "item": item,
                    "kind": kinds[kind] if kind < len(kinds) else "ambient",
                    "name": name,
                    "color": list(v[0:3]),
                    "intensity": opt(v[3]),
                    "ambientIntensity": opt(v[4]),
                    "position": list(v[5:8]),
                    "direction": list(v[8:11]),
                    "radius": opt(v[11]),
                    "attenuation": list(v[12:15]),
                    "spreadAngle": opt(v[15]),
                    "beamWidthAngle": opt(v[16]),
                    "concentrationExponent": opt(v[17]),
                    "luminousFlux": opt(v[18]),
                    "colourTemperature": opt(v[19]),
                }
            )
        errors = []
        count = struct.unpack_from("<I", b, p)[0]
        p += 4
        for _ in range(count):
            instance = struct.unpack_from("<Q", b, p)[0]
            message, p = self._string(b, p + 8)
            errors.append({"instance": None if instance == 2**64 - 1 else instance, "message": message})
        return {
            "product": product,
            "placement": placement,
            "pieces": pieces,
            "lines": lines,
            "texts": texts,
            "lights": lights,
            "errors": errors,
        }

    def push(self, chunk):
        self._buf += chunk
        if len(self._buf) < self._need:
            return
        b = self._buf
        at = 0
        if not self._header:
            if bytes(b[:8]) != b"IFCGEOM\0" or struct.unpack_from("<I", b, 8)[0] != 3:
                raise ValueError("not an ifcforge geometry stream of version 3")
            self._header = True
            at = 16
        while True:
            n = self._measure(b, at)
            if n is None or at + n > len(b):
                # Bytes the next record needs before it is tried again.
                self._need = len(b) - at + 1 if n is None else n
                break
            self._on_shape(self._parse(b, at))
            at += n
        del self._buf[:at]

    def end(self):
        """Checks that the stream ended at a record boundary."""
        if not self._header or self._buf:
            raise ValueError("the geometry stream ended in the middle of a record")


class _Transaction:
    def __init__(self, model):
        self._model = model

    def __enter__(self):
        self._model.begin()
        return self._model

    def __exit__(self, kind, *exc):
        if kind is None:
            self._model.commit()
        else:
            self._model.rollback()
