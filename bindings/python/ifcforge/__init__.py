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

import ctypes
import ctypes.util
import json
import os
import sys

__all__ = [
    "Error",
    "Model",
    "Schemas",
    "STEP",
    "IFCXML",
    "IFCZIP",
    "IFCZIP_XML",
    "detect_schema",
    "enum",
    "ref",
    "registry",
    "typed",
    "version",
]

STEP, IFCXML, IFCZIP, IFCZIP_XML = 0, 1, 2, 3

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
