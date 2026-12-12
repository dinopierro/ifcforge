/* SPDX-License-Identifier: AGPL-3.0-only
 * Copyright (C) 2026 Dino Pierro and ifcforge contributors
 *
 * Calls every function of the C API on a sample file:
 *   api_test <schemas dir> <sample.ifc (IFC4)> <scratch dir>
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ifcforge.h"

static int failures = 0;

#define CHECK(cond)                                                          \
  do {                                                                       \
    if (!(cond)) {                                                           \
      fprintf(stderr, "%s:%d: CHECK(%s) failed: %s\n", __FILE__, __LINE__,   \
              #cond, ifc_last_error());                                      \
      failures++;                                                            \
    }                                                                        \
  } while (0)

static unsigned progress_calls = 0;

/* Whether `needle` occurs in the `len` bytes at `data`. */
static int contains(const uint8_t *data, size_t len, const char *needle) {
  size_t n = strlen(needle);
  for (size_t i = 0; n <= len && i <= len - n; i++) {
    if (memcmp(data + i, needle, n) == 0) return 1;
  }
  return 0;
}

static void on_progress(const char *stage, uint64_t done, uint64_t total,
                        const char *detail, void *user) {
  (void)stage;
  (void)done;
  (void)total;
  (void)detail;
  CHECK(user == (void *)&progress_calls);
  progress_calls++;
}

/* A host file: a FILE read at offsets. */
static int64_t host_read(void *user, uint64_t offset, uint8_t *buf, size_t len) {
  FILE *f = (FILE *)user;
  if (fseek(f, (long)offset, SEEK_SET) != 0) return -1;
  size_t n = fread(buf, 1, len, f);
  return ferror(f) ? -1 : (int64_t)n;
}

/* A host spill device in memory, counting its writes. */
typedef struct {
  uint8_t *data;
  size_t cap;
  size_t writes;
} Device;

static int32_t spill_write(void *user, uint64_t offset, const uint8_t *data, size_t len) {
  Device *d = (Device *)user;
  if (offset + len > d->cap) {
    size_t cap = (size_t)(offset + len) * 2;
    uint8_t *p = realloc(d->data, cap);
    if (!p) return -1;
    memset(p + d->cap, 0, cap - d->cap);
    d->data = p;
    d->cap = cap;
  }
  memcpy(d->data + offset, data, len);
  d->writes++;
  return 0;
}

static int32_t spill_read(void *user, uint64_t offset, uint8_t *buf, size_t len) {
  Device *d = (Device *)user;
  if (offset + len > d->cap) return -1;
  memcpy(buf, d->data + offset, len);
  return 0;
}

/* An output collecting what is written. */
typedef struct {
  uint8_t *data;
  size_t len;
} Output;

static int32_t collect(void *user, const uint8_t *data, size_t len) {
  Output *o = (Output *)user;
  uint8_t *p = realloc(o->data, o->len + len);
  if (!p) return -1;
  memcpy(p + o->len, data, len);
  o->data = p;
  o->len += len;
  return 0;
}

static int32_t refuse(void *user, const uint8_t *data, size_t len) {
  (void)user;
  (void)data;
  (void)len;
  return -1;
}

int main(int argc, char **argv) {
  if (argc != 4) {
    fprintf(stderr, "usage: %s <schemas dir> <sample.ifc> <scratch dir>\n", argv[0]);
    return 2;
  }
  printf("ifcforge %s\n", ifc_version());

  char *registry = ifc_schema_registry_json();
  CHECK(registry && strstr(registry, "IFC4X3_ADD2"));
  ifc_string_free(registry);

  char *detected = ifc_detect_schema_file(argv[2]);
  CHECK(detected && strncmp(detected, "IFC4", 4) == 0);
  ifc_string_free(detected);
  detected = ifc_detect_schema((const uint8_t *)"ISO-10303-21;\nHEADER;FILE_SCHEMA(('IFC2X3'));ENDSEC;", 52);
  CHECK(detected && strcmp(detected, "IFC2X3_TC1") == 0);
  ifc_string_free(detected);

  IfcSchemas *s = ifc_schemas_new(argv[1]);
  CHECK(s != NULL);
  CHECK(ifc_schemas_add_dir(s, argv[1]) == IFC_OK);
  CHECK(ifc_schemas_add_text(s, "NO_SUCH_SCHEMA", (const uint8_t *)"x", 1) == IFC_ERR_SCHEMA);

  /* Opening, with progress. */
  IfcModel *m = ifc_model_open(s, argv[2], 0, 0, on_progress, &progress_calls);
  CHECK(m != NULL);
  if (!m) return 1;
  CHECK(progress_calls > 0);
  CHECK(ifc_model_open(s, "/no/such/file.ifc", 0, 0, NULL, NULL) == NULL);
  CHECK(ifc_last_error_code() == IFC_ERR_IO);

  char *info = ifc_model_info_json(m);
  CHECK(info && strstr(info, "\"schema\":\"IFC4\""));
  ifc_string_free(info);

  int64_t n = ifc_model_count(m);
  const int64_t original = n;
  CHECK(n > 0);
  uint64_t *ids = malloc(sizeof(uint64_t) * (size_t)n);
  CHECK(ifc_model_ids(m, ids, (size_t)n) == n);
  CHECK(ifc_model_contains(m, ids[0]) == 1);
  CHECK(ifc_model_contains(m, 999999999) == 0);

  int64_t walls = ifc_model_instances_of(m, "IfcWall", 1, NULL, 0);
  CHECK(walls > 0);
  uint64_t wall = 0;
  CHECK(ifc_model_instances_of(m, "IfcWall", 1, &wall, 1) == walls);
  CHECK(ifc_model_instances_of(m, "NoSuchEntity", 1, NULL, 0) == -1);
  CHECK(ifc_last_error_code() == IFC_ERR_SCHEMA);

  char *name = ifc_model_entity_name(m, wall);
  CHECK(name && strncmp(name, "IfcWall", 7) == 0);
  ifc_string_free(name);
  CHECK(ifc_model_is_kind_of(m, wall, "IfcProduct") == 1);
  CHECK(ifc_model_is_kind_of(m, wall, "IfcSlab") == 0);

  char *attrs = ifc_model_attributes_json(m, "IfcWall");
  CHECK(attrs && strstr(attrs, "\"GlobalId\"") && strstr(attrs, "\"inverse\""));
  ifc_string_free(attrs);
  char *inst = ifc_model_instance_json(m, wall);
  CHECK(inst && strstr(inst, "\"attributes\":{\"GlobalId\""));
  ifc_string_free(inst);

  /* Attributes. */
  CHECK(ifc_model_set_string(m, wall, "Name", "Wall from C") == IFC_OK);
  char *text = NULL;
  CHECK(ifc_model_get_string(m, wall, "Name", &text) == IFC_OK);
  CHECK(text && strcmp(text, "Wall from C") == 0);
  ifc_string_free(text);
  CHECK(ifc_model_set_json(m, wall, "Description", "\"described\"") == IFC_OK);
  char *json = ifc_model_get_json(m, wall, "Description");
  CHECK(json && strcmp(json, "\"described\"") == 0);
  ifc_string_free(json);
  CHECK(ifc_model_set_json(m, wall, "Name", "12") == IFC_ERR_VALUE);
  CHECK(ifc_model_set_json(m, wall, "Name", "{bad") == IFC_ERR_ARGUMENT);
  CHECK(ifc_model_unset(m, wall, "Description") == IFC_OK);
  json = ifc_model_get_json(m, wall, "Description");
  CHECK(json && strcmp(json, "null") == 0);
  ifc_string_free(json);
  uint64_t placement = 0;
  CHECK(ifc_model_get_ref(m, wall, "ObjectPlacement", &placement) == IFC_OK);
  CHECK(placement != 0);
  CHECK(ifc_model_set_ref(m, wall, "ObjectPlacement", placement) == IFC_OK);
  json = ifc_model_get_json(m, wall, "ContainedInStructure");
  CHECK(json && strstr(json, "{\"ref\":"));
  ifc_string_free(json);
  int64_t users = ifc_model_used_in(m, wall, "", NULL, 0);
  CHECK(users > 0);

  /* Creating and deleting. */
  uint64_t point = ifc_model_create_json(
      m, "IfcCartesianPoint", "{\"Coordinates\":[1,2,3]}");
  CHECK(point != 0);
  int64_t dim = 0;
  CHECK(ifc_model_get_integer(m, point, "Dim", &dim) == IFC_OK && dim == 3);
  double x = 0;
  json = ifc_model_get_json(m, point, "Coordinates");
  CHECK(json && strcmp(json, "[1.0,2.0,3.0]") == 0);
  ifc_string_free(json);
  CHECK(ifc_model_create_json(m, "IfcRoot", NULL) == 0);
  uint64_t number = ifc_model_create_json(
      m, "IfcPropertySingleValue",
      "{\"Name\":\"Width\",\"NominalValue\":{\"type\":\"IfcLengthMeasure\",\"value\":0.25}}");
  CHECK(number != 0);
  CHECK(ifc_model_set_real(m, point, "Coordinates", 1.0) == IFC_ERR_VALUE);
  CHECK(ifc_model_set_integer(m, point, "Coordinates", 1) == IFC_ERR_VALUE);
  CHECK(ifc_model_get_real(m, point, "Dim", &x) == IFC_OK && x == 3.0);
  CHECK(ifc_model_delete(m, point) == IFC_OK);
  CHECK(ifc_model_contains(m, point) == 0);
  CHECK(ifc_model_delete(m, point) == IFC_ERR_NOT_FOUND);
  CHECK(ifc_model_count(m) == n + 1);

  /* Aggregates element by element. */
  uint64_t q = ifc_model_create_json(m, "IfcCartesianPoint", NULL);
  CHECK(q != 0);
  CHECK(ifc_model_aggregate_len(m, q, "Coordinates") == 0);
  CHECK(ifc_model_aggregate_add_json(m, q, "Coordinates", "1") == IFC_OK);
  CHECK(ifc_model_aggregate_add_json(m, q, "Coordinates", "3") == IFC_OK);
  CHECK(ifc_model_aggregate_insert_json(m, q, "Coordinates", 1, "2") == IFC_OK);
  CHECK(ifc_model_aggregate_set_json(m, q, "Coordinates", 2, "4") == IFC_OK);
  CHECK(ifc_model_aggregate_len(m, q, "Coordinates") == 3);
  json = ifc_model_aggregate_get_json(m, q, "Coordinates", 1);
  CHECK(json && strcmp(json, "2.0") == 0);
  ifc_string_free(json);
  CHECK(ifc_model_aggregate_remove(m, q, "Coordinates", 0) == IFC_OK);
  CHECK(ifc_model_aggregate_get_json(m, q, "Coordinates", 5) == NULL);
  CHECK(ifc_last_error_code() == IFC_ERR_VALUE);
  CHECK(ifc_model_aggregate_add_json(m, q, "Coordinates", "\"x\"") == IFC_ERR_VALUE);
  CHECK(ifc_model_aggregate_len(m, wall, "Name") == -1);
  json = ifc_model_get_json(m, q, "Coordinates");
  CHECK(json && strcmp(json, "[2.0,4.0]") == 0);
  ifc_string_free(json);

  /* Validation of one instance. */
  char *one = ifc_model_validate_instance_json(m, wall, 10);
  CHECK(one && strstr(one, "\"valid\":true"));
  ifc_string_free(one);
  CHECK(ifc_model_validate_instance_json(m, 1ULL << 40, 10) == NULL);

  /* Transactions and read-only access. */
  int64_t before = ifc_model_count(m);
  CHECK(ifc_model_commit(m) == IFC_ERR_VALUE);
  CHECK(ifc_model_begin(m) == IFC_OK);
  CHECK(ifc_model_begin(m) == IFC_ERR_VALUE);
  json = ifc_model_info_json(m);
  CHECK(json && strstr(json, "\"in_transaction\":true"));
  ifc_string_free(json);
  CHECK(ifc_model_set_string(m, wall, "Name", "rolled back") == IFC_OK);
  CHECK(ifc_model_create_json(m, "IfcCartesianPoint", NULL) != 0);
  CHECK(ifc_model_delete(m, q) == IFC_OK);
  CHECK(ifc_model_rollback(m) == IFC_OK);
  CHECK(ifc_model_count(m) == before);
  CHECK(ifc_model_contains(m, q) == 1);
  CHECK(ifc_model_get_string(m, wall, "Name", &text) == IFC_OK);
  CHECK(text && strcmp(text, "Wall from C") == 0);
  ifc_string_free(text);
  CHECK(ifc_model_set_read_only(m, 1) == IFC_OK);
  CHECK(ifc_model_set_string(m, wall, "Name", "no") == IFC_ERR_VALUE);
  CHECK(ifc_model_delete(m, q) == IFC_ERR_VALUE);
  CHECK(ifc_model_set_read_only(m, 0) == IFC_OK);
  CHECK(ifc_model_delete(m, q) == IFC_OK);

  /* Deleting removes the references to the instance. */
  uint64_t rels[4];
  CHECK(ifc_model_instances_of(m, "IfcRelContainedInSpatialStructure", 1, rels, 4) >= 1);
  int64_t contained = ifc_model_aggregate_len(m, rels[0], "RelatedElements");
  uint64_t window[1];
  CHECK(ifc_model_instances_of(m, "IfcWindow", 1, window, 1) >= 1);
  CHECK(ifc_model_used_in(m, window[0], "", NULL, 0) > 0);
  CHECK(ifc_model_delete(m, window[0]) == IFC_OK);
  CHECK(ifc_model_aggregate_len(m, rels[0], "RelatedElements") <= contained);
  n = ifc_model_count(m) - 1;

  /* The schema as data. */
  json = ifc_model_schema_json(m);
  CHECK(json && strstr(json, "\"IfcWall\"") && strstr(json, "\"global_rules\""));
  ifc_string_free(json);
  json = ifc_model_entity_info_json(m, "IfcWall");
  CHECK(json && strstr(json, "\"supertypes\":[\"IfcBuildingElement\"]"));
  ifc_string_free(json);
  json = ifc_model_type_info_json(m, "IfcWallTypeEnum");
  CHECK(json && strstr(json, "\"kind\":\"enumeration\"") && strstr(json, "SOLIDWALL"));
  ifc_string_free(json);
  CHECK(ifc_model_entity_info_json(m, "NoSuchEntity") == NULL);
  CHECK(ifc_model_type_info_json(m, "IfcWall") == NULL);

  /* Validation, with progress. */
  progress_calls = 0;
  char *report = ifc_model_validate_json(m, 1, 50, on_progress, &progress_calls);
  CHECK(report && strstr(report, "\"rules\":{"));
  CHECK(progress_calls > 0);
  ifc_string_free(report);

  /* Writing in every format and reading back. */
  for (int32_t f = IFC_FORMAT_STEP; f <= IFC_FORMAT_IFCZIP_XML; f++) {
    uint8_t *data = NULL;
    size_t len = 0;
    CHECK(ifc_model_write(m, f, &data, &len) == IFC_OK);
    IfcModel *b = ifc_model_open_memory(s, data, len, 1, 1 << 20, NULL, NULL);
    CHECK(b != NULL);
    CHECK(ifc_model_count(b) == n + 1);
    ifc_model_free(b);
    uint8_t *owned = ifc_alloc(len);
    memcpy(owned, data, len);
    b = ifc_model_open_buffer(s, owned, len, 1, 0, NULL, NULL);
    CHECK(b != NULL);
    CHECK(ifc_model_count(b) == n + 1);
    ifc_model_free(b);
    CHECK(ifc_model_open_buffer(s, owned, len, 1, 0, NULL, NULL) == NULL); /* already taken */
    ifc_bytes_free(data, len);
  }
  CHECK(ifc_model_write(m, 42, NULL, NULL) == IFC_ERR_ARGUMENT);

  /* Streaming output, the same bytes as in memory. */
  for (int32_t f = IFC_FORMAT_STEP; f <= IFC_FORMAT_IFCZIP_XML; f++) {
    Output out = {NULL, 0};
    uint8_t *data = NULL;
    size_t len = 0;
    CHECK(ifc_model_write_to(m, f, collect, &out, NULL, NULL) == IFC_OK);
    CHECK(ifc_model_write(m, f, &data, &len) == IFC_OK);
    CHECK(out.len == len && (len == 0 || memcmp(out.data, data, len) == 0));
    ifc_bytes_free(data, len);
    free(out.data);
  }
  CHECK(ifc_model_write_to(m, IFC_FORMAT_STEP, refuse, NULL, NULL, NULL) == IFC_ERR_IO);
  CHECK(ifc_model_write_to(m, IFC_FORMAT_STEP, NULL, NULL, NULL, NULL) == IFC_ERR_ARGUMENT);

  /* Geometry: GLB and OBJ, in memory and streamed, shapes and location. */
  for (int32_t f = IFC_GEOMETRY_GLB; f <= IFC_GEOMETRY_OBJ; f++) {
    Output out = {NULL, 0};
    uint8_t *data = NULL;
    size_t len = 0;
    progress_calls = 0;
    CHECK(ifc_model_geometry_write(m, f, NULL, &data, &len, on_progress, &progress_calls) == IFC_OK);
    CHECK(progress_calls > 0);
    CHECK(len > 0);
    CHECK(f != IFC_GEOMETRY_GLB || memcmp(data, "glTF", 4) == 0);
    CHECK(f != IFC_GEOMETRY_OBJ || contains(data, len, "\nf "));
    CHECK(ifc_model_geometry_write_to(m, f, "{\"coordinates\":\"map\"}", collect, &out, NULL, NULL) == IFC_OK);
    CHECK(out.len == len && memcmp(out.data, data, len) == 0);
    ifc_bytes_free(data, len);
    free(out.data);
  }
  {
    uint8_t *data = NULL;
    size_t len = 0;
    CHECK(ifc_model_geometry_write(m, 7, NULL, &data, &len, NULL, NULL) == IFC_ERR_ARGUMENT);
    CHECK(ifc_model_geometry_write(m, IFC_GEOMETRY_GLB, "{\"tolerance\":-1}", &data, &len, NULL, NULL) ==
          IFC_ERR_ARGUMENT);
    CHECK(ifc_model_geometry_write(m, IFC_GEOMETRY_GLB, "{\"colour\":1}", &data, &len, NULL, NULL) ==
          IFC_ERR_ARGUMENT);
    uint64_t walls[4];
    int64_t nw = ifc_model_instances_of(m, "IfcWall", 1, walls, 4);
    CHECK(nw >= 1);
    char *shapes = ifc_model_geometry_json(m, walls, 1, "{\"openings\":true}");
    CHECK(shapes && strstr(shapes, "\"positions\":[") && strstr(shapes, "\"indices\":["));
    ifc_string_free(shapes);
    char *all = ifc_model_geometry_json(m, NULL, 0, NULL);
    CHECK(all && all[0] == '[');
    ifc_string_free(all);
    CHECK(ifc_model_geometry_json(m, NULL, 3, NULL) == NULL);
    CHECK(ifc_last_error_code() == IFC_ERR_ARGUMENT);
    Output stream = {NULL, 0};
    CHECK(ifc_model_geometry_stream(m, NULL, collect, &stream, NULL, NULL) == IFC_OK);
    CHECK(stream.len > 16 + 8 + 128 + 4 && memcmp(stream.data, "IFCGEOM\0\3\0\0\0", 12) == 0);
    CHECK(stream.len % 4 == 0);
    free(stream.data);
    CHECK(ifc_model_geometry_stream(m, NULL, NULL, NULL, NULL, NULL) == IFC_ERR_ARGUMENT);
    /* No texture in the sample: not found; NULL outputs: refused. */
    CHECK(ifc_model_texture(m, walls[0], NULL, &data, &len) == IFC_ERR_NOT_FOUND);
    CHECK(ifc_model_texture(m, walls[0], NULL, NULL, &len) == IFC_ERR_ARGUMENT);
    char *where = ifc_model_location_json(m, NULL);
    CHECK(where && strstr(where, "\"units\":") && strstr(where, "\"georeference\":"));
    ifc_string_free(where);
  }

  /* A file read through the host, spilling to the host's device. */
  {
    Device dev = {NULL, 0, 0};
    CHECK(ifc_schemas_set_spill(s, spill_write, spill_read, &dev) == IFC_OK);
    CHECK(ifc_schemas_set_spill(s, spill_write, NULL, &dev) == IFC_ERR_ARGUMENT);
    FILE *f = fopen(argv[2], "rb");
    CHECK(f != NULL);
    fseek(f, 0, SEEK_END);
    uint64_t size = (uint64_t)ftell(f);
    char *through = ifc_detect_schema_reader(size, host_read, f);
    CHECK(through && strncmp(through, "IFC", 3) == 0);
    ifc_string_free(through);
    CHECK(ifc_detect_schema_reader(size, NULL, NULL) == NULL);
    /* A tiny budget: the index and the edit log spill. */
    IfcModel *r = ifc_model_open_reader(s, size, host_read, f, 1, 1, NULL, NULL);
    CHECK(r != NULL);
    CHECK(ifc_model_count(r) == original);
    for (int i = 0; i < 2000; i++) {
      CHECK(ifc_model_set_string(r, wall, "Name", "spilled edits") == IFC_OK);
    }
    CHECK(dev.writes > 0);
    CHECK(ifc_model_get_string(r, wall, "Name", &text) == IFC_OK);
    CHECK(text && strcmp(text, "spilled edits") == 0);
    ifc_string_free(text);
    char *valid = ifc_model_validate_json(r, 1, 10, NULL, NULL);
    CHECK(valid && strstr(valid, "\"valid\":true"));
    ifc_string_free(valid);
    IfcModel *n2 = ifc_model_new(s, "IFC4", 1);
    CHECK(n2 != NULL);
    ifc_model_free(n2);
    ifc_model_free(r);
    CHECK(ifc_model_open_reader(s, size, NULL, NULL, 0, 0, NULL, NULL) == NULL);
    CHECK(ifc_schemas_set_spill(s, NULL, NULL, NULL) == IFC_OK);
    fclose(f);
    free(dev.data);
  }
  char path[4096];
  snprintf(path, sizeof path, "%s/c-api.ifcZIP", argv[3]);
  progress_calls = 0;
  CHECK(ifc_model_save(m, path, on_progress, &progress_calls) == IFC_OK);
  CHECK(progress_calls > 0);
  IfcModel *c = ifc_model_open(s, path, 1, 0, NULL, NULL);
  CHECK(c != NULL);
  CHECK(ifc_model_get_string(c, wall, "Name", &text) == IFC_OK);
  CHECK(text && strcmp(text, "Wall from C") == 0);
  ifc_string_free(text);
  ifc_model_free(c);

  /* A new model and its header. */
  IfcModel *fresh = ifc_model_new(s, "IFC4X3_ADD2", 0);
  CHECK(fresh != NULL);
  CHECK(ifc_model_count(fresh) == 0);
  CHECK(ifc_model_set_header_json(
            fresh,
            "[{\"name\":\"FILE_DESCRIPTION\",\"params\":[[\"ViewDefinition [ReferenceView]\"],\"2;1\"]},"
            "{\"name\":\"FILE_NAME\",\"params\":[\"c.ifc\",\"2026-12-10T00:00:00\",[\"\"],[\"\"],\"\",\"\",\"\"]},"
            "{\"name\":\"FILE_SCHEMA\",\"params\":[[\"IFC4X3_ADD2\"]]}]") == IFC_OK);
  CHECK(ifc_model_create_json(fresh, "IfcCartesianPoint", "{\"Coordinates\":[0.0,0.0]}") == 1);
  uint8_t *data = NULL;
  size_t len = 0;
  CHECK(ifc_model_write(fresh, IFC_FORMAT_STEP, &data, &len) == IFC_OK);
  CHECK(contains(data, len, "#1=IFCCARTESIANPOINT((0.,0.));"));
  ifc_bytes_free(data, len);
  ifc_model_free(fresh);

  /* Wrong handles are refused, double frees are harmless. */
  CHECK(ifc_model_count((const IfcModel *)s) == -1);
  CHECK(ifc_last_error_code() == IFC_ERR_ARGUMENT);
  uint8_t *buffer = ifc_alloc(16);
  CHECK(buffer != NULL);
  ifc_dealloc(buffer, 16);
  ifc_dealloc(buffer, 16);
  free(ids);
  /* Migration to IFC2X3 and back to IFC4.3, with the reports. */
  char *preview = ifc_migration_preview_json(s, "IFC4", "IFC2X3", 1);
  CHECK(preview && strstr(preview, "\"entity_dropped\""));
  ifc_string_free(preview);
  CHECK(ifc_migration_preview_json(s, "IFC4", "NO_SUCH", 1) == NULL);
  CHECK(ifc_last_error_code() == IFC_ERR_SCHEMA);
  char *rj = NULL, *rh = NULL;
  progress_calls = 0;
  IfcModel *old = ifc_model_migrate(m, s, "IFC2X3", 1, 1 << 20, 1, on_progress,
                                    &progress_calls, &rj, &rh);
  CHECK(old != NULL);
  CHECK(progress_calls > 0);
  CHECK(rj && strstr(rj, "\"target_schema\": \"IFC2X3\""));
  CHECK(rh && strstr(rh, "<html"));
  ifc_string_free(rj);
  ifc_string_free(rh);
  char *old_info = ifc_model_info_json(old);
  CHECK(old_info && strstr(old_info, "\"schema\":\"IFC2X3\""));
  ifc_string_free(old_info);
  IfcModel *new43 = ifc_model_migrate(old, s, "IFC4X3_ADD2", 1, 0, 0, NULL, NULL,
                                      NULL, NULL);
  CHECK(new43 != NULL);
  CHECK(ifc_model_migrate(old, s, "IFC9", 1, 0, 0, NULL, NULL, NULL, NULL) == NULL);
  CHECK(ifc_last_error_code() == IFC_ERR_SCHEMA);
  /* Federation: the model and its IFC2X3 form, the same objects. */
  const IfcModel *pair[2] = {m, old};
  char *fj = NULL;
  IfcModel *fed = ifc_model_federate(pair, 2, s, "{\"spatial\": \"name\", \"names\": [\"a\", \"b\"]}",
                                     0, NULL, NULL, &fj);
  CHECK(fed != NULL);
  CHECK(fj && strstr(fj, "\"elementsMerged\"") && strstr(fj, "\"spatial\":\"name\""));
  ifc_string_free(fj);
  CHECK(ifc_model_count(fed) > 0);
  ifc_model_free(fed);
  CHECK(ifc_model_federate(pair, 0, s, NULL, 0, NULL, NULL, NULL) == NULL);
  CHECK(ifc_model_federate(pair, 2, s, "{\"spatial\": \"nope\"}", 0, NULL, NULL, NULL) == NULL);
  CHECK(ifc_last_error_code() == IFC_ERR_ARGUMENT);
  ifc_model_free(new43);
  ifc_model_free(old);

  /* Authoring: a project, a wall from an extrusion, an opening, a
   * property set, georeferencing; then its mesh and a Boolean. */
  IfcModel *built = ifc_model_new(s, "IFC4X3_ADD2", 0);
  CHECK(built != NULL);
  char *r = ifc_model_author_json(built, "setup", "{\"seed\": \"1234abcd\", \"time\": 0}");
  CHECK(r != NULL);
  ifc_string_free(r);
  r = ifc_model_author_json(built, "project", "{\"unit\": \"mm\"}");
  CHECK(r && strstr(r, "\"storeys\""));
  ifc_string_free(r);
  r = ifc_model_author_json(built, "extrusion",
                            "{\"profile\": {\"rectangle\": [4, 0.2]}, \"depth\": 3}");
  CHECK(r != NULL);
  unsigned long long item = 0;
  CHECK(r && sscanf(r, "{\"item\":%llu}", &item) == 1);
  ifc_string_free(r);
  char args[128];
  snprintf(args, sizeof args, "{\"entity\": \"IfcWall\", \"items\": [%llu]}", item);
  r = ifc_model_author_json(built, "element", args);
  unsigned long long built_wall = 0;
  CHECK(r && sscanf(r, "{\"element\":%llu", &built_wall) == 1);
  ifc_string_free(r);
  r = ifc_model_author_json(built, "georeference",
                            "{\"crs\": \"EPSG:32632\", \"latitude\": 45, \"longitude\": 7.7}");
  CHECK(r && strstr(r, "\"eastings\""));
  ifc_string_free(r);
  CHECK(ifc_model_author_json(built, "nothing", NULL) == NULL);
  CHECK(ifc_last_error_code() == IFC_ERR_ARGUMENT);
  char *mesh = ifc_model_mesh_json(built, built_wall, "{\"coordinates\": \"project\"}");
  CHECK(mesh && strstr(mesh, "\"closed\":true"));
  const char *cutter = "{\"positions\": [-1,-1,-1, 1,-1,-1, 1,1,-1, -1,1,-1, -1,-1,1, 1,-1,1, 1,1,1, -1,1,1],"
                       " \"indices\": [0,2,1, 0,3,2, 4,5,6, 4,6,7, 0,1,5, 0,5,4, 1,2,6, 1,6,5, 2,3,7, 2,7,6, 3,0,4, 3,4,7]}";
  char *cut = mesh ? ifc_mesh_boolean_json(mesh, cutter, "difference") : NULL;
  CHECK(cut && strstr(cut, "\"volume\":"));
  ifc_string_free(cut);
  ifc_string_free(mesh);
  CHECK(ifc_mesh_boolean_json(cutter, cutter, "xor") == NULL);
  /* Geometry from primitives: a block less a cylinder, measured. */
  unsigned long long block = 0, drill = 0, drilled = 0;
  r = ifc_model_author_json(built, "box", "{\"size\": [2, 2, 2]}");
  CHECK(r && sscanf(r, "{\"item\":%llu}", &block) == 1);
  ifc_string_free(r);
  r = ifc_model_author_json(built, "cylinder",
                            "{\"radius\": 0.5, \"height\": 3, \"position\": {\"location\": [1, 1, -0.5]}}");
  CHECK(r && sscanf(r, "{\"item\":%llu}", &drill) == 1);
  ifc_string_free(r);
  snprintf(args, sizeof args, "{\"op\": \"difference\", \"first\": %llu, \"second\": %llu}", block, drill);
  r = ifc_model_author_json(built, "boolean", args);
  CHECK(r && sscanf(r, "{\"item\":%llu}", &drilled) == 1);
  ifc_string_free(r);
  snprintf(args, sizeof args, "{\"item\": %llu}", drilled);
  r = ifc_model_author_json(built, "measure", args);
  double volume = 0;
  const char *v = r ? strstr(r, "\"volume\":") : NULL;
  CHECK(v && sscanf(v, "\"volume\":%lf", &volume) == 1 && volume > 6.4 && volume < 6.45);
  ifc_string_free(r);
  ifc_model_free(built);
  char *crs = ifc_crs_json("toMap", "{\"crs\": \"EPSG:32632\", \"latitude\": 45, \"longitude\": 9}");
  CHECK(crs && strstr(crs, "\"easting\":500000"));
  ifc_string_free(crs);
  CHECK(ifc_crs_json("info", "{\"crs\": \"EPSG:0\"}") == NULL);

  ifc_model_free(m);
  ifc_model_free(m);
  CHECK(ifc_model_count(m) == -1);
  ifc_schemas_free(s);

  if (failures) {
    fprintf(stderr, "%d checks failed\n", failures);
    return 1;
  }
  printf("C API: every check passed\n");
  return 0;
}
