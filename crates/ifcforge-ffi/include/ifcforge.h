/* SPDX-License-Identifier: AGPL-3.0-only
 * Copyright (C) 2026 Dino Pierro and ifcforge contributors
 *
 * ifcforge C API: open, navigate, edit, validate and write IFC models
 * (STEP ISO 10303-21, ifcXML ISO 10303-28, ifcZIP), with an SDAI-style
 * access to instances and attributes (ISO 10303-22).
 *
 * Conventions
 * - Strings are UTF-8 and NUL-terminated. Strings the library returns
 *   (char *) are freed with ifc_string_free; bytes with ifc_bytes_free.
 * - Functions returning int32_t give 0 on success, else an IFC_ERR_* code;
 *   pointer results are NULL on error; counts are -1 on error; created ids
 *   are 0 on error. ifc_last_error() then tells what went wrong.
 * - Handles are checked: a pointer that is not a live handle of the right
 *   kind is refused with IFC_ERR_ARGUMENT, and freeing twice is harmless.
 * - Threads: a schema library and the models opened with it must be used
 *   by one thread at a time (different libraries may run in parallel).
 *   ifc_last_error is per thread.
 * - Values are exchanged as JSON:
 *     $ -> null          integer -> 3        real -> 3.0
 *     'text' -> "text"   .ITEM. -> {"enum":"ITEM"}   #12 -> {"ref":12}
 *     IFCLABEL('a') -> {"type":"IFCLABEL","value":"a"}   (...) -> [...]
 *     * -> {"derived":true}    binary -> {"binary":"1F","bits":5}
 *   When setting, the declared type fills in the rest: a number for an
 *   integer or real, true/false for BOOLEAN or LOGICAL, a string for an
 *   enumeration item. Only SELECT values need {"type":...,"value":...}.
 * - Lists of instance ids are written to caller buffers: functions take
 *   (uint64_t *out, size_t cap), write up to cap ids and return how many
 *   there are (call with cap 0 to learn the size).
 */
#ifndef IFCFORGE_H
#define IFCFORGE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct IfcSchemas IfcSchemas;
typedef struct IfcModel IfcModel;

/* Error codes. */
#define IFC_OK 0
#define IFC_ERR_IO 1        /* reading or writing bytes */
#define IFC_ERR_READ 2      /* the file cannot be read */
#define IFC_ERR_SCHEMA 3    /* the schema is unknown or unavailable */
#define IFC_ERR_NOT_FOUND 4 /* no such instance */
#define IFC_ERR_DECODE 5    /* an instance cannot be decoded */
#define IFC_ERR_VALUE 6     /* a value does not fit, or not allowed */
#define IFC_ERR_EVAL 7      /* evaluating a derived or inverse attribute */
#define IFC_ERR_ARGUMENT 8  /* a wrong argument (NULL, bad handle, JSON) */
#define IFC_ERR_PANIC 9     /* an internal error: please report it */

/* Output formats of ifc_model_write. */
#define IFC_FORMAT_STEP 0
#define IFC_FORMAT_IFCXML 1
#define IFC_FORMAT_IFCZIP 2     /* ifcZIP holding STEP */
#define IFC_FORMAT_IFCZIP_XML 3 /* ifcZIP holding ifcXML */
#define IFC_FORMAT_IFCX 4       /* IFC5 (IFCX, alpha); migrate to IFC4.3 first */

/* Progress: stage ("reading", "checking instances", ...), work done, total
 * (0 when unknown), a detail, and the user data given. */
typedef void (*IfcProgress)(const char *stage, uint64_t done, uint64_t total,
                            const char *detail, void *user);

/* Host callbacks, called with the user data given with them.
 * IfcRead: reads up to len bytes at offset of the host's file into buf;
 *   returns the bytes read (0 at the end) or -1.
 * IfcSpillWrite / IfcSpillRead: write or read exactly len bytes at offset
 *   of the host's spill device (a file, an OPFS file...); 0 on success.
 * IfcWrite: takes the next len bytes of output; 0 on success.
 * In WebAssembly, passing NULL for these and a non-NULL user value calls
 * the module's imports ifcforge.read, ifcforge.spill_write,
 * ifcforge.spill_read and ifcforge.write with that value instead. */
typedef int64_t (*IfcRead)(void *user, uint64_t offset, uint8_t *buf,
                           size_t len);
typedef int32_t (*IfcSpillWrite)(void *user, uint64_t offset,
                                 const uint8_t *data, size_t len);
typedef int32_t (*IfcSpillRead)(void *user, uint64_t offset, uint8_t *buf,
                                size_t len);
typedef int32_t (*IfcWrite)(void *user, const uint8_t *data, size_t len);

/* Library. */
const char *ifc_version(void);
int32_t ifc_last_error_code(void);
const char *ifc_last_error(void); /* valid until the next call on this thread */
void ifc_string_free(char *s);
void ifc_bytes_free(uint8_t *data, size_t len);
uint8_t *ifc_alloc(size_t len); /* for WebAssembly hosts */
void ifc_dealloc(uint8_t *data, size_t len);
char *ifc_schema_registry_json(void); /* the known IFC schemas */
/* The registry id of the schema a file declares ("IFC4_ADD2_TC1"...),
 * looking inside ifcZIP: for hosts giving schema texts themselves. */
char *ifc_detect_schema(const uint8_t *data, size_t len);
char *ifc_detect_schema_file(const char *path);
/* The same for a host file, len bytes long, read a slice at a time through
 * read (see ifc_model_open_reader): an ifcZIP of any size, whose directory
 * is at the end. */
char *ifc_detect_schema_reader(uint64_t len, IfcRead read, void *read_user);

/* Schemas: the EXPRESS texts of the registered IFC releases, read from
 * <dir>/<id>.exp (scripts/fetch-schemas.sh, `ifcforge check`) or given. */
IfcSchemas *ifc_schemas_new(const char *dir /* may be NULL */);
int32_t ifc_schemas_add_dir(IfcSchemas *s, const char *dir);
int32_t ifc_schemas_add_text(IfcSchemas *s, const char *id,
                             const uint8_t *express, size_t len);
void ifc_schemas_free(IfcSchemas *s);
/* Where the models opened or created with s from now on spill beyond their
 * memory budget: the host's device (one device holds the stores of every
 * model). All NULL: temporary files (the default). The callbacks and user
 * must stay valid while s or any of those models lives. */
int32_t ifc_schemas_set_spill(IfcSchemas *s, IfcSpillWrite write,
                              IfcSpillRead read, void *user);

/* Models. memory_budget: bytes for the structures that grow with the file
 * and with the edits (0: no limit), the rest spilled (ifc_schemas_set_spill;
 * temporary files by default). */
IfcModel *ifc_model_open(IfcSchemas *s, const char *path, int32_t strict,
                         uint64_t memory_budget, IfcProgress progress,
                         void *user);
IfcModel *ifc_model_open_memory(IfcSchemas *s, const uint8_t *data, size_t len,
                                int32_t strict, uint64_t memory_budget,
                                IfcProgress progress, void *user);
/* Opens a file placed in a buffer from ifc_alloc(len), which the model then
 * owns (no copy): do not free it, whatever the result. */
IfcModel *ifc_model_open_buffer(IfcSchemas *s, uint8_t *data, size_t len,
                                int32_t strict, uint64_t memory_budget,
                                IfcProgress progress, void *user);
/* Opens a file of the host, len bytes long, read a slice at a time through
 * read while the model lives (files of any size, nothing copied). Small
 * reads are served from blocks of 64 KiB kept in memory (a quarter of the
 * memory budget, 1 to 32 MiB), so read is called a few thousand times
 * rather than once per instance. */
IfcModel *ifc_model_open_reader(IfcSchemas *s, uint64_t len, IfcRead read,
                                void *read_user, int32_t strict,
                                uint64_t memory_budget, IfcProgress progress,
                                void *user);
/* IFC5 (IFCX) files as layers of one model (IFC4.3): count of them, the
 * first the weakest, a later one adding to and overriding the earlier ones.
 * The reader form reads file i (lens[i] bytes) through read with
 * read_users[i] while the model is built, not after. */
IfcModel *ifc_model_open_layers(IfcSchemas *s, const char *const *paths,
                                uint32_t count, int32_t strict,
                                uint64_t memory_budget, IfcProgress progress,
                                void *user);
IfcModel *ifc_model_open_layers_reader(IfcSchemas *s, uint32_t count,
                                       const uint64_t *lens, IfcRead read,
                                       void *const *read_users, int32_t strict,
                                       uint64_t memory_budget,
                                       IfcProgress progress, void *user);
IfcModel *ifc_model_new(IfcSchemas *s, const char *schema /* id or FILE_SCHEMA */,
                        uint64_t memory_budget);
void ifc_model_free(IfcModel *m);

/* {"schema","format","instances","header":[{"name","params"}],"sections",
 *  "read_only","in_transaction",...} */
char *ifc_model_info_json(const IfcModel *m);
int32_t ifc_model_set_header_json(IfcModel *m, const char *records_json);
int64_t ifc_model_count(const IfcModel *m);
int64_t ifc_model_ids(const IfcModel *m, uint64_t *out, size_t cap);
int64_t ifc_model_instances_of(const IfcModel *m, const char *entity,
                               int32_t subtypes, uint64_t *out, size_t cap);
int32_t ifc_model_contains(const IfcModel *m, uint64_t id); /* 1, 0, -1 */
char *ifc_model_entity_name(const IfcModel *m, uint64_t id);
int32_t ifc_model_is_kind_of(const IfcModel *m, uint64_t id,
                             const char *entity); /* 1, 0, -1 */
/* [{"name","entity","kind":"explicit|derived|inverse","index","type","optional"}] */
char *ifc_model_attributes_json(const IfcModel *m, const char *entity);
/* {"id","type","attributes":{name: value}} */
char *ifc_model_instance_json(const IfcModel *m, uint64_t id);

/* Attributes by name (or ENTITY.name): explicit, derived or inverse. */
char *ifc_model_get_json(const IfcModel *m, uint64_t id, const char *attribute);
int32_t ifc_model_set_json(IfcModel *m, uint64_t id, const char *attribute,
                           const char *value_json);
int32_t ifc_model_unset(IfcModel *m, uint64_t id, const char *attribute);
int32_t ifc_model_get_string(const IfcModel *m, uint64_t id,
                             const char *attribute, char **out);
int32_t ifc_model_get_integer(const IfcModel *m, uint64_t id,
                              const char *attribute, int64_t *out);
int32_t ifc_model_get_real(const IfcModel *m, uint64_t id,
                           const char *attribute, double *out);
int32_t ifc_model_get_ref(const IfcModel *m, uint64_t id,
                          const char *attribute, uint64_t *out);
int32_t ifc_model_set_string(IfcModel *m, uint64_t id, const char *attribute,
                             const char *value);
int32_t ifc_model_set_integer(IfcModel *m, uint64_t id, const char *attribute,
                              int64_t value);
int32_t ifc_model_set_real(IfcModel *m, uint64_t id, const char *attribute,
                           double value);
int32_t ifc_model_set_ref(IfcModel *m, uint64_t id, const char *attribute,
                          uint64_t value);

/* Aggregate attributes element by element (index from 0). Elements are
 * checked against the element type; size bounds are left to validation,
 * so an aggregate can be built one element at a time. */
int64_t ifc_model_aggregate_len(const IfcModel *m, uint64_t id,
                                const char *attribute); /* 0 when unset */
char *ifc_model_aggregate_get_json(const IfcModel *m, uint64_t id,
                                   const char *attribute, size_t index);
int32_t ifc_model_aggregate_add_json(IfcModel *m, uint64_t id,
                                     const char *attribute,
                                     const char *value_json);
int32_t ifc_model_aggregate_insert_json(IfcModel *m, uint64_t id,
                                        const char *attribute, size_t index,
                                        const char *value_json);
int32_t ifc_model_aggregate_set_json(IfcModel *m, uint64_t id,
                                     const char *attribute, size_t index,
                                     const char *value_json);
int32_t ifc_model_aggregate_remove(IfcModel *m, uint64_t id,
                                   const char *attribute, size_t index);

/* Instances. attributes_json: {"Name": value, ...} (may be NULL). */
uint64_t ifc_model_create_json(IfcModel *m, const char *entity,
                               const char *attributes_json);
/* Deletes an instance and removes the references to it (SDAI): attributes
 * become $, aggregates lose the elements, anchors naming it go. */
int32_t ifc_model_delete(IfcModel *m, uint64_t id);
/* Instances referencing id; role "" for all, else "ENTITY.attribute". */
int64_t ifc_model_used_in(const IfcModel *m, uint64_t id, const char *role,
                          uint64_t *out, size_t cap);

/* {"valid","instances":{...,"diagnostics":[...]},"rules":{...}|null} */
char *ifc_model_validate_json(const IfcModel *m, int32_t rules,
                              uint32_t max_items, IfcProgress progress,
                              void *user);
/* One instance alone: against the schema, and its WHERE rules, inverse
 * cardinalities, unique elements, bounds and derived values (UNIQUE and
 * global rules need ifc_model_validate_json). Same JSON. */
char *ifc_model_validate_instance_json(const IfcModel *m, uint64_t id,
                                       uint32_t max_items);

/* Migration to another schema version: target is a registry id, a
 * FILE_SCHEMA name, or IFC2X3 / IFC4 / IFC4X3. Every instance is converted
 * using the two schemas and, when tables is 1, the built-in tables between
 * IFC generations. Returns a new model (m is unchanged) and the report of
 * every change, saying what was lost: *report_json and *report_html (each
 * may be NULL, freed with ifc_string_free). validate: 1 also validates the
 * result, rules included, into the report. */
IfcModel *ifc_model_migrate(const IfcModel *m, IfcSchemas *s,
                            const char *target, int32_t tables,
                            uint64_t memory_budget, int32_t validate,
                            IfcProgress progress, void *user,
                            char **report_json, char **report_html);
/* Models of one project federated into a new model. models: count model
 * handles, the first being the base (its project, units and contexts are
 * kept; the others are migrated to its schema and converted to its units).
 * options: JSON or NULL, {"spatial": "separate"|"globalid"|"name",
 * "elements": "keep"|"globalid"|"position"|"shape", "tolerance": metres,
 * "names": [file names]}. What is the same in several models is written
 * once with the data of each. The report (JSON) goes to *report_json (may
 * be NULL, freed with ifc_string_free). */
IfcModel *ifc_model_federate(const IfcModel *const *models, uint32_t count,
                             IfcSchemas *s, const char *options,
                             uint64_t memory_budget, IfcProgress progress,
                             void *user, char **report_json);
/* What migrating a model of schema from to to changes, without a model:
 * [{"kind","loss","entity","attribute","from","to","step",...}, ...]. */
char *ifc_migration_preview_json(IfcSchemas *s, const char *from,
                                 const char *to, int32_t tables);

/* Access and transactions (SDAI). A read-only model refuses every change.
 * Without a transaction each change is final; changes between begin and
 * commit are undone together by rollback. */
int32_t ifc_model_set_read_only(IfcModel *m, int32_t read_only);
int32_t ifc_model_begin(IfcModel *m);
int32_t ifc_model_commit(IfcModel *m);
int32_t ifc_model_rollback(IfcModel *m);

/* The schema as data (SDAI dictionary).
 * schema: {"name","entities":[...],"types":[...],"global_rules":[{"name",
 *   "entities","where_rules"}]}
 * entity: {"name","abstract","supertypes","subtypes","attributes":[as
 *   ifc_model_attributes_json],"where_rules","unique_rules":[{"label",
 *   "attributes"}]}
 * type: {"name","kind":"defined|enumeration|select","underlying"|"items"|
 *   "members","where_rules"} */
char *ifc_model_schema_json(const IfcModel *m);
char *ifc_model_entity_info_json(const IfcModel *m, const char *entity);
char *ifc_model_type_info_json(const IfcModel *m, const char *name);

/* Writing: to memory (free with ifc_bytes_free), or to a file whose
 * extension gives the format (.ifc .ifcXML .ifcZIP .ifcx). Opening IFCX
 * (IFC5) gives an IFC4.3 model. */
int32_t ifc_model_write(const IfcModel *m, int32_t format, uint8_t **data,
                        size_t *len);
int32_t ifc_model_save(const IfcModel *m, const char *path,
                       IfcProgress progress, void *progress_user);
/* Streams the model in format to write, a piece at a time (any size,
 * nothing held in memory). progress (stage "writing") may be NULL. */
int32_t ifc_model_write_to(const IfcModel *m, int32_t format, IfcWrite write,
                           void *user, IfcProgress progress,
                           void *progress_user);

/* Geometry: every product's body as triangles, openings cut, placed in
 * map coordinates when the file is georeferenced (else project ones).
 * options is JSON or NULL: {"coordinates": "map"|"project", "tolerance":
 * metres (default 0.001), "angle": radians (0.2), "openings": true,
 * "spaces": false, "drawings": true (annotations, grids, the curves,
 * texts and fill areas of bodies, light sources), "textureDir": the folder
 * image textures are read from (default: none)}. Progress stage:
 * "geometry" (products). */
#define IFC_GEOMETRY_GLB 0 /* glTF 2.0 binary, a node per product, y up */
#define IFC_GEOMETRY_OBJ 1 /* Wavefront OBJ, z up, double precision */
int32_t ifc_model_geometry_write(const IfcModel *m, int32_t format,
                                 const char *options, uint8_t **data,
                                 size_t *len, IfcProgress progress,
                                 void *progress_user);
int32_t ifc_model_geometry_write_to(const IfcModel *m, int32_t format,
                                    const char *options, IfcWrite write,
                                    void *user, IfcProgress progress,
                                    void *progress_user);
/* Streams every product's shape to write, in binary (little-endian): a
 * 16-byte header ("IFCGEOM\0", the format version 3 as uint32, 4 zero
 * bytes), then a record per product, every record a multiple of 4 bytes:
 *   uint64 product, double[16] placement by column (product to output
 *   coordinates), uint32 pieces; per piece: uint64 item, float[4] colour
 *   (all -1: none), uint64 texture (an IfcSurfaceTexture, UINT64_MAX:
 *   none), uint32 flags (bit 0: texture coordinates follow the vertices,
 *   bit 1: the image repeats along s, bit 2: along t), uint32 vertices,
 *   uint32 triangles, float[3] per vertex (product coordinates, metres),
 *   float[2] per vertex when bit 0 is set (s, t; t up), uint32[3] per
 *   triangle;
 *   uint32 lines; per line: uint64 item, float[4] colour (all -1: none),
 *   uint32 points, float[3] per point (product coordinates);
 *   uint32 texts; per text: uint64 item, float[4] colour, float[16]
 *   placement by column (product coordinates, orthonormal, x along the
 *   baseline, y up the characters), float size, float[2] extent (-1:
 *   none), uint32 path (0 left, 1 right, 2 up, 3 down), then the literal,
 *   the box alignment and the font family as strings;
 *   uint32 lights; per light: uint64 item, uint32 kind (0 ambient,
 *   1 directional, 2 positional, 3 spot, 4 goniometric), float[3] colour,
 *   float intensity, float ambient intensity, float[3] position, float[3]
 *   direction, float radius, float[3] attenuation, float spread angle,
 *   float beam width angle, float concentration exponent, float luminous
 *   flux, float colour temperature (-1: none), then the name as a string;
 *   uint32 errors; per error: uint64 instance (UINT64_MAX: none), then
 *   the message as a string.
 * A string is a uint32 byte length, the UTF-8 bytes and zero bytes to a
 * multiple of 4.
 * A product is meshed, written and forgotten before the next one. */
int32_t ifc_model_geometry_stream(const IfcModel *m, const char *options,
                                  IfcWrite write, void *user,
                                  IfcProgress progress, void *progress_user);
/* [{"product", "placement": 16 numbers by column, "pieces": [{"item",
 * "color": [r,g,b,a] or null, "texture": id or null, "positions":
 * [x,y,z,...] in product coordinates (metres), "uv": [s,t,...] (when
 * textured), "indices": [i,j,k,...]}], "lines": [{"item", "color",
 * "points": [x,y,z,...]}], "texts": [{"item", "color", "text",
 * "placement", "path", "extent", "alignment", "font", "size"}], "lights":
 * [{"item", "kind", "name", "color", "intensity", "position",
 * "direction", ...}], "errors": [...]}] for
 * ids[0..count], or every product when count is 0. */
char *ifc_model_geometry_json(const IfcModel *m, const uint64_t *ids,
                              size_t count, const char *options);
/* The image of a texture (an IfcSurfaceTexture), PNG or JPEG, in *data and
 * *len (free with ifc_bytes_free): a blob, pixels (written as PNG) or an
 * image file under options' "textureDir". IFC_ERR_NOT_FOUND when none can
 * be read. */
int32_t ifc_model_texture(const IfcModel *m, uint64_t texture,
                          const char *options, uint8_t **data, size_t *len);
/* {"units", "coordinates", "frame", "world", "georeference": {"method",
 * "crs", "eastings", "northings", "orthogonalHeight", "rotation", "scale",
 * "factors", "toMap", "notes"} or null, "site", "trueNorth"}. */
char *ifc_model_location_json(const IfcModel *m, const char *options);

/* Authoring (docs/authoring.md). Runs operation op with its arguments as
 * a JSON object (NULL for none); returns the ids it created as JSON, NULL
 * on failure. Lengths in metres. Operations: "setup", "project",
 * "spatial", "element", "opening", "fill", "color", "properties",
 * "georeference"; geometry: "extrusion", "revolution", "sweep", "pipe",
 * "box", "cylinder", "cone", "sphere", "pyramid", "mesh", "brep",
 * "polyline", "circle", "nurbsCurve", "compositeCurve", "nurbsSurface",
 * "advancedBrep", "transform", "boolean", "halfSpace", "clip", "instance",
 * "tessellate", "measure", "itemMesh". */
char *ifc_model_author_json(IfcModel *m, const char *op, const char *args);
/* The shape of a product as one triangle mesh: {"positions": [x, y, z,
 * ...], "indices": [...], "closed", "volume", "area"}, in metres, in the
 * coordinates options ask for. */
char *ifc_model_mesh_json(const IfcModel *m, uint64_t product,
                          const char *options);
/* a op b of two triangle meshes {"positions", "indices"}; op is
 * "difference", "union" or "intersection". The result has the form of
 * ifc_model_mesh_json's. */
char *ifc_mesh_boolean_json(const char *a, const char *b, const char *op);

/* Coordinate reference systems of the EPSG Dataset: op is "info", "find",
 * "toLatLon", "toMap" or "mapConversion", args a JSON object
 * (docs/crs.md). */
char *ifc_crs_json(const char *op, const char *args);

#ifdef __cplusplus
}
#endif

#endif /* IFCFORGE_H */
