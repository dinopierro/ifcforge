# Coordinate reference systems and georeferencing

`ifcforge-crs` knows the coordinate reference systems of the **EPSG Geodetic Parameter Dataset** and converts between latitude/longitude and map coordinates. It answers the questions that come up when a model is placed on the Earth or when its placement is checked:

- which EPSG codes can be used at a place, given its latitude and longitude;
- where a model is (WGS 84 latitude and longitude), given its CRS and the map coordinates of its origin;
- which `IfcMapConversion` places a model's origin at a site, with the right scale and rotation;
- what an EPSG code is: its kind, datum, ellipsoid, projection, units and area of use.

It is written from scratch in Rust, needs no other library and no files at run time, and runs wherever the rest of ifcforge runs, WebAssembly included. The buildingSMART rules on coordinate reference systems (`GRF004`, `GRF005`, `GRF007`) use it.

## The console

```bash
ifcforge crs info EPSG:25832
ifcforge crs find 45.0703 7.6869
ifcforge crs to-latlon EPSG:3003 1396659.856 4991618.230
ifcforge crs to-map EPSG:25832 45.0703 7.6869
ifcforge crs map-conversion EPSG:7415 52.3731 4.8922 --height 2.5 --true-north 12 --unit mm
```

A CRS is given as `EPSG:<code>`, as a URN (`urn:ogc:def:crs:EPSG::25832`), as an OGC URL (`http://www.opengis.net/def/crs/EPSG/0/25832`), or by its exact EPSG name (`ETRS89 / UTM zone 32N`). Latitudes and longitudes are WGS 84, in decimal degrees, east and north positive.

- `info` prints the kind of the CRS, its base CRS and datum, the ellipsoid, the projection method and its parameters, the unit, the axes, the area of use, and the transformation to WGS 84 it is converted with.
- `find` lists the projected CRS whose area of use holds the place, the most local first, and the WGS 84 / UTM zone of the place. Metric CRS only, unless `--all-units`; `--limit` sets how many are printed (20).
- `to-latlon` converts map coordinates (easting and northing, in the CRS's unit) to WGS 84, and prints the datum transformation used, the meridian convergence and the point scale factor of the projection.
- `to-map` converts WGS 84 latitude and longitude to map coordinates.
- `map-conversion` writes the attributes of the `IfcProjectedCRS`, the `IfcMapConversion` and the `IfcSite` (reference latitude, longitude and elevation) that place the origin of a project at a site:

```
IfcProjectedCRS
  Name               'EPSG:7415'
  Description        'Amersfoort / RD New + NAP height'
  GeodeticDatum      'EPSG:6289'
  VerticalDatum      'EPSG:5109'
IfcMapConversion
  Eastings           121290.5143
  Northings          487362.2768
  OrthogonalHeight   2.5
  XAxisAbscissa      0.976703995639
  XAxisOrdinate      -0.214591017760
  Scale              0.001
IfcSite
  RefLatitude        (52, 22, 23, 160000)
  RefLongitude       (4, 53, 31, 920000)
  RefElevation       2.5
```

`--height` is the height of the origin above the vertical datum (metres), `--true-north` the angle of true north from the project's Y axis, counter-clockwise positive (as the `TrueNorth` of the model's context), and `--unit` the project's length unit (`m`, `mm`, `cm`, `ft`, `in`, or metres per unit).

## From Rust

```rust
use ifcforge_crs::{candidates, crs, from_wgs84, lookup, map_conversion, site_of, to_wgs84, Site};

let c = lookup("EPSG:25832").unwrap();
let (e, n, _) = from_wgs84(&c, 45.0703, 7.6869)?;    // map coordinates
let w = to_wgs84(&c, e, n)?;                          // back to WGS 84
let here = candidates(45.0703, 7.6869, true);         // CRS usable at the place
let site = Site { lat: 45.0703, lon: 7.6869, height: 239.0, true_north: [0.0, 1.0] };
let mc = map_conversion(&c, &site, 0.001)?;           // project in millimetres
let (back, _) = site_of(&c, &mc)?;                    // the site again
```

`Projection` gives the projection of a CRS on its own (latitude and longitude on the CRS's own geographic CRS), `datum` the Helmert transformations, `grid` the meridian convergence and point scale factor at a place, `to_compound` and `from_compound` IFC's compound plane angles.

## From Python, .NET, JavaScript and C

The same functions are in every binding: `crs_info`, `crs_find`, `crs_to_latlon`, `crs_to_map`, `crs_map_conversion` in Python, `ifc.crs.*` in JavaScript, the `Crs` class in .NET, and `ifc_crs_json(op, args)` in C. To write the georeferencing into a model, `georeference` does it in one call. See [authoring](authoring.md#coordinate-reference-systems).

```python
ifcforge.crs_find(45.0703, 7.6869)["utm"]["id"]          # 'EPSG:32632'
ifcforge.crs_to_map("EPSG:25832", 45.0703, 7.6869)        # easting, northing, convergence, scale factor
ifcforge.crs_map_conversion("EPSG:25832", 45.0703, 7.6869, height=239, unit="mm")
```

## How it computes

- **Projections.** The methods of IOGP Guidance Note 7-2: Transverse Mercator (by the Krüger series to the sixth order, as PROJ, so accurate far from the central meridian), and South Orientated; Lambert Conic Conformal (1SP, 2SP, variant B, Belgium, Michigan, West Orientated); Mercator (variants A and B, and Pseudo Mercator); Oblique Stereographic; Polar Stereographic (variants A, B and C); Hotine Oblique Mercator (variants A and B); Lambert Azimuthal Equal Area (and spherical); Albers Equal Area; Cassini-Soldner; Krovak (and North Orientated); Colombia Urban. They cover 5,307 of the 5,346 current projected CRS of the dataset (5,662 of 5,708 with the deprecated ones). Inverses whose formulas are truncated series (Cassini-Soldner, Colombia Urban) are refined until they give the forward back exactly.
- **Axes.** Map coordinates are the pair (east or west axis, north or south axis) in the CRS's unit, each with the sign of its axis, whatever the order of the axes in the CRS.
- **Datums.** Latitude and longitude are carried between a CRS's datum and WGS 84 by the Helmert transformations of the dataset (geocentric translations, position vector, coordinate frame, Molodensky-Badekas): the one PROJ would choose without grid files (inside its area of use, then the most accurate, the widest area, the latest version). Transformations EPSG has superseded are left out. Grid-based transformations (NTv2, geoid models) are not included: where a datum has only those, the coordinates are taken as WGS 84 and the result says so (`transformed: false`). WGS 84 and its realisations need no transformation.
- **Places.** The area of use of a CRS is the rectangle of latitudes and longitudes the dataset gives. Near a border, `find` also lists the grids of the neighbouring country (a French grid in Turin): choose the one of the country of the site.

## Verification

- Every projected CRS of the dataset with a supported method, five points across its area of use (26,000 points of 5,213 CRS), projected and inverted against PROJ 9.3: all within 0.2 mm. A sample of them is a test (`crates/ifcforge-crs/tests/proj.rs`); `scripts/build-epsg.py --reference` writes the full set, which the test reads from `IFCFORGE_PROJ_REFERENCE`.
- The one exception is the Belgian variant of Lambert Conic Conformal (EPSG:31300): ifcforge applies the 29.2985″ the method defines and gives EPSG's own worked example to the millimetre; PROJ 9.3 leaves the angle out (about 750 m apart).
- Every Helmert transformation to WGS 84 (726), forward and reverse, against PROJ: within 0.1 mm.
- Conversions to map coordinates of Turin, Amsterdam, Zurich, London, Frankfurt and Atlanta (US survey feet), against PROJ, to the millimetre; `IfcMapConversion` and back to the site, exactly.

## The EPSG Dataset

The tables in `crates/ifcforge-crs/data` are a subset of the EPSG Geodetic Parameter Dataset, version v12.029 (2025-10-02), owned by **IOGP** and used under the [EPSG terms of use](https://epsg.org/terms-of-use.html), which apply to anyone who receives them (see [NOTICE.md](../crates/ifcforge-crs/NOTICE.md)). They are written by `scripts/build-epsg.py` from the copy of the dataset that PROJ distributes (`proj.db` in pyproj 3.8.0, downloaded from PyPI and checked by its SHA-256). The only change to values is a conversion of units with the factors of the dataset's own unit table, which the terms of use permit. The tables take 1.4 MB, built into the library.
