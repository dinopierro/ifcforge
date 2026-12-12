// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Dino Pierro and ifcforge contributors

using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Ifcforge;

/// <summary>Output formats of <see cref="Model.ToBytes"/>.</summary>
public enum IfcFormat
{
    /// <summary>STEP (ISO 10303-21).</summary>
    Step = 0,
    /// <summary>ifcXML (ISO 10303-28).</summary>
    IfcXml = 1,
    /// <summary>ifcZIP holding STEP.</summary>
    IfcZip = 2,
    /// <summary>ifcZIP holding ifcXML.</summary>
    IfcZipXml = 3,
    /// <summary>IFC5 (IFCX, alpha); migrate to IFC4.3 first.</summary>
    Ifcx = 4,
}

/// <summary>Geometry formats of <see cref="Model.GeometryBytes"/>.</summary>
public enum GeometryFormat
{
    /// <summary>glTF 2.0 binary: a node per product, y up.</summary>
    Glb = 0,
    /// <summary>Wavefront OBJ: z up, double precision.</summary>
    Obj = 1,
}

/// <summary>Options of the geometry functions; null fields keep the defaults.</summary>
public sealed record GeometryOptions
{
    /// <summary>"map" (when georeferenced, the default) or "project".</summary>
    public string? Coordinates { get; init; }
    /// <summary>Chord tolerance of curved geometry, metres (default 0.001).</summary>
    public double? Tolerance { get; init; }
    /// <summary>Angle tolerance of curved geometry, radians (default 0.2).</summary>
    public double? Angle { get; init; }
    /// <summary>Whether openings are cut (default true).</summary>
    public bool? Openings { get; init; }
    /// <summary>Whether spaces and spatial zones are included (default false).</summary>
    public bool? Spaces { get; init; }
    /// <summary>Whether annotations, grids, texts, hatching and light sources are produced (default true).</summary>
    public bool? Drawings { get; init; }
    /// <summary>The folder image textures (IfcImageTexture) are read from (default: none read).</summary>
    public string? TextureDir { get; init; }

    internal static string? Json(GeometryOptions? o)
    {
        if (o is null) return null;
        var j = new JsonObject();
        if (o.Coordinates is not null) j["coordinates"] = o.Coordinates;
        if (o.Tolerance is not null) j["tolerance"] = o.Tolerance;
        if (o.Angle is not null) j["angle"] = o.Angle;
        if (o.Openings is not null) j["openings"] = o.Openings;
        if (o.Spaces is not null) j["spaces"] = o.Spaces;
        if (o.Drawings is not null) j["drawings"] = o.Drawings;
        if (o.TextureDir is not null) j["textureDir"] = o.TextureDir;
        return j.ToJsonString();
    }
}

/// <summary>
/// A piece of a streamed shape: positions in product coordinates (metres),
/// three indices per triangle and, when textured, the IfcSurfaceTexture
/// (see <see cref="Model.Texture"/>), two texture coordinates (s, t, t up)
/// per position and whether the image repeats along s and t.
/// </summary>
public sealed record GeometryPiece(ulong Item, float[]? Color, float[] Positions, uint[] Indices, ulong? Texture = null, float[]? Uv = null, bool RepeatS = true, bool RepeatT = true);

/// <summary>An error met meshing a product: the instance (if known) and the message.</summary>
public sealed record GeometryError(ulong? Instance, string Message);

/// <summary>A polyline of a streamed shape: three coordinates per point, in product coordinates (metres).</summary>
public sealed record GeometryLine(ulong Item, float[]? Color, float[] Points);

/// <summary>
/// A text of a streamed shape: the literal, its placement (16 numbers by
/// column, product coordinates, x along the baseline, y up the characters),
/// the character height and the extent (metres) when known, the path
/// ("left", "right", "up", "down"), the box alignment and the font family.
/// </summary>
public sealed record GeometryText(ulong Item, float[]? Color, string Text, float[] Placement, float? Size, float[]? Extent, string Path, string? Alignment, string? Font);

/// <summary>
/// A light source of a streamed shape, as the file gives it: kind
/// ("ambient", "directional", "positional", "spot", "goniometric"), colour,
/// intensities (ratios), position and direction (product coordinates),
/// radius, attenuation (constant, distance, quadric), the spot's spread
/// and beam width angles (radians) and concentration exponent, the
/// luminous flux (lumens) and colour temperature (kelvins).
/// </summary>
public sealed record GeometryLight(ulong Item, string Kind, string Name, float[] Color, float? Intensity, float? AmbientIntensity,
    float[] Position, float[] Direction, float? Radius, float[] Attenuation, float? SpreadAngle, float? BeamWidthAngle,
    float? ConcentrationExponent, float? LuminousFlux, float? ColourTemperature);

/// <summary>A product's shape from <see cref="Model.StreamGeometry"/>: the placement (16 numbers by column, product to output coordinates), the pieces, and its lines, texts and lights.</summary>
public sealed record GeometryShape(ulong Product, double[] Placement, IReadOnlyList<GeometryPiece> Pieces, IReadOnlyList<GeometryError> Errors)
{
    /// <summary>The polylines drawn for the product.</summary>
    public IReadOnlyList<GeometryLine> Lines { get; init; } = [];
    /// <summary>The texts drawn for the product.</summary>
    public IReadOnlyList<GeometryText> Texts { get; init; } = [];
    /// <summary>The light sources of the product.</summary>
    public IReadOnlyList<GeometryLight> Lights { get; init; } = [];
}

/// <summary>
/// A parser of the binary geometry stream (ifcforge.h,
/// ifc_model_geometry_stream): <see cref="Push"/> takes the bytes as they
/// come and calls the handler with each complete product.
/// </summary>
public sealed class GeometryParser(Action<GeometryShape> onShape)
{
    readonly List<byte> buf = [];
    bool header;
    int need = 16;

    /// <summary>Takes the next bytes of the stream.</summary>
    public void Push(ReadOnlySpan<byte> chunk)
    {
        buf.AddRange(chunk);
        if (buf.Count < need) return;
        var b = System.Runtime.InteropServices.CollectionsMarshal.AsSpan(buf);
        int at = 0;
        if (!header)
        {
            if (!b[..8].SequenceEqual("IFCGEOM\0"u8) || BinaryPrimitives.ReadUInt32LittleEndian(b[8..]) != 3)
                throw new InvalidDataException("not an ifcforge geometry stream of version 3");
            header = true;
            at = 16;
        }
        var shapes = new List<GeometryShape>();
        for (;;)
        {
            int? n = Measure(b, at);
            if (n is null || at + n > b.Length)
            {
                need = n is null ? b.Length - at + 1 : n.Value;
                break;
            }
            shapes.Add(Parse(b, at));
            at += n.Value;
        }
        buf.RemoveRange(0, at);
        foreach (var s in shapes) onShape(s);
    }

    /// <summary>Checks that the stream ended at a record boundary.</summary>
    public void End()
    {
        if (!header || buf.Count != 0) throw new InvalidDataException("the geometry stream ended in the middle of a record");
    }

    static uint U32(ReadOnlySpan<byte> b, int at) => BinaryPrimitives.ReadUInt32LittleEndian(b[at..]);

    static int? Measure(ReadOnlySpan<byte> b, int at)
    {
        long p = at + 136;
        if (p + 4 > b.Length) return null;
        uint pieces = U32(b, (int)p);
        p += 4;
        for (uint i = 0; i < pieces; i++)
        {
            if (p + 44 > b.Length) return null;
            long v = U32(b, (int)p + 36);
            p += 44 + v * 12 + ((U32(b, (int)p + 32) & 1) != 0 ? v * 8 : 0) + (long)U32(b, (int)p + 40) * 12;
        }
        if (p + 4 > b.Length) return null;
        uint lines = U32(b, (int)p);
        p += 4;
        for (uint i = 0; i < lines; i++)
        {
            if (p + 28 > b.Length) return null;
            p += 28 + (long)U32(b, (int)p + 24) * 12;
        }
        // Texts (104 bytes and 3 strings), lights (92 bytes and a name),
        // errors (an instance and a message).
        foreach (var (fix, strings) in new[] { (104, 3), (92, 1), (8, 1) })
        {
            if (p + 4 > b.Length) return null;
            uint count = U32(b, (int)p);
            p += 4;
            for (uint i = 0; i < count; i++)
            {
                p += fix;
                for (int k = 0; k < strings; k++)
                {
                    if (p + 4 > b.Length) return null;
                    p += 4 + ((U32(b, (int)p) + 3) & ~3u);
                }
            }
        }
        if (p > b.Length) return null;
        return checked((int)(p - at));
    }

    static GeometryShape Parse(ReadOnlySpan<byte> b, int at)
    {
        ulong product = BinaryPrimitives.ReadUInt64LittleEndian(b[at..]);
        var placement = new double[16];
        for (int i = 0; i < 16; i++) placement[i] = BinaryPrimitives.ReadDoubleLittleEndian(b[(at + 8 + i * 8)..]);
        int p = at + 136;
        var pieces = new List<GeometryPiece>();
        uint count = U32(b, p);
        p += 4;
        for (uint i = 0; i < count; i++)
        {
            ulong item = BinaryPrimitives.ReadUInt64LittleEndian(b[p..]);
            var color = new float[4];
            for (int k = 0; k < 4; k++) color[k] = BinaryPrimitives.ReadSingleLittleEndian(b[(p + 8 + k * 4)..]);
            ulong texture = BinaryPrimitives.ReadUInt64LittleEndian(b[(p + 24)..]);
            uint flags = U32(b, p + 32);
            int v = (int)U32(b, p + 36), t = (int)U32(b, p + 40);
            p += 44;
            var positions = new float[v * 3];
            for (int k = 0; k < positions.Length; k++) positions[k] = BinaryPrimitives.ReadSingleLittleEndian(b[(p + k * 4)..]);
            p += v * 12;
            float[]? uv = null;
            if ((flags & 1) != 0)
            {
                uv = new float[v * 2];
                for (int k = 0; k < uv.Length; k++) uv[k] = BinaryPrimitives.ReadSingleLittleEndian(b[(p + k * 4)..]);
                p += v * 8;
            }
            var indices = new uint[t * 3];
            for (int k = 0; k < indices.Length; k++) indices[k] = U32(b, p + k * 4);
            p += t * 12;
            pieces.Add(new GeometryPiece(item, color[3] < 0 ? null : color, positions, indices,
                uv is null ? null : texture, uv, (flags & 2) != 0 || uv is null, (flags & 4) != 0 || uv is null));
        }
        float F(ReadOnlySpan<byte> s, int o) => BinaryPrimitives.ReadSingleLittleEndian(s[o..]);
        float[] Fs(ReadOnlySpan<byte> s, int o, int n)
        {
            var a = new float[n];
            for (int k = 0; k < n; k++) a[k] = F(s, o + k * 4);
            return a;
        }
        static float? Opt(float v) => v < 0 ? null : v;
        string Str(ReadOnlySpan<byte> s, ref int o)
        {
            int n = (int)U32(s, o);
            string text = Encoding.UTF8.GetString(s.Slice(o + 4, n));
            o += 4 + ((n + 3) & ~3);
            return text;
        }
        var lines = new List<GeometryLine>();
        count = U32(b, p);
        p += 4;
        for (uint i = 0; i < count; i++)
        {
            ulong item = BinaryPrimitives.ReadUInt64LittleEndian(b[p..]);
            var color = Fs(b, p + 8, 4);
            int n = (int)U32(b, p + 24);
            lines.Add(new GeometryLine(item, color[3] < 0 ? null : color, Fs(b, p + 28, n * 3)));
            p += 28 + n * 12;
        }
        var texts = new List<GeometryText>();
        count = U32(b, p);
        p += 4;
        string[] paths = ["left", "right", "up", "down"];
        for (uint i = 0; i < count; i++)
        {
            ulong item = BinaryPrimitives.ReadUInt64LittleEndian(b[p..]);
            var color = Fs(b, p + 8, 4);
            var place = Fs(b, p + 24, 16);
            float size = F(b, p + 88), w = F(b, p + 92), h = F(b, p + 96);
            uint path = U32(b, p + 100);
            p += 104;
            string literal = Str(b, ref p), alignment = Str(b, ref p), font = Str(b, ref p);
            texts.Add(new GeometryText(item, color[3] < 0 ? null : color, literal, place, Opt(size), w < 0 ? null : [w, h],
                path < 4 ? paths[path] : "right", alignment.Length == 0 ? null : alignment, font.Length == 0 ? null : font));
        }
        var lights = new List<GeometryLight>();
        count = U32(b, p);
        p += 4;
        string[] kinds = ["ambient", "directional", "positional", "spot", "goniometric"];
        for (uint i = 0; i < count; i++)
        {
            ulong item = BinaryPrimitives.ReadUInt64LittleEndian(b[p..]);
            uint kind = U32(b, p + 8);
            var v = Fs(b, p + 12, 20);
            p += 92;
            string name = Str(b, ref p);
            lights.Add(new GeometryLight(item, kind < 5 ? kinds[kind] : "ambient", name, v[0..3], Opt(v[3]), Opt(v[4]), v[5..8], v[8..11],
                Opt(v[11]), v[12..15], Opt(v[15]), Opt(v[16]), Opt(v[17]), Opt(v[18]), Opt(v[19])));
        }
        var errors = new List<GeometryError>();
        count = U32(b, p);
        p += 4;
        for (uint i = 0; i < count; i++)
        {
            ulong instance = BinaryPrimitives.ReadUInt64LittleEndian(b[p..]);
            p += 8;
            errors.Add(new GeometryError(instance == ulong.MaxValue ? null : instance, Str(b, ref p)));
        }
        return new GeometryShape(product, placement, pieces, errors) { Lines = lines, Texts = texts, Lights = lights };
    }
}

/// <summary>An error of the library; <see cref="Code"/> is one of the IFC_ERR_* codes.</summary>
public sealed class IfcException : Exception
{
    /// <summary>The IFC_ERR_* code.</summary>
    public int Code { get; }

    /// <summary>io, read, schema, not found, decode, value, evaluation, argument, internal.</summary>
    public string Kind => Code switch
    {
        1 => "io",
        2 => "read",
        3 => "schema",
        4 => "not found",
        5 => "decode",
        6 => "value",
        7 => "evaluation",
        8 => "argument",
        9 => "internal",
        _ => "unknown",
    };

    internal IfcException(int code, string message) : base(message) => Code = code;
}

/// <summary>Reports progress: stage, work done, total (0 when unknown), detail.</summary>
public delegate void IfcProgress(string stage, ulong done, ulong total, string detail);

internal static class Native
{
    const string Lib = "ifcforge";

    static Native()
    {
        NativeLibrary.SetDllImportResolver(typeof(Native).Assembly, Resolve);
    }

    static IntPtr Resolve(string name, Assembly assembly, DllImportSearchPath? path)
    {
        if (name != Lib) return IntPtr.Zero;
        var env = Environment.GetEnvironmentVariable("IFCFORGE_LIBRARY");
        if (!string.IsNullOrEmpty(env) && NativeLibrary.TryLoad(env, out var h)) return h;
        return NativeLibrary.TryLoad(name, assembly, path, out var d) ? d : IntPtr.Zero;
    }

    internal static void Init() { }

    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate void Progress(IntPtr stage, ulong done, ulong total, IntPtr detail, IntPtr user);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate long Read(IntPtr user, ulong offset, IntPtr buf, nuint len);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate int SpillWrite(IntPtr user, ulong offset, IntPtr data, nuint len);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate int SpillRead(IntPtr user, ulong offset, IntPtr buf, nuint len);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate int Write(IntPtr user, IntPtr data, nuint len);

    [DllImport(Lib)] internal static extern IntPtr ifc_version();
    [DllImport(Lib)] internal static extern int ifc_last_error_code();
    [DllImport(Lib)] internal static extern IntPtr ifc_last_error();
    [DllImport(Lib)] internal static extern void ifc_string_free(IntPtr s);
    [DllImport(Lib)] internal static extern void ifc_bytes_free(IntPtr p, nuint len);
    [DllImport(Lib)] internal static extern IntPtr ifc_schema_registry_json();
    [DllImport(Lib)] internal static extern IntPtr ifc_detect_schema(byte[] data, nuint len);
    [DllImport(Lib)] internal static extern IntPtr ifc_detect_schema_file([MarshalAs(UnmanagedType.LPUTF8Str)] string path);
    [DllImport(Lib)] internal static extern IntPtr ifc_schemas_new([MarshalAs(UnmanagedType.LPUTF8Str)] string? dir);
    [DllImport(Lib)] internal static extern int ifc_schemas_add_dir(IntPtr s, [MarshalAs(UnmanagedType.LPUTF8Str)] string dir);
    [DllImport(Lib)] internal static extern int ifc_schemas_add_text(IntPtr s, [MarshalAs(UnmanagedType.LPUTF8Str)] string id, byte[] text, nuint len);
    [DllImport(Lib)] internal static extern void ifc_schemas_free(IntPtr s);
    [DllImport(Lib)] internal static extern int ifc_schemas_set_spill(IntPtr s, SpillWrite? write, SpillRead? read, IntPtr user);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_open_reader(IntPtr s, ulong len, Read read, IntPtr readUser, int strict, ulong budget, Progress? progress, IntPtr user);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_open(IntPtr s, [MarshalAs(UnmanagedType.LPUTF8Str)] string path, int strict, ulong budget, Progress? progress, IntPtr user);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_open_layers(IntPtr s, IntPtr[] paths, uint count, int strict, ulong budget, Progress? progress, IntPtr user);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_open_memory(IntPtr s, byte[] data, nuint len, int strict, ulong budget, Progress? progress, IntPtr user);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_new(IntPtr s, [MarshalAs(UnmanagedType.LPUTF8Str)] string schema, ulong budget);
    [DllImport(Lib)] internal static extern void ifc_model_free(IntPtr m);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_federate(IntPtr[] models, uint count, IntPtr s, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options, ulong budget, Progress? progress, IntPtr user, out IntPtr reportJson);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_migrate(IntPtr m, IntPtr s, [MarshalAs(UnmanagedType.LPUTF8Str)] string target, int tables, ulong budget, int validate, Progress? progress, IntPtr user, out IntPtr reportJson, out IntPtr reportHtml);
    [DllImport(Lib)] internal static extern IntPtr ifc_migration_preview_json(IntPtr s, [MarshalAs(UnmanagedType.LPUTF8Str)] string from, [MarshalAs(UnmanagedType.LPUTF8Str)] string to, int tables);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_info_json(IntPtr m);
    [DllImport(Lib)] internal static extern int ifc_model_set_header_json(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string json);
    [DllImport(Lib)] internal static extern long ifc_model_count(IntPtr m);
    [DllImport(Lib)] internal static extern long ifc_model_ids(IntPtr m, ulong[]? output, nuint cap);
    [DllImport(Lib)] internal static extern long ifc_model_instances_of(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string entity, int subtypes, ulong[]? output, nuint cap);
    [DllImport(Lib)] internal static extern int ifc_model_contains(IntPtr m, ulong id);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_entity_name(IntPtr m, ulong id);
    [DllImport(Lib)] internal static extern int ifc_model_is_kind_of(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string entity);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_attributes_json(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string entity);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_instance_json(IntPtr m, ulong id);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_get_json(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute);
    [DllImport(Lib)] internal static extern int ifc_model_set_json(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute, [MarshalAs(UnmanagedType.LPUTF8Str)] string json);
    [DllImport(Lib)] internal static extern int ifc_model_unset(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute);
    [DllImport(Lib)] internal static extern ulong ifc_model_create_json(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string entity, [MarshalAs(UnmanagedType.LPUTF8Str)] string? json);
    [DllImport(Lib)] internal static extern int ifc_model_delete(IntPtr m, ulong id);
    [DllImport(Lib)] internal static extern long ifc_model_used_in(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string role, ulong[]? output, nuint cap);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_validate_json(IntPtr m, int rules, uint maxItems, Progress? progress, IntPtr user);
    [DllImport(Lib)] internal static extern int ifc_model_write(IntPtr m, int format, out IntPtr data, out nuint len);
    [DllImport(Lib)] internal static extern int ifc_model_save(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string path, Progress? progress, IntPtr user);
    [DllImport(Lib)] internal static extern int ifc_model_write_to(IntPtr m, int format, Write write, IntPtr user, Progress? progress, IntPtr progressUser);
    [DllImport(Lib)] internal static extern int ifc_model_set_read_only(IntPtr m, int readOnly);
    [DllImport(Lib)] internal static extern int ifc_model_begin(IntPtr m);
    [DllImport(Lib)] internal static extern int ifc_model_commit(IntPtr m);
    [DllImport(Lib)] internal static extern int ifc_model_rollback(IntPtr m);
    [DllImport(Lib)] internal static extern long ifc_model_aggregate_len(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_aggregate_get_json(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute, nuint index);
    [DllImport(Lib)] internal static extern int ifc_model_aggregate_add_json(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute, [MarshalAs(UnmanagedType.LPUTF8Str)] string json);
    [DllImport(Lib)] internal static extern int ifc_model_aggregate_insert_json(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute, nuint index, [MarshalAs(UnmanagedType.LPUTF8Str)] string json);
    [DllImport(Lib)] internal static extern int ifc_model_aggregate_set_json(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute, nuint index, [MarshalAs(UnmanagedType.LPUTF8Str)] string json);
    [DllImport(Lib)] internal static extern int ifc_model_aggregate_remove(IntPtr m, ulong id, [MarshalAs(UnmanagedType.LPUTF8Str)] string attribute, nuint index);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_validate_instance_json(IntPtr m, ulong id, uint maxItems);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_schema_json(IntPtr m);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_entity_info_json(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string entity);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_type_info_json(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string name);
    [DllImport(Lib)] internal static extern int ifc_model_geometry_write(IntPtr m, int format, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options, out IntPtr data, out nuint len, Progress? progress, IntPtr user);
    [DllImport(Lib)] internal static extern int ifc_model_geometry_write_to(IntPtr m, int format, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options, Write write, IntPtr user, Progress? progress, IntPtr progressUser);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_geometry_json(IntPtr m, ulong[]? ids, nuint count, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options);
    [DllImport(Lib)] internal static extern int ifc_model_geometry_stream(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options, Write write, IntPtr user, Progress? progress, IntPtr progressUser);
    [DllImport(Lib)] internal static extern int ifc_model_texture(IntPtr m, ulong texture, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options, out IntPtr data, out nuint len);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_location_json(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_author_json(IntPtr m, [MarshalAs(UnmanagedType.LPUTF8Str)] string op, [MarshalAs(UnmanagedType.LPUTF8Str)] string? args);
    [DllImport(Lib)] internal static extern IntPtr ifc_model_mesh_json(IntPtr m, ulong product, [MarshalAs(UnmanagedType.LPUTF8Str)] string? options);
    [DllImport(Lib)] internal static extern IntPtr ifc_mesh_boolean_json([MarshalAs(UnmanagedType.LPUTF8Str)] string a, [MarshalAs(UnmanagedType.LPUTF8Str)] string b, [MarshalAs(UnmanagedType.LPUTF8Str)] string op);
    [DllImport(Lib)] internal static extern IntPtr ifc_crs_json([MarshalAs(UnmanagedType.LPUTF8Str)] string op, [MarshalAs(UnmanagedType.LPUTF8Str)] string? args);

    static readonly JsonSerializerOptions CamelCase = new() { PropertyNamingPolicy = JsonNamingPolicy.CamelCase };

    /// <summary>Arguments as the JSON the library takes: a JsonNode as it is, any other object serialized with camelCase names.</summary>
    internal static string? Args(object? args) => args switch
    {
        null => null,
        JsonNode n => n.ToJsonString(),
        string s => s,
        _ => JsonSerializer.Serialize(args, args.GetType(), CamelCase),
    };

    internal static IfcException Error() =>
        new(ifc_last_error_code(), Marshal.PtrToStringUTF8(ifc_last_error()) ?? "");

    internal static void Check(int status)
    {
        if (status != 0) throw Error();
    }

    /// <summary>A string returned by the library, freed.</summary>
    internal static string Text(IntPtr p)
    {
        if (p == IntPtr.Zero) throw Error();
        try { return Marshal.PtrToStringUTF8(p) ?? ""; }
        finally { ifc_string_free(p); }
    }

    internal static JsonNode? Json(IntPtr p) => JsonNode.Parse(Text(p));

    internal delegate long IdCall(ulong[]? output, nuint cap);

    internal static ulong[] Ids(IdCall call)
    {
        long n = call(null, 0);
        if (n < 0) throw Error();
        var buf = new ulong[n];
        long m = call(buf, (nuint)n);
        if (m < 0) throw Error();
        return m == n ? buf : buf[..(int)Math.Min(n, m)];
    }

    internal static Progress? Wrap(IfcProgress? p)
    {
        if (p is null) return null;
        return (stage, done, total, detail, _) =>
        {
            try
            {
                p(Marshal.PtrToStringUTF8(stage) ?? "", done, total, Marshal.PtrToStringUTF8(detail) ?? "");
            }
            catch
            {
                // Never let an exception unwind into native code.
            }
        };
    }
}

/// <summary>Library-wide functions and value builders.</summary>
public static class Ifc
{
    static Ifc() => Native.Init();

    /// <summary>The library version.</summary>
    public static string Version => Marshal.PtrToStringUTF8(Native.ifc_version()) ?? "";

    /// <summary>The registered IFC schemas: id, FILE_SCHEMA names, release, URL, sha256.</summary>
    public static JsonArray Registry() => (JsonArray)Native.Json(Native.ifc_schema_registry_json())!;

    /// <summary>The registry id of the schema a file declares (inside ifcZIP too).</summary>
    public static string DetectSchema(string path) => Native.Text(Native.ifc_detect_schema_file(path));

    /// <summary>
    /// What migrating a model of schema <paramref name="source"/> to
    /// <paramref name="target"/> changes, from the schemas alone: a list of
    /// changes (<c>kind</c>, <c>loss</c>, <c>entity</c>, <c>attribute</c>,
    /// <c>from</c>, <c>to</c>, <c>step</c>...).
    /// </summary>
    public static JsonArray MigrationPreview(Schemas schemas, string source, string target, bool tables = true) =>
        (JsonArray)Native.Json(Native.ifc_migration_preview_json(schemas.Live, source, target, tables ? 1 : 0))!;

    /// <summary>The registry id of the schema of a file in memory.</summary>
    public static string DetectSchema(byte[] data) => Native.Text(Native.ifc_detect_schema(data, (nuint)data.Length));

    /// <summary>A reference to an instance: <c>{"ref": id}</c>.</summary>
    public static JsonNode Ref(ulong id) => new JsonObject { ["ref"] = id };

    /// <summary>An enumeration item: <c>{"enum": item}</c>.</summary>
    public static JsonNode Enum(string item) => new JsonObject { ["enum"] = item };

    /// <summary>A SELECT value of a defined type: <c>{"type": name, "value": value}</c>.</summary>
    public static JsonNode Typed(string type, JsonNode? value) => new JsonObject { ["type"] = type, ["value"] = value };

    /// <summary>
    /// <c>a op b</c> of two triangle meshes (<c>{"positions": [x, y, z, ...],
    /// "indices": [...]}</c>, as <see cref="Model.Mesh"/> gives them):
    /// <paramref name="op"/> is "difference", "union" or "intersection". The
    /// result has the same form, with <c>closed</c>, <c>volume</c> and <c>area</c>.
    /// </summary>
    public static JsonObject MeshBoolean(object a, object b, string op = "difference") =>
        (JsonObject)Native.Json(Native.ifc_mesh_boolean_json(Native.Args(a)!, Native.Args(b)!, op))!;
}

/// <summary>Coordinate reference systems of the EPSG Dataset (docs/crs.md).</summary>
public static class Crs
{
    static Crs() => Native.Init();

    static JsonObject Run(string op, JsonObject args) => (JsonObject)Native.Json(Native.ifc_crs_json(op, args.ToJsonString()))!;

    /// <summary>A CRS ("EPSG:32632", "32632" or a name): kind, datum, ellipsoid, projection, unit, axes, area of use, transformation to WGS 84.</summary>
    public static JsonObject Info(string crs) => Run("info", new JsonObject { ["crs"] = crs });

    /// <summary>The projected CRS usable at a place, the most local first, and the UTM zone.</summary>
    public static JsonObject Find(double latitude, double longitude, bool allUnits = false, int limit = 20) =>
        Run("find", new JsonObject { ["latitude"] = latitude, ["longitude"] = longitude, ["allUnits"] = allUnits, ["limit"] = limit });

    /// <summary>Map coordinates of a CRS to WGS 84 latitude and longitude.</summary>
    public static JsonObject ToLatLon(string crs, double easting, double northing) =>
        Run("toLatLon", new JsonObject { ["crs"] = crs, ["easting"] = easting, ["northing"] = northing });

    /// <summary>WGS 84 latitude and longitude to map coordinates of a CRS, with the meridian convergence and the scale factor there.</summary>
    public static JsonObject ToMap(string crs, double latitude, double longitude) =>
        Run("toMap", new JsonObject { ["crs"] = crs, ["latitude"] = latitude, ["longitude"] = longitude });

    /// <summary>
    /// The IfcProjectedCRS, IfcMapConversion and IfcSite values that place a
    /// project origin at a place: <paramref name="trueNorth"/> in degrees
    /// counter-clockwise from the project's Y axis, <paramref name="unit"/> the
    /// project's length unit (m, mm, cm, ft, in).
    /// </summary>
    public static JsonObject MapConversion(string crs, double latitude, double longitude, double height = 0, double trueNorth = 0, string unit = "m") =>
        Run("mapConversion", new JsonObject
        {
            ["crs"] = crs, ["latitude"] = latitude, ["longitude"] = longitude,
            ["height"] = height, ["trueNorth"] = trueNorth, ["unit"] = unit,
        });
}

/// <summary>
/// Authoring on a model (docs/authoring.md). Each method creates instances
/// and returns their ids. Arguments are a <see cref="JsonNode"/> or any object
/// (an anonymous one: <c>new { Unit = "mm" }</c>), its names in camelCase.
/// Lengths in metres.
/// </summary>
public sealed class Author
{
    readonly Model model;
    bool ready;

    internal Author(Model m) => model = m;

    /// <summary>Runs any authoring operation.</summary>
    public JsonObject Run(string op, object? args = null)
    {
        if (!ready)
        {
            ready = true;
            var seed = Convert.ToHexString(System.Security.Cryptography.RandomNumberGenerator.GetBytes(16));
            var setup = new JsonObject { ["seed"] = seed, ["time"] = DateTimeOffset.UtcNow.ToUnixTimeSeconds() };
            Native.Text(Native.ifc_model_author_json(model.Handle, "setup", setup.ToJsonString()));
        }
        return (JsonObject)Native.Json(Native.ifc_model_author_json(model.Handle, op, Native.Args(args)))!;
    }

    /// <summary>Project, units, contexts, site, building and storeys: name, unit (m, mm, cm, ft, in), site, building, storeys [{name, elevation}].</summary>
    public JsonObject Project(object? args = null) => Run("project", args);
    /// <summary>A spatial element (storey, space...) part of parent.</summary>
    public JsonObject Spatial(object args) => Run("spatial", args);
    /// <summary>An extruded solid: profile ({rectangle: [x, y]}, {circle: r} or {polygon, holes}), depth, position, direction. Returns {item}.</summary>
    public JsonObject Extrusion(object args) => Run("extrusion", args);
    /// <summary>A triangle mesh (positions, indices) as a shape item. Returns {item}.</summary>
    public JsonObject Mesh(object args) => Run("mesh", args);
    /// <summary>A product (entity: IfcWall, IfcSlab...) with items, placement and container.</summary>
    public JsonObject Element(object args) => Run("element", args);
    /// <summary>An opening in host with items.</summary>
    public JsonObject Opening(object args) => Run("opening", args);
    /// <summary>Fills an opening with a door or a window.</summary>
    public JsonObject Fill(ulong opening, ulong element) => Run("fill", new JsonObject { ["opening"] = opening, ["element"] = element });
    /// <summary>Colours shape items: color [r, g, b] from 0 to 1, transparency.</summary>
    public JsonObject Color(object args) => Run("color", args);
    /// <summary>A property set: objects, name, properties (name to value).</summary>
    public JsonObject Properties(object args) => Run("properties", args);
    /// <summary>Georeferences the project: crs, latitude, longitude, height, trueNorth.</summary>
    public JsonObject Georeference(object args) => Run("georeference", args);

    // Geometry from primitives (docs/authoring.md#geometry-from-primitives).

    /// <summary>A block: size [x, y, z] from the origin, position.</summary>
    public JsonObject Box(object args) => Run("box", args);
    /// <summary>A cylinder: radius, height, base centred on the origin.</summary>
    public JsonObject Cylinder(object args) => Run("cylinder", args);
    /// <summary>A cone: radius, height, base centred on the origin.</summary>
    public JsonObject Cone(object args) => Run("cone", args);
    /// <summary>A sphere: radius, centred on the origin.</summary>
    public JsonObject Sphere(object args) => Run("sphere", args);
    /// <summary>A rectangular pyramid: size [x, y], height.</summary>
    public JsonObject Pyramid(object args) => Run("pyramid", args);
    /// <summary>A profile revolved about an axis {location, direction} of its plane by angle degrees.</summary>
    public JsonObject Revolution(object args) => Run("revolution", args);
    /// <summary>A profile swept along the curve path (IFC4 and later).</summary>
    public JsonObject Sweep(object args) => Run("sweep", args);
    /// <summary>A disk of radius (hollow with innerRadius) swept along the curve path.</summary>
    public JsonObject Pipe(object args) => Run("pipe", args);
    /// <summary>A polyline through points ([x, y] or [x, y, z]), closed.</summary>
    public JsonObject Polyline(object args) => Run("polyline", args);
    /// <summary>A circle of radius at center; an arc with start and end degrees.</summary>
    public JsonObject Circle(object args) => Run("circle", args);
    /// <summary>A NURBS curve: degree, points, knots, weights.</summary>
    public JsonObject NurbsCurve(object args) => Run("nurbsCurve", args);
    /// <summary>Curves joined end to start: segments.</summary>
    public JsonObject CompositeCurve(object args) => Run("compositeCurve", args);
    /// <summary>A NURBS surface: degree [u, v], rows of points, knotsU, knotsV, weights.</summary>
    public JsonObject NurbsSurface(object args) => Run("nurbsSurface", args);
    /// <summary>A faceted brep: faces [{outer, holes}], closed.</summary>
    public JsonObject Brep(object args) => Run("brep", args);
    /// <summary>A closed solid bounded by NURBS surfaces: faces.</summary>
    public JsonObject AdvancedBrep(object args) => Run("advancedBrep", args);
    /// <summary>A moved copy of item: scale, rotate {axis, angle, center}, translate.</summary>
    public JsonObject Transform(object args) => Run("transform", args);
    /// <summary>first op (difference, union, intersection) second.</summary>
    public JsonObject Boolean(object args) => Run("boolean", args);
    /// <summary>The half space on the side normal points to, from location.</summary>
    public JsonObject HalfSpace(object args) => Run("halfSpace", args);
    /// <summary>Cuts away what is on the normal's side of a plane through location.</summary>
    public JsonObject Clip(object args) => Run("clip", args);
    /// <summary>A mapped copy of items (or of map), moved like Transform.</summary>
    public JsonObject Instance(object args) => Run("instance", args);
    /// <summary>An item's mesh as a new item; a faceted brep with brep = true.</summary>
    public JsonObject Tessellate(ulong item, bool brep = false) => Run("tessellate", new JsonObject { ["item"] = item, ["brep"] = brep });
    /// <summary>An item's volume, area, bounds, centroid, closed, triangles.</summary>
    public JsonObject Measure(ulong item) => Run("measure", new JsonObject { ["item"] = item });
    /// <summary>An item's triangle mesh: positions, indices and the measures.</summary>
    public JsonObject ItemMesh(ulong item) => Run("itemMesh", new JsonObject { ["item"] = item });
}

/// <summary>A migrated model and the migration report (JSON and HTML).</summary>
/// <param name="Model">The migrated model.</param>
/// <param name="Report">The report: every change, and whether it loses information.</param>
/// <param name="Html">The report as a self-contained HTML page.</param>
public sealed record Migration(Model Model, JsonObject Report, string Html);

/// <summary>A federated model and the report of what was merged.</summary>
public sealed record Federation(Model Model, JsonObject Report);

/// <summary>
/// The EXPRESS schemas available to models: <c>&lt;dir&gt;/&lt;id&gt;.exp</c> files
/// (scripts/fetch-schemas.sh) or texts given with <see cref="AddText"/>.
/// A library and its models must be used by one thread at a time.
/// </summary>
public sealed class Schemas : IDisposable
{
    internal IntPtr Handle;

    /// <summary>A library reading <paramref name="directory"/> (may be null).</summary>
    public Schemas(string? directory = null)
    {
        Native.Init();
        Handle = Native.ifc_schemas_new(directory);
        if (Handle == IntPtr.Zero) throw Native.Error();
    }

    /// <summary>Also looks in <paramref name="directory"/>.</summary>
    public void AddDirectory(string directory) => Native.Check(Native.ifc_schemas_add_dir(Live, directory));

    /// <summary>Gives the EXPRESS text of registered schema <paramref name="id"/>.</summary>
    public void AddText(string id, string express)
    {
        var b = Encoding.UTF8.GetBytes(express);
        Native.Check(Native.ifc_schemas_add_text(Live, id, b, (nuint)b.Length));
    }

    internal IntPtr Live => Handle != IntPtr.Zero ? Handle : throw new ObjectDisposedException(nameof(Schemas));

    // Every device given stays referenced: the models opened with it keep calling it.
    readonly List<object> spills = new();

    /// <summary>
    /// Where the models opened or created from now on spill beyond their memory
    /// budget: a seekable, readable and writable stream (a file); null for
    /// temporary files (the default).
    /// </summary>
    public void SetSpill(Stream? device)
    {
        if (device is null)
        {
            Native.Check(Native.ifc_schemas_set_spill(Live, null, null, IntPtr.Zero));
            return;
        }
        if (!device.CanSeek || !device.CanRead || !device.CanWrite)
            throw new ArgumentException("the spill device must be seekable, readable and writable", nameof(device));
        Native.SpillWrite write = (_, offset, data, len) =>
        {
            try
            {
                var buf = new byte[(int)len];
                Marshal.Copy(data, buf, 0, buf.Length);
                lock (device)
                {
                    device.Seek((long)offset, SeekOrigin.Begin);
                    device.Write(buf, 0, buf.Length);
                }
                return 0;
            }
            catch
            {
                return -1;
            }
        };
        Native.SpillRead read = (_, offset, target, len) =>
        {
            try
            {
                var buf = new byte[(int)len];
                lock (device)
                {
                    device.Seek((long)offset, SeekOrigin.Begin);
                    device.ReadExactly(buf, 0, buf.Length);
                }
                Marshal.Copy(buf, 0, target, buf.Length);
                return 0;
            }
            catch
            {
                return -1;
            }
        };
        spills.Add((write, read, device));
        Native.Check(Native.ifc_schemas_set_spill(Live, write, read, IntPtr.Zero));
    }

    /// <inheritdoc/>
    public void Dispose()
    {
        if (Handle != IntPtr.Zero)
        {
            Native.ifc_schemas_free(Handle);
            Handle = IntPtr.Zero;
        }
        GC.SuppressFinalize(this);
    }

    /// <summary>Frees the library if not disposed.</summary>
    ~Schemas() => Dispose();
}

/// <summary>
/// An IFC population: <see cref="Open"/>, <see cref="FromBytes"/> or <see cref="New"/>.
/// Values are JSON nodes (see ifcforge.h): null for <c>$</c>, numbers, strings,
/// arrays, <c>{"ref": id}</c>, <c>{"enum": item}</c>, <c>{"type": ..., "value": ...}</c>.
/// </summary>
public sealed class Model : IDisposable
{
    IntPtr handle;
    readonly Schemas schemas;
    object? reader;

    Model(IntPtr h, Schemas s)
    {
        if (h == IntPtr.Zero) throw Native.Error();
        handle = h;
        schemas = s;
    }

    IntPtr H => handle != IntPtr.Zero ? handle : throw new ObjectDisposedException(nameof(Model));

    /// <summary>Opens STEP, ifcXML or ifcZIP. <paramref name="memoryBudget"/> in bytes (0: no limit).</summary>
    public static Model Open(string path, Schemas schemas, bool strict = false, ulong memoryBudget = 0, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        var h = Native.ifc_model_open(schemas.Live, path, strict ? 1 : 0, memoryBudget, cb, IntPtr.Zero);
        GC.KeepAlive(cb);
        return new Model(h, schemas);
    }

    /// <summary>
    /// Opens IFC5 (IFCX) files as layers of one model (IFC4.3): the first the
    /// weakest, a later one adding to and overriding the earlier ones.
    /// </summary>
    public static Model OpenLayers(IReadOnlyList<string> paths, Schemas schemas, bool strict = false, ulong memoryBudget = 0, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        // UTF-8 paths, freed after the call.
        var array = paths.Select(Marshal.StringToCoTaskMemUTF8).ToArray();
        try
        {
            var h = Native.ifc_model_open_layers(schemas.Live, array, (uint)array.Length, strict ? 1 : 0, memoryBudget, cb, IntPtr.Zero);
            GC.KeepAlive(cb);
            return new Model(h, schemas);
        }
        finally
        {
            foreach (var p in array) Marshal.FreeCoTaskMem(p);
        }
    }

    /// <summary>Opens a file held in memory.</summary>
    public static Model FromBytes(byte[] data, Schemas schemas, bool strict = false, ulong memoryBudget = 0, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        var h = Native.ifc_model_open_memory(schemas.Live, data, (nuint)data.Length, strict ? 1 : 0, memoryBudget, cb, IntPtr.Zero);
        GC.KeepAlive(cb);
        return new Model(h, schemas);
    }

    /// <summary>
    /// Opens a seekable stream (an archive entry, a network stream...), read a
    /// slice at a time while the model lives.
    /// </summary>
    public static Model FromStream(Stream stream, Schemas schemas, bool strict = false, ulong memoryBudget = 0, IfcProgress? progress = null)
    {
        if (!stream.CanSeek || !stream.CanRead)
            throw new ArgumentException("the stream must be seekable and readable", nameof(stream));
        Native.Read read = (_, offset, buf, len) =>
        {
            try
            {
                var tmp = new byte[(int)len];
                int n;
                lock (stream)
                {
                    stream.Seek((long)offset, SeekOrigin.Begin);
                    n = stream.ReadAtLeast(tmp, tmp.Length, throwOnEndOfStream: false);
                }
                Marshal.Copy(tmp, 0, buf, n);
                return n;
            }
            catch
            {
                return -1;
            }
        };
        var cb = Native.Wrap(progress);
        var h = Native.ifc_model_open_reader(schemas.Live, (ulong)stream.Length, read, IntPtr.Zero, strict ? 1 : 0, memoryBudget, cb, IntPtr.Zero);
        GC.KeepAlive(cb);
        return new Model(h, schemas) { reader = (read, stream) };
    }

    /// <summary>An empty model of <paramref name="schema"/> ("IFC4X3_ADD2", "IFC4"...).</summary>
    public static Model New(Schemas schemas, string schema, ulong memoryBudget = 0) =>
        new(Native.ifc_model_new(schemas.Live, schema, memoryBudget), schemas);

    /// <summary>Schema, format, number of instances, header and sections.</summary>
    public JsonObject Info => (JsonObject)Native.Json(Native.ifc_model_info_json(H))!;

    /// <summary>The schema name.</summary>
    public string Schema => (string)Info["schema"]!;

    /// <summary>Replaces the header: <c>[{"name": "FILE_NAME", "params": [...]}, ...]</c>.</summary>
    public void SetHeader(JsonArray records) => Native.Check(Native.ifc_model_set_header_json(H, records.ToJsonString()));

    /// <summary>Number of instances.</summary>
    public long Count
    {
        get
        {
            long n = Native.ifc_model_count(H);
            return n >= 0 ? n : throw Native.Error();
        }
    }

    /// <summary>Every instance id, in file order.</summary>
    public ulong[] Ids() => Native.Ids((o, c) => Native.ifc_model_ids(H, o, c));

    /// <summary>The instances of <paramref name="entity"/> (and its subtypes).</summary>
    public ulong[] InstancesOf(string entity, bool subtypes = true) =>
        Native.Ids((o, c) => Native.ifc_model_instances_of(H, entity, subtypes ? 1 : 0, o, c));

    /// <summary>Whether instance <paramref name="id"/> exists.</summary>
    public bool Contains(ulong id)
    {
        int r = Native.ifc_model_contains(H, id);
        return r >= 0 ? r == 1 : throw Native.Error();
    }

    /// <summary>The entity of an instance (<c>A+B</c> for a complex one).</summary>
    public string EntityName(ulong id) => Native.Text(Native.ifc_model_entity_name(H, id));

    /// <summary>Whether an instance is an <paramref name="entity"/> or a subtype.</summary>
    public bool IsKindOf(ulong id, string entity)
    {
        int r = Native.ifc_model_is_kind_of(H, id, entity);
        return r >= 0 ? r == 1 : throw Native.Error();
    }

    /// <summary>The attributes of an entity: name, entity, kind, index, type, optional.</summary>
    public JsonArray Attributes(string entity) => (JsonArray)Native.Json(Native.ifc_model_attributes_json(H, entity))!;

    /// <summary><c>{"id", "type", "attributes": {name: value}}</c>.</summary>
    public JsonObject Instance(ulong id) => (JsonObject)Native.Json(Native.ifc_model_instance_json(H, id))!;

    /// <summary>Any attribute: explicit, derived or inverse (<c>ENTITY.name</c> allowed).</summary>
    public JsonNode? Get(ulong id, string attribute) => Native.Json(Native.ifc_model_get_json(H, id, attribute));

    /// <summary>Sets an explicit attribute (null unsets it), checked against the schema.</summary>
    public void Set(ulong id, string attribute, JsonNode? value) =>
        Native.Check(Native.ifc_model_set_json(H, id, attribute, value?.ToJsonString() ?? "null"));

    /// <summary>Sets a string attribute.</summary>
    public void Set(ulong id, string attribute, string value) => Set(id, attribute, JsonValue.Create(value));

    /// <summary>Sets an integer attribute.</summary>
    public void Set(ulong id, string attribute, long value) => Set(id, attribute, JsonValue.Create(value));

    /// <summary>Sets a real attribute.</summary>
    public void Set(ulong id, string attribute, double value) => Set(id, attribute, JsonValue.Create(value));

    /// <summary>Unsets an attribute (<c>$</c>).</summary>
    public void Unset(ulong id, string attribute) => Native.Check(Native.ifc_model_unset(H, id, attribute));

    /// <summary>Creates an instance with the given attributes; returns its id.</summary>
    public ulong Create(string entity, JsonObject? attributes = null)
    {
        ulong id = Native.ifc_model_create_json(H, entity, attributes?.ToJsonString());
        return id != 0 ? id : throw Native.Error();
    }

    /// <summary>Deletes an instance and removes the references to it (attributes become $, aggregates lose the elements).</summary>
    public void Delete(ulong id) => Native.Check(Native.ifc_model_delete(H, id));

    /// <summary>Elements of an aggregate attribute (0 when unset).</summary>
    public long AggregateLength(ulong id, string attribute)
    {
        long n = Native.ifc_model_aggregate_len(H, id, attribute);
        return n >= 0 ? n : throw Native.Error();
    }

    /// <summary>Element <paramref name="index"/> (from 0) of an aggregate attribute.</summary>
    public JsonNode? AggregateGet(ulong id, string attribute, int index) =>
        Native.Json(Native.ifc_model_aggregate_get_json(H, id, attribute, (nuint)index));

    /// <summary>Appends an element, checked against the element type (size bounds are left to validation).</summary>
    public void AggregateAdd(ulong id, string attribute, JsonNode? value) =>
        Native.Check(Native.ifc_model_aggregate_add_json(H, id, attribute, value?.ToJsonString() ?? "null"));

    /// <summary>Inserts an element before <paramref name="index"/>.</summary>
    public void AggregateInsert(ulong id, string attribute, int index, JsonNode? value) =>
        Native.Check(Native.ifc_model_aggregate_insert_json(H, id, attribute, (nuint)index, value?.ToJsonString() ?? "null"));

    /// <summary>Replaces element <paramref name="index"/>.</summary>
    public void AggregateSet(ulong id, string attribute, int index, JsonNode? value) =>
        Native.Check(Native.ifc_model_aggregate_set_json(H, id, attribute, (nuint)index, value?.ToJsonString() ?? "null"));

    /// <summary>Removes element <paramref name="index"/>.</summary>
    public void AggregateRemove(ulong id, string attribute, int index) =>
        Native.Check(Native.ifc_model_aggregate_remove(H, id, attribute, (nuint)index));

    /// <summary>Whether every change is refused (SDAI read-only access).</summary>
    public bool ReadOnly
    {
        get => (bool)Info["read_only"]!;
        set => Native.Check(Native.ifc_model_set_read_only(H, value ? 1 : 0));
    }

    /// <summary>Starts a transaction, undone as a whole by <see cref="Rollback"/>.</summary>
    public void Begin() => Native.Check(Native.ifc_model_begin(H));

    /// <summary>Keeps the changes of the transaction.</summary>
    public void Commit() => Native.Check(Native.ifc_model_commit(H));

    /// <summary>Undoes every change of the transaction.</summary>
    public void Rollback() => Native.Check(Native.ifc_model_rollback(H));

    /// <summary>One instance alone: schema, WHERE rules, inverse cardinalities...</summary>
    public JsonObject ValidateInstance(ulong id, uint maxItems = 1000) =>
        (JsonObject)Native.Json(Native.ifc_model_validate_instance_json(H, id, maxItems))!;

    /// <summary>The schema: name, entities, types, global rules.</summary>
    public JsonObject SchemaInfo() => (JsonObject)Native.Json(Native.ifc_model_schema_json(H))!;

    /// <summary>An entity: supertypes, subtypes, abstract, attributes, rules.</summary>
    public JsonObject EntityInfo(string entity) => (JsonObject)Native.Json(Native.ifc_model_entity_info_json(H, entity))!;

    /// <summary>A defined type, enumeration or select.</summary>
    public JsonObject TypeInfo(string name) => (JsonObject)Native.Json(Native.ifc_model_type_info_json(H, name))!;

    /// <summary>Streams the model in <paramref name="format"/> to <paramref name="output"/>, a piece at a time.</summary>
    public void WriteTo(Stream output, IfcFormat format = IfcFormat.Step, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        Exception? failure = null;
        Native.Write write = (_, data, len) =>
        {
            try
            {
                var buf = new byte[(int)len];
                Marshal.Copy(data, buf, 0, buf.Length);
                output.Write(buf, 0, buf.Length);
                return 0;
            }
            catch (Exception e)
            {
                failure = e;
                return -1;
            }
        };
        int status = Native.ifc_model_write_to(H, (int)format, write, IntPtr.Zero, cb, IntPtr.Zero);
        GC.KeepAlive(write);
        GC.KeepAlive(cb);
        if (failure is not null) throw new IOException("writing the model failed", failure);
        Native.Check(status);
    }

    /// <summary>The instances referencing <paramref name="id"/> (through <paramref name="role"/>, <c>ENTITY.attribute</c>).</summary>
    public ulong[] UsedIn(ulong id, string role = "") => Native.Ids((o, c) => Native.ifc_model_used_in(H, id, role, o, c));

    /// <summary>
    /// The model migrated to another schema version ("IFC2X3", "IFC4",
    /// "IFC4X3" or a registry id), with the report of every change, saying
    /// what was lost (JSON, and HTML in <see cref="Migration.Html"/>). This
    /// model is unchanged. <paramref name="validate"/> also validates the
    /// result into the report.
    /// </summary>
    public Migration Migrate(string target, bool tables = true, ulong memoryBudget = 0, bool validate = false, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        var h = Native.ifc_model_migrate(H, schemas.Live, target, tables ? 1 : 0, memoryBudget, validate ? 1 : 0, cb, IntPtr.Zero, out var json, out var html);
        GC.KeepAlive(cb);
        if (h == IntPtr.Zero) throw Native.Error();
        var model = new Model(h, schemas);
        return new Migration(model, (JsonObject)Native.Json(json)!, Native.Text(html));
    }

    /// <summary>
    /// Models of one project merged into a new model, the first being the
    /// base (docs/federation.md). <paramref name="spatial"/>: "separate",
    /// "globalid" or "name"; <paramref name="elements"/>: "keep",
    /// "globalid", "position" or "shape"; <paramref name="tolerance"/> in metres;
    /// <paramref name="names"/> of the files, for the report. The models
    /// are unchanged.
    /// </summary>
    public static Federation Federate(IReadOnlyList<Model> models, string? spatial = null, string? elements = null, double? tolerance = null, IReadOnlyList<string>? names = null, ulong memoryBudget = 0, IfcProgress? progress = null)
    {
        if (models.Count == 0) throw new ArgumentException("no model to federate", nameof(models));
        var options = new JsonObject();
        if (spatial is not null) options["spatial"] = spatial;
        if (elements is not null) options["elements"] = elements;
        if (tolerance is not null) options["tolerance"] = tolerance;
        if (names is not null) options["names"] = new JsonArray(names.Select(n => (JsonNode?)JsonValue.Create(n)).ToArray());
        var handles = models.Select(m => m.H).ToArray();
        var cb = Native.Wrap(progress);
        var h = Native.ifc_model_federate(handles, (uint)handles.Length, models[0].schemas.Live, options.ToJsonString(), memoryBudget, cb, IntPtr.Zero, out var json);
        GC.KeepAlive(cb);
        GC.KeepAlive(models);
        if (h == IntPtr.Zero) throw Native.Error();
        return new Federation(new Model(h, models[0].schemas), (JsonObject)Native.Json(json)!);
    }

    /// <summary>The validation report: instances against the schema and, when <paramref name="rules"/>, every rule.</summary>
    public JsonObject Validate(bool rules = true, uint maxItems = 1000, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        var p = Native.ifc_model_validate_json(H, rules ? 1 : 0, maxItems, cb, IntPtr.Zero);
        GC.KeepAlive(cb);
        return (JsonObject)Native.Json(p)!;
    }

    /// <summary>
    /// The shapes of products (<paramref name="ids"/>, or every product):
    /// per product the placement (16 numbers by column) and the pieces,
    /// each with item, color [r, g, b, a] or null, texture (an
    /// IfcSurfaceTexture, see <see cref="Texture"/>) or null, positions
    /// [x, y, z, ...] in product coordinates (metres), uv [s, t, ...] when
    /// textured and indices [i, j, k, ...], and errors.
    /// </summary>
    public JsonArray Geometry(IEnumerable<ulong>? ids = null, GeometryOptions? options = null)
    {
        var list = ids is null ? [] : System.Linq.Enumerable.ToArray(ids);
        return (JsonArray)Native.Json(Native.ifc_model_geometry_json(H, list.Length == 0 ? null : list, (nuint)list.Length, GeometryOptions.Json(options)))!;
    }

    /// <summary>The image of a texture (an IfcSurfaceTexture id): PNG or JPEG bytes.</summary>
    public byte[] Texture(ulong texture, GeometryOptions? options = null)
    {
        Native.Check(Native.ifc_model_texture(H, texture, GeometryOptions.Json(options), out var data, out var len));
        try
        {
            var bytes = new byte[(int)len];
            Marshal.Copy(data, bytes, 0, (int)len);
            return bytes;
        }
        finally
        {
            Native.ifc_bytes_free(data, len);
        }
    }

    Author? author;

    /// <summary>Authoring operations on this model.</summary>
    public Author Author => author ??= new Author(this);

    internal IntPtr Handle => H;

    /// <summary>
    /// The shape of a product as one triangle mesh: positions [x, y, z, ...] in
    /// metres in the coordinates the options ask for, indices, closed, volume, area.
    /// </summary>
    public JsonObject Mesh(ulong product, GeometryOptions? options = null) =>
        (JsonObject)Native.Json(Native.ifc_model_mesh_json(H, product, GeometryOptions.Json(options)))!;

    /// <summary>Units, georeferencing (map conversion, CRS, offsets, rotation, scale), site and the frame of the results.</summary>
    public JsonObject Location(GeometryOptions? options = null) =>
        (JsonObject)Native.Json(Native.ifc_model_location_json(H, GeometryOptions.Json(options)))!;

    /// <summary>Every product's geometry as GLB or OBJ; progress stage "geometry" counts the products.</summary>
    public byte[] GeometryBytes(GeometryFormat format = GeometryFormat.Glb, GeometryOptions? options = null, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        int status = Native.ifc_model_geometry_write(H, (int)format, GeometryOptions.Json(options), out var data, out var len, cb, IntPtr.Zero);
        GC.KeepAlive(cb);
        Native.Check(status);
        try
        {
            var bytes = new byte[(int)len];
            Marshal.Copy(data, bytes, 0, (int)len);
            return bytes;
        }
        finally
        {
            Native.ifc_bytes_free(data, len);
        }
    }

    /// <summary>
    /// Calls <paramref name="onShape"/> with each product's shape as it is
    /// meshed, one product at a time: one engine serves the whole model and
    /// only one product is held at a time.
    /// </summary>
    public void StreamGeometry(Action<GeometryShape> onShape, GeometryOptions? options = null, IfcProgress? progress = null)
    {
        var parser = new GeometryParser(onShape);
        var cb = Native.Wrap(progress);
        Exception? failure = null;
        Native.Write write = (_, data, len) =>
        {
            try
            {
                var chunk = new byte[(int)len];
                Marshal.Copy(data, chunk, 0, chunk.Length);
                parser.Push(chunk);
                return 0;
            }
            catch (Exception e)
            {
                failure = e;
                return -1;
            }
        };
        int status = Native.ifc_model_geometry_stream(H, GeometryOptions.Json(options), write, IntPtr.Zero, cb, IntPtr.Zero);
        GC.KeepAlive(write);
        GC.KeepAlive(cb);
        if (failure is not null) System.Runtime.ExceptionServices.ExceptionDispatchInfo.Throw(failure);
        Native.Check(status);
        parser.End();
    }

    /// <summary>Streams every product's geometry to <paramref name="output"/>.</summary>
    public void WriteGeometryTo(Stream output, GeometryFormat format = GeometryFormat.Glb, GeometryOptions? options = null, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        Exception? failure = null;
        Native.Write write = (_, data, len) =>
        {
            try
            {
                var buf = new byte[(int)len];
                Marshal.Copy(data, buf, 0, buf.Length);
                output.Write(buf, 0, buf.Length);
                return 0;
            }
            catch (Exception e)
            {
                failure = e;
                return -1;
            }
        };
        int status = Native.ifc_model_geometry_write_to(H, (int)format, GeometryOptions.Json(options), write, IntPtr.Zero, cb, IntPtr.Zero);
        GC.KeepAlive(write);
        GC.KeepAlive(cb);
        if (failure is not null) throw new IOException("writing the geometry failed", failure);
        Native.Check(status);
    }

    /// <summary>The model in <paramref name="format"/>.</summary>
    public byte[] ToBytes(IfcFormat format = IfcFormat.Step)
    {
        Native.Check(Native.ifc_model_write(H, (int)format, out var data, out var len));
        try
        {
            var bytes = new byte[(int)len];
            Marshal.Copy(data, bytes, 0, (int)len);
            return bytes;
        }
        finally
        {
            Native.ifc_bytes_free(data, len);
        }
    }

    /// <summary>Writes the model; the extension gives the format (.ifc, .ifcXML, .ifcZIP).</summary>
    public void Save(string path, IfcProgress? progress = null)
    {
        var cb = Native.Wrap(progress);
        int status = Native.ifc_model_save(H, path, cb, IntPtr.Zero);
        GC.KeepAlive(cb);
        Native.Check(status);
    }

    /// <inheritdoc/>
    public void Dispose()
    {
        if (handle != IntPtr.Zero)
        {
            Native.ifc_model_free(handle);
            handle = IntPtr.Zero;
        }
        GC.KeepAlive(schemas);
        GC.KeepAlive(reader);
        reader = null;
        GC.SuppressFinalize(this);
    }

    /// <summary>Frees the model if not disposed.</summary>
    ~Model() => Dispose();
}
