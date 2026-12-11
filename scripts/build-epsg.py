#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
# Copyright (C) 2026 Dino Pierro and ifcforge contributors
"""Builds the EPSG tables of ifcforge-crs (crates/ifcforge-crs/data/*.tsv)
from the EPSG Geodetic Parameter Dataset as PROJ distributes it (proj.db,
taken from a pinned pyproj wheel, checked by SHA-256).

The EPSG Dataset is owned by IOGP and used under its terms of use
(https://epsg.org/terms-of-use.html). Parameter values are only converted
to other units with the conversion factors of the dataset's own unit table
(sexagesimal DMS to decimal degrees included), as those terms permit.

Usage: scripts/build-epsg.py [proj.db]
Without an argument the wheel is downloaded into a temporary folder.

       scripts/build-epsg.py --reference DIR
writes DIR/proj.tsv and DIR/helmert.tsv: points projected and transformed by
PROJ (needs pyproj), for IFCFORGE_PROJ_REFERENCE and
IFCFORGE_HELMERT_REFERENCE of crates/ifcforge-crs/tests/proj.rs.
"""

import hashlib
import os
import sqlite3
import sys
import tempfile
import urllib.request
import zipfile
from decimal import Decimal

WHEEL = (
    "https://files.pythonhosted.org/packages/5f/ed/035354de8fbc1c1350f5b7f66361995f187d89675622eb63016bf7261dd5/"
    "pyproj-3.8.0-cp312-cp312-manylinux_2_28_x86_64.whl"
)
WHEEL_SHA256 = "6b34cec6bdd66b721980c003cc2a0fce0cab7949444ad037fc2a7ecb6f3b996c"
MEMBER = "pyproj/proj_dir/share/proj/proj.db"

OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "ifcforge-crs", "data")

# Helmert methods kept: geocentric translations, position vector, coordinate
# frame, Molodensky-Badekas (both conventions).
HELMERT = {"9603", "9606", "9607", "9636", "1063"}


def fetch(tmp):
    path = os.path.join(tmp, "pyproj.whl")
    print(f"downloading {WHEEL}", file=sys.stderr)
    with urllib.request.urlopen(WHEEL) as r, open(path, "wb") as f:
        f.write(r.read())
    digest = hashlib.sha256(open(path, "rb").read()).hexdigest()
    if digest != WHEEL_SHA256:
        sys.exit(f"SHA-256 mismatch: {digest}")
    with zipfile.ZipFile(path) as z:
        z.extract(MEMBER, tmp)
    return os.path.join(tmp, MEMBER)


def num(v):
    """A number as text, to 15 significant digits (the noise of unit
    conversions in the last bits goes)."""
    if v is None:
        return ""
    v = float(f"{float(v):.15g}")
    if v == int(v) and abs(v) < 1e15:
        return str(int(v))
    return repr(v)


def clean(s):
    return (s or "").replace("\t", " ").replace("\n", " ").strip()


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--reference":
        return reference(sys.argv[2])
    with tempfile.TemporaryDirectory() as tmp:
        db = sys.argv[1] if len(sys.argv) > 1 else fetch(tmp)
        build(sqlite3.connect(db))


def build(c):
    meta = dict(c.execute("select key, value from metadata"))
    version = f"EPSG Dataset {meta['EPSG.VERSION']} ({meta['EPSG.DATE']}), from PROJ {meta['PROJ.VERSION']} (pyproj 3.8.0)"
    units = {
        str(code): (typ, factor)
        for code, typ, factor in c.execute(
            "select code, type, conv_factor from unit_of_measure where auth_name='EPSG'"
        )
    }

    def convert(value, uom):
        """A parameter value in degrees, metres or unity."""
        if value is None:
            return None
        uom = str(uom)
        if uom == "9110":  # sexagesimal DMS: DDD.MMSSsss
            d = Decimal(repr(float(value)))
            sign = -1 if d < 0 else 1
            d = abs(d)
            deg = int(d)
            rest = (d - deg) * 100
            minutes = int(rest)
            seconds = (rest - minutes) * 100
            return sign * float(deg + Decimal(minutes) / 60 + seconds / 3600)
        if uom in ("9102", "9122"):  # degrees already
            return float(value)
        typ, factor = units.get(uom, ("", None))
        if factor is None:
            return float(value)
        if typ == "angle":
            return float(value) * factor / units["9102"][1]
        return float(value) * factor

    # Areas of use: the first usage of each object.
    areas = {}
    for table, code, s, n, w, e, name in c.execute(
        """select u.object_table_name, u.object_code, x.south_lat, x.north_lat, x.west_lon, x.east_lon, x.name
           from usage u join extent x on x.auth_name = u.extent_auth_name and x.code = u.extent_code
           where u.object_auth_name = 'EPSG' order by u.code"""
    ):
        areas.setdefault((table, str(code)), f"{num(s)} {num(w)} {num(n)} {num(e)}\t{clean(name)}")

    axes = {}
    for cs, orient, factor, typ in c.execute(
        """select a.coordinate_system_code, a.orientation, u.conv_factor, u.type from axis a
           join unit_of_measure u on u.auth_name = a.uom_auth_name and u.code = a.uom_code
           where a.coordinate_system_auth_name = 'EPSG' order by a.coordinate_system_code, a.coordinate_system_order"""
    ):
        # Unit factors keep every digit (feet are 1200/3937 exactly).
        axes.setdefault(str(cs), []).append(f"{clean(orient).replace(' ', '_')}:{'' if factor is None else repr(float(factor))}")

    rows = []

    def crs(table, kind, sql):
        for r in c.execute(sql):
            code, name, deprecated, ref, cs, method, params = r
            area = areas.get((table, str(code)), "\t")
            rows.append(
                (int(code), kind, str(deprecated), clean(name), ref or "", method or "", params or "",
                 ",".join(axes.get(str(cs), [])), area)
            )

    geodetic_kind = {"geographic 2D": "G", "geographic 3D": "H", "geocentric": "X"}
    for t, k in geodetic_kind.items():
        crs("geodetic_crs", k, f"""select code, name, deprecated, datum_code, coordinate_system_code, '', ''
            from geodetic_crs where auth_name='EPSG' and type='{t}'""")
    crs("vertical_crs", "V", """select code, name, deprecated, datum_code, coordinate_system_code, '', ''
        from vertical_crs where auth_name='EPSG'""")
    crs("compound_crs", "C", """select code, name, deprecated, horiz_crs_code || '+' || vertical_crs_code, '', '', ''
        from compound_crs where auth_name='EPSG'""")
    crs("engineering_crs", "E", """select code, name, deprecated, datum_code, coordinate_system_code, '', ''
        from engineering_crs where auth_name='EPSG'""")

    # Projected: the conversion's method and parameters.
    conv = {}
    cols = ", ".join(f"param{i}_code, param{i}_value, param{i}_uom_code" for i in range(1, 8))
    for r in c.execute(f"select code, method_code, {cols} from conversion_table where auth_name='EPSG'"):
        params = []
        for i in range(7):
            pc, pv, pu = r[2 + 3 * i: 5 + 3 * i]
            if pc is not None and pv is not None:
                params.append(f"{pc}={num(convert(pv, pu))}")
        conv[str(r[0])] = (r[1], ";".join(params))
    for code, name, deprecated, base, cs, conv_code in c.execute(
        """select code, name, deprecated, geodetic_crs_code, coordinate_system_code, conversion_code
           from projected_crs where auth_name='EPSG' and conversion_auth_name='EPSG'"""
    ):
        method, params = conv.get(str(conv_code), ("", ""))
        rows.append(
            (int(code), "P", str(deprecated), clean(name), base, method, params,
             ",".join(axes.get(str(cs), [])), areas.get(("projected_crs", str(code)), "\t"))
        )
    rows.sort()

    datums = []
    for code, name, deprecated, a, invf, b, pm, pm_uom, epoch, ensemble in c.execute(
        """select d.code, d.name, d.deprecated, e.semi_major_axis * ue.conv_factor, e.inv_flattening,
                  e.semi_minor_axis * ue.conv_factor, p.longitude, p.uom_code, d.frame_reference_epoch, d.ensemble_accuracy
           from geodetic_datum d
           join ellipsoid e on e.auth_name = d.ellipsoid_auth_name and e.code = d.ellipsoid_code
           join unit_of_measure ue on ue.auth_name = e.uom_auth_name and ue.code = e.uom_code
           join prime_meridian p on p.auth_name = d.prime_meridian_auth_name and p.code = d.prime_meridian_code
           where d.auth_name = 'EPSG'"""
    ):
        if invf is None:
            invf = 0.0 if b is None or b == a else a / (a - b)
        kind = "N" if ensemble is not None else ("D" if epoch is not None else "G")
        datums.append((int(code), kind, str(deprecated), clean(name), num(a), num(invf), num(convert(pm, pm_uom))))
    for code, name, deprecated, ensemble in c.execute(
        "select code, name, deprecated, ensemble_accuracy from vertical_datum where auth_name='EPSG'"
    ):
        datums.append((int(code), "W" if ensemble is not None else "V", str(deprecated), clean(name), "", "", ""))
    for code, name, deprecated in c.execute(
        "select code, name, deprecated from engineering_datum where auth_name='EPSG'"
    ):
        datums.append((int(code), "E", str(deprecated), clean(name), "", "", ""))
    datums.sort()

    # Transformations EPSG has replaced by a newer one between the same CRS.
    superseded = {
        str(code)
        for (code,) in c.execute(
            """select superseded_code from supersession where superseded_table_name = 'helmert_transformation'
               and superseded_auth_name = 'EPSG' and same_source_target_crs = 1"""
        )
    }
    helmert = []
    for r in c.execute(
        """select code, source_crs_code, method_code, accuracy, tx, ty, tz, translation_uom_code,
                  rx, ry, rz, rotation_uom_code, scale_difference, scale_difference_uom_code,
                  px, py, pz, pivot_uom_code, name
           from helmert_transformation_table
           where auth_name='EPSG' and deprecated=0 and target_crs_auth_name='EPSG' and target_crs_code='4326'"""
    ):
        code, src, method, acc = r[:4]
        if str(method) not in HELMERT or str(code) in superseded:
            continue
        t = [convert(v, r[7]) for v in r[4:7]]
        # Rotations in arc-seconds, scale difference in parts per million.
        rot = [(convert(v, r[11]) or 0.0) * 3600.0 if v is not None else 0.0 for v in r[8:11]]
        ds = (convert(r[12], r[13]) or 0.0) * 1e6 if r[12] is not None else 0.0
        pivot = [convert(v, r[17]) if v is not None else 0.0 for v in r[14:17]]
        name = clean(r[18])
        area = areas.get(("helmert_transformation", str(code)), "\t").split("\t")[0]
        helmert.append(
            (int(code), src, method, num(acc), *[num(x) for x in t], *[num(x) for x in rot], num(ds),
             *[num(x) for x in pivot], area, name)
        )
    helmert.sort()

    os.makedirs(OUT, exist_ok=True)
    notice = (
        f"# {version}.\n"
        "# The EPSG Dataset is owned by IOGP (International Association of Oil & Gas Producers)\n"
        "# and used under its terms of use: https://epsg.org/terms-of-use.html\n"
        "# Written by scripts/build-epsg.py; do not edit.\n"
    )
    write(
        "crs.tsv",
        notice
        + "# code\tkind\tdeprecated\tname\tref\tmethod\tparameters\taxes\textent\tarea of use\n"
        + "# kind: P projected, G geographic 2D, H geographic 3D, X geocentric, V vertical, C compound, E engineering.\n"
        + "# ref: the base geographic CRS (P), the datum (G H X V E), horizontal+vertical CRS (C).\n"
        + "# parameters: EPSG parameter code=value, in degrees, metres or unity.\n"
        + "# axes: orientation:unit factor (to metres or radians). extent: south west north east (degrees).\n",
        rows,
    )
    write(
        "datum.tsv",
        notice
        + "# code\tkind\tdeprecated\tname\tsemi-major axis (m)\tinverse flattening\tprime meridian (degrees)\n"
        + "# kind: G geodetic frame, D dynamic geodetic frame, N geodetic ensemble, V vertical frame,\n"
        + "# W vertical ensemble, E engineering.\n",
        datums,
    )
    write(
        "helmert.tsv",
        notice
        + "# Transformations to WGS 84 (EPSG:4326) by Helmert methods, current and not superseded.\n"
        + "# code\tsource CRS\tmethod\taccuracy (m)\ttx\tty\ttz (m)\trx\try\trz (arc-seconds)\tscale (ppm)\tpx\tpy\tpz (pivot, m)\textent\tname\n",
        helmert,
    )


def write(name, header, rows):
    path = os.path.join(OUT, name)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(header)
        for r in rows:
            f.write("\t".join(str(x) for x in r) + "\n")
    print(f"{name}: {len(rows)} rows, {os.path.getsize(path)} bytes", file=sys.stderr)


def reference(out):
    """Points of every projected CRS (five per area of use) and of every
    Helmert transformation (the middle of its area), as PROJ gives them."""
    import warnings

    warnings.filterwarnings("ignore")
    from pyproj import CRS, Transformer

    os.makedirs(out, exist_ok=True)
    degree = ("degree", "degree (supplier to define representation)")
    with open(os.path.join(OUT, "crs.tsv")) as f, open(os.path.join(out, "proj.tsv"), "w") as o:
        o.write(f"# Projected by PROJ {__import__('pyproj').proj_version_str}: code, method, lat, lon (base CRS), x, y (CRS unit)\n")
        for line in f:
            p = line.rstrip("\n").split("\t")
            if line.startswith("#") or p[1] != "P" or p[2] == "1" or not p[8]:
                continue
            s_, w, n, e = (float(v) for v in p[8].split(" "))
            try:
                crs = CRS.from_epsg(int(p[0]))
                geo = crs.geodetic_crs
                if geo.axis_info[0].unit_name not in degree or geo.prime_meridian.unit_name != "degree":
                    continue
                pm = geo.prime_meridian.longitude
                t = Transformer.from_crs(geo, crs, always_xy=True)
            except Exception:
                continue
            if w > e:
                e += 360
            for fy, fx in ((0.5, 0.5), (0.2, 0.2), (0.8, 0.8), (0.2, 0.8), (0.8, 0.2)):
                lat, lon = s_ + (n - s_) * fy, w + (e - w) * fx
                if lon > 180:
                    lon -= 360
                x, y = t.transform(lon - pm, lat)
                if x == x and abs(x) != float("inf"):
                    o.write(f"{p[0]}\t{p[5]}\t{lat!r}\t{lon - pm!r}\t{x!r}\t{y!r}\n")
    with open(os.path.join(OUT, "helmert.tsv")) as f, open(os.path.join(out, "helmert.tsv"), "w") as o:
        o.write("# Transformed by PROJ: transformation, source CRS, lat, lon, WGS 84 lat, lon\n")
        for line in f:
            if line.startswith("#"):
                continue
            p = line.rstrip("\n").split("\t")
            if not p[14]:
                continue
            s_, w, n, e = (float(v) for v in p[14].split(" "))
            if w > e:
                e += 360
            lat, lon = (s_ + n) / 2, (w + e) / 2
            if lon > 180:
                lon -= 360
            try:
                src = CRS.from_epsg(int(p[1]))
                if src.axis_info[0].unit_name != "degree" or src.prime_meridian.longitude != 0:
                    continue
                t = Transformer.from_pipeline(f"urn:ogc:def:coordinateOperation:EPSG::{p[0]}")
                la, lo = t.transform(lat, lon)
            except Exception:
                continue
            if la == la and abs(la) != float("inf"):
                o.write(f"{p[0]}\t{p[1]}\t{lat!r}\t{lon!r}\t{la!r}\t{lo!r}\n")


if __name__ == "__main__":
    main()
