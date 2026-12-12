# Geometry

The geometry engine (`ifcforge-geometry`) turns every product of an IFC model into triangles. It cuts openings and places the result in the real-world coordinates of the project when the file is georeferenced. It is written from scratch in Rust, needs no other library, and runs anywhere the rest of ifcforge runs, including WebAssembly. You can use it from the console (`ifcforge geometry`), the C API, Python, .NET and JavaScript.

## Coordinates and georeferencing

All results are in metres and radians, in double precision, whatever units the file uses.

When the file is georeferenced (`IfcMapConversion`, `IfcMapConversionScaled` and `IfcRigidOperation` of IFC4.3, or the property sets `ePset_MapConversion` and `ePset_ProjectedCRS` that IFC2x3 files use), results are in **map coordinates** of the projected CRS (eastings, northings, orthogonal height). This is the default, `coordinates = "map"`. Every product is moved through:

1. its local placement, to the world coordinate system of the project;
2. the inverse of the world coordinate system of the geometric context;
3. the conversion to the map: scale (`Scale`, and `FactorX`/`FactorY`/`FactorZ` when scaled), rotation anticlockwise by `atan2(XAxisOrdinate, XAxisAbscissa)`, translation by `Eastings`, `Northings` and `OrthogonalHeight`.

For files without a map conversion, or with `coordinates = "project"`, results are in project coordinates.

`location()` (`--info` in the console) tells you what was found:

- the units;
- the method and its source instance;
- the CRS: name, description, geodetic and vertical datum, map projection, zone, map unit, and WKT when given;
- the offsets, rotation and scale, and the full transformation;
- the site's reference latitude, longitude and elevation;
- the true north;
- notes on anything unusual, for example a map unit other than the length unit, or a missing CRS.

Map coordinates are large numbers (UTM eastings reach 800,000 m). The GLB output therefore subtracts a rounded origin, kept in the root node, so 32-bit positions lose no precision. See [Outputs](#outputs).

## What is read

The engine reads the body of each product. It prefers the representation with identifier `Body`, then `Facetation` and `Body-FallBack`, then any solid representation. Mapped items (`IfcMappedItem`, used for types) are expanded.

| Kind | Entities |
|---|---|
| Swept solids | `IfcExtrudedAreaSolid` (also tapered), `IfcRevolvedAreaSolid` (also tapered), `IfcSurfaceCurveSweptAreaSolid`, `IfcFixedReferenceSweptAreaSolid`, `IfcDirectrixCurveSweptAreaSolid`, `IfcDirectrixDerivedReferenceSweptAreaSolid`, `IfcSweptDiskSolid`, `IfcSweptDiskSolidPolygonal` (corners rounded with the fillet radius) |
| Sections | `IfcSectionedSolidHorizontal` and `IfcSectionedSurface` (sections interpolated along the directrix), `IfcSectionedSpine` (sections joined by straight lofts) |
| Boundary representations | `IfcFacetedBrep` (also with voids), `IfcAdvancedBrep` (also with voids): planes, cylinders, cones, spheres, tori, B-spline surfaces (also rational), surfaces of extrusion and revolution, trimmed surfaces; edges on any curve, on surface curves (`IfcSurfaceCurve`, `IfcIntersectionCurve`, `IfcSeamCurve`), on curves in the parameter space of a surface (`IfcPcurve`, `IfcCompositeCurveOnSurface`), and subedges; vertices on curves and surfaces (`IfcPointOnCurve`, `IfcPointOnSurface`) |
| Tessellations | `IfcTriangulatedFaceSet`, `IfcTriangulatedIrregularNetwork`, `IfcPolygonalFaceSet` (with voids); colours by face (`IfcIndexedColourMap`) |
| Surfaces | `IfcShellBasedSurfaceModel`, `IfcFaceBasedSurfaceModel`, `IfcConnectedFaceSet`, `IfcFace`, the surfaces of an `IfcGeometricSet`, and surfaces as items: `IfcRectangularTrimmedSurface`, `IfcCurveBoundedPlane`, `IfcCurveBoundedSurface` (also with an implicit outer boundary), and every bounded surface above |
| Constructive solid geometry | `IfcBooleanResult` and `IfcBooleanClippingResult` (union, difference, intersection), `IfcHalfSpaceSolid` (also boxed; bounded by a plane, a cylinder, a sphere or a torus), `IfcPolygonalBoundedHalfSpace`, `IfcCsgSolid`, `IfcBlock`, `IfcRectangularPyramid`, `IfcRightCircularCylinder`, `IfcRightCircularCone`, `IfcSphere` |
| Profiles | arbitrary closed (with voids), open and centre line profiles, `IfcOpenCrossProfileDef`, derived (also mirrored), composite, rectangle (hollow, rounded), circle (hollow), ellipse, trapezium, I (also asymmetric), L, T, U, C, Z, with fillets and their IFC2x3 names, and the IFC2x3 crane rails (types A and F, as drawn in the standard) |
| Curves | lines, polylines, indexed poly curves (with arcs), circles, ellipses, trimmed curves (by parameter or point), composite curves, B-spline curves (also rational) and IFC2x3 Bézier curves (pieces sharing their ends), offset curves (2D and 3D) |
| Alignments (IFC4.3) | `IfcCompositeCurve` of `IfcCurveSegment` on `IfcLine`, `IfcCircle`, `IfcClothoid`, `IfcSecondOrderPolynomialSpiral`, `IfcThirdOrderPolynomialSpiral`, `IfcSeventhOrderPolynomialSpiral`, `IfcSineSpiral`, `IfcCosineSpiral` and `IfcPolynomialCurve` (the curves behind lines, arcs, clothoids, cubic, Bloss, Helmert and Viennese bends, sine and cosine curves, and parabolic arcs); `IfcGradientCurve` (elevation by horizontal distance); `IfcSegmentedReferenceCurve` (cant); `IfcOffsetCurveByDistances`; `IfcLinearPlacement` and `IfcPointByDistanceExpression` |
| Placements | `IfcLocalPlacement` (chains of any depth), `IfcGridPlacement`, `IfcLinearPlacement`, every `IfcAxis2Placement` and `IfcCartesianTransformationOperator` (also non-uniform) |

Openings (`IfcRelVoidsElement`) are cut from their element with exact Boolean operations. Each cutter is first moved into the element's own coordinates. Faces of the two operands within 0.05 mm of each other count as one face, so that cuts drawn flush with a face (to rounding, or a slight tilt) leave no slivers. A face nearly parallel to a face of the other operand, partly within that distance of it, is cut where it crosses the other face, or else where the distance ends, so that both faces are cut along the same line. A Boolean result or an element whose cuts leave a few open edges is cut again, closing the mesh after each step, and the result with fewer open edges is kept.

A Boolean operand that is a surface (a surface model, a surface, or a face set declared open with `Closed` false) encloses no volume. A surface less a solid, or a surface within one, is clipped and stays open: no faces of the solid are added. A solid is left as it is by a surface, which has no inside to remove.

Curved surfaces are tessellated within the chord tolerance (`tolerance` option, 1 mm by default). For B-spline surfaces the error is measured on the surface itself, and steps are added until it falls within the tolerance (at most 65,536 cells a face).

Not meshed, because they hold no surface or volume: curves, curve sets and the curves and points of geometric sets, and points. Curves, texts and light sources are drawn instead (see [Drawings](#drawings)).

## Textures

A piece with a texture carries the `IfcSurfaceTexture` and two texture coordinates (s, t, with t up as in IFC) per vertex. The coordinates come from, in this order:

1. a texture map of the face set (`IfcIndexedTriangleTextureMap`, with or without `TexCoordIndex`, and `IfcIndexedPolygonalTextureMap`, also for faces with voids) or of the face (`IfcTextureMap` of IFC4 and later);
2. the texture's `IfcTextureCoordinateGenerator`: `COORD` and `COORD-EYE` use x and y, the `SPHERE` modes a sphere around the piece;
3. for a textured style (`IfcSurfaceStyleWithTextures`) with neither: each face projected on the coordinate plane nearest to it, a metre to a repeat.

The texture's `TextureTransform` is applied to the coordinates, and `RepeatS` and `RepeatT` say whether the image repeats or is clamped. When openings are cut from a textured piece, each new face takes its coordinates from the face it was cut from, so the image stays where it was.

The images are read from:

- `IfcBlobTexture`: the image bytes held in the file;
- `IfcPixelTexture`: the pixels (grey, grey and alpha, RGB, RGBA), written as PNG;
- `IfcImageTexture`: an image file, relative to the `textureDir` option. The console sets it to the model's folder; no file is read without it (nor in the browser), and URLs are never fetched.

PNG and JPEG images are passed on as they are; BMP (every bit depth, with RLE and bit-field compressions) and GIF (the first image, with its transparency) are decoded and passed on as PNG. Other formats are not drawn: the piece keeps its colour. IFC2X3 textures (`IfcTextureMap` of texture vertices without faces) are drawn through the style, with projected coordinates.

Colours come, in this order, from:

1. the style of the representation item (`IfcStyledItem` with `IfcSurfaceStyleShading` or `IfcSurfaceStyleRendering`: surface colour and transparency), including the items of a type's mapped representation;
2. the product's material (`IfcRelAssociatesMaterial`), through the styled representation of an `IfcMaterial` (`IfcMaterialDefinitionRepresentation`). For a layer, profile or constituent set, a list or a usage, the first material with a colour is used. A material that no representation styles takes the colour of the surface style of the same name (compared trimmed and ignoring case) when every style of that name gives the same one: IFC does not require this, but some exports (Revit, for a curtain wall's glass) keep the material's style without linking it to anything;
3. the material of the product's type (`IfcRelDefinesByType`).

Pieces without any colour have none (`null`), and the exports draw them light grey.

These products are left out:

- openings and other subtractions;
- spaces, spatial zones and external spatial elements, unless `spaces` is on;
- products with no body and nothing to draw.

Item and nesting depth are limited, so a malformed or cyclic file is reported, never followed forever. A product that cannot be meshed yields an error naming the instance, and its other items are still meshed. A product whose placement cannot be read is meshed where its representation puts it, with an error, and its openings are not cut.

Meshes of faces written point by point (face sets, breps, surface models) and the results of Booleans are closed where the data leaves gaps the model cannot tell apart: corners on the open edges within the precision of the model's representation context (between 0.1 µm and 1 mm, 0.01 mm when it is not given) are joined, triangles thinner than it are dropped, and an edge with another face's corner on it is split there. A hole left between two faces cut a little differently (a sliver between two nearly equal intersection lines) is filled when every triangle it needs is thinner than four times that precision; real openings are never that thin. Corners of edges already shared never move, so thin closed parts keep their shape. A corner where the boundary of a planar face or profile goes straight on is kept in its triangles, so that a cap meets the side faces built along the same edge. A face with more than one outer boundary (not valid, but written) is drawn as one face for each, with the holes that fall inside it. Faces of one shell that lie on the same plane and overlap (a face with a hole written as two faces, one bounded by the hole and one by the outer boundary, as Revit does) are drawn as one face: a loop inside an odd number of the others is a hole, and the face takes the orientation of the faces around it. A hole that touches the outer boundary at two corners splits the face in two, and both parts are drawn. Faces whose sense is written against the faces around them (an edge used the same way by both its faces) are turned to agree with them: every edge shared by two triangles then runs opposite ways in them. Curved faces of advanced breps keep the points of their edges as they are, and the corners their parameter cells add along an edge lie on the edge's chords, so that faces meet along their shared edges and the brep is closed.

## Drawings

Besides its meshes, a shape holds lines, texts and lights, in product coordinates and metres (`drawings` option, on by default):

- **lines**: polylines with the colour of their curve style (or none);
- **texts**: the literal, an orthonormal placement (x along the text, z out of the page), the path (`left`, `right`, `up`, `down`), the extent of its box, its alignment, the first font family and the size, with the colour of the text style;
- **lights**: ambient, directional, positional, spot and goniometric sources, with colour, intensity, ambient intensity, position, direction, radius, attenuation (constant, distance, quadratic), spread and beam width angles (radians), concentration exponent, luminous flux and colour temperature, as written in the file.

What is drawn:

- annotations (`IfcAnnotation`) and grids (`IfcGrid`): every representation but `Box`. A grid whose representations draw no lines or no texts gets its axes and their tags at the start of each axis;
- a product with no body: every representation but `Box`, as lines and texts (alignment axes, referents, plan symbols);
- any product: the representations with identifier `Lighting` or type `LightSource`;
- the curves and texts of a body representation, beside its meshes.

| Kind | Entities |
|---|---|
| Curves | every curve the engine reads, also inside `IfcGeometricCurveSet`, `IfcGeometricSet` and `IfcMappedItem` |
| Fill areas | `IfcAnnotationFillArea` (with inner boundaries): filled with its fill colour, its boundary drawn with a curve style, hatched (`IfcFillAreaStyleHatching`: lines clipped by the even-odd rule) or tiled (`IfcFillAreaStyleTiles`: the tile repeated over the area and clipped), from the fill style target point |
| Texts | `IfcTextLiteral`, `IfcTextLiteralWithExtent` (`IfcPlanarExtent`), `IfcTextStyle` with `IfcTextStyleFontModel` (font family, size) and `IfcTextStyleForDefinedFont` (colour); the IFC2x3 `IfcTextStyleWithBoxCharacteristics` (box height as size) |
| Boxes and surfaces | `IfcPlanarBox` as a rectangle; `IfcAnnotationSurface` meshed |
| Styles | `IfcStyledItem` (also as an item, as in IFC2x3), `IfcPresentationStyleAssignment`, `IfcCurveStyle`, `IfcFillAreaStyle`, `IfcSymbolStyle`; colours from `IfcColourRgb` and `IfcDraughtingPreDefinedColour` |
| IFC2x3 annotations | the occurrences (`IfcAnnotationCurveOccurrence`, `IfcAnnotationFillAreaOccurrence`, `IfcAnnotationSurfaceOccurrence`, `IfcAnnotationSymbolOccurrence`, `IfcAnnotationTextOccurrence`), `IfcProjectionCurve`, `IfcDimensionCurve`, `IfcDimensionCurveTerminator`, `IfcTerminatorSymbol`, callouts and dimensions (`IfcDraughtingCallout`, `IfcDimensionCurveDirectedCallout`, `IfcStructuredDimensionCallout`, `IfcLinearDimension`, `IfcAngularDimension`, `IfcDiameterDimension`, `IfcRadiusDimension`), `IfcDefinedSymbol` with predefined terminators (arrows, dots, boxes, slash), point markers and dimension symbols (drawn as their glyph), `IfcFillAreaStyleTileSymbolWithStyle`, `IfcOneDirectionRepeatFactor`, `IfcTwoDirectionRepeatFactor` |
| Lights | `IfcLightSourceAmbient`, `IfcLightSourceDirectional`, `IfcLightSourcePositional`, `IfcLightSourceSpot`, `IfcLightSourceGoniometric` (placed by its `Position`, shining along its −z) |

Limits: externally defined symbols and hatch styles are not drawn; a hatching or tiling of more than 20,000 lines or tiles is not drawn and is reported; texts are not laid out into glyphs, which is left to the viewer; the intensity distribution of a goniometric source is not read. The path of a text is given as written: some applications write `LEFT` for ordinary text.

## Options

| Option | Default | Meaning |
|---|---|---|
| `coordinates` | `"map"` | `"map"`: map coordinates when the file is georeferenced, else project coordinates. `"project"`: always project coordinates. |
| `tolerance` | `0.001` | Largest distance in metres between a curve or curved surface and its chords. |
| `angle` | `0.2` | Largest angle in radians between two consecutive chords of a curve. |
| `openings` | `true` | Cut openings from their elements. |
| `spaces` | `false` | Include spaces, spatial zones and external spatial elements. |
| `drawings` | `true` | Draw lines, texts and lights (see [Drawings](#drawings)). |
| `textureDir` | none | The folder image textures (`IfcImageTexture`) are read from. |

Circles and arcs get at most 128 segments. Alignments are always sampled at 0.1 mm, so placements along them stay exact.

## Outputs

**GLB** (glTF 2.0 binary):

- one node per product, named with its GlobalId;
- the node's `extras` hold the instance id, the entity and the GlobalId;
- the node matrix is the product's placement;
- the root node turns z up (IFC) into y up (glTF) and holds the subtracted origin;
- the root node's `extras.coordinates` is `"map"` or `"project"`, and `extras.origin` is in metres;
- positions are 32-bit floats relative to the product, indices are 32-bit;
- one material per colour and texture (double sided, blended when transparent);
- textured pieces have `TEXCOORD_0`, and each image is embedded once with its sampler (repeat or clamp);
- lines are line primitives (mode 1) with unlit materials (`KHR_materials_unlit`);
- each text is a child node of its product, placed by its matrix, with `extras` holding `text`, `path`, `color`, `size`, `extent`, `alignment`, `font` and `item`;
- each light is a child node with `extras` holding its values; directional, positional, spot and goniometric lights are also `KHR_lights_punctual` lights (shining along the node's −z; a goniometric intensity is its flux over 4π).

**OBJ** (Wavefront):

- positions in full precision, z up, in the output coordinates;
- one object per product (`o <entity>_<id> <GlobalId>`);
- `usemtl` names point to a `.mtl` file written next to the OBJ;
- textured pieces have `vt` coordinates, and their materials a `map_Kd` image written next to the OBJ (`<name>_texture_<id>.png` or `.jpg`);
- lines are `l` statements with their colour; texts and lights are not written.

**Binary stream** (`ifc_model_geometry_stream`; `stream_geometry`, `StreamGeometry` and `streamGeometry` in the bindings): every product with a body or a drawing, a product at a time, as it is meshed. One engine serves the whole model, so styles, materials and openings are read once. Positions are 32-bit floats in product coordinates and placements are doubles, so map coordinates keep full precision. A textured piece also has its texture, whether the image repeats, and its texture coordinates; the image itself comes from `ifc_model_texture` (`texture` or `Texture` in the bindings). Lines, texts and lights follow the pieces of each product. The format (version 3) is in `ifcforge.h`. This is what the [web viewer](web.md#view-a-file-in-3d) uses.

**Shapes as JSON** (`geometry()` in the bindings), per product:

- `product`;
- `placement`: 16 numbers by column, from product to output coordinates;
- `pieces`, one per representation item, each with:
  - `item`;
  - `color` ([r, g, b, a], or null when the file gives none);
  - `texture` (the `IfcSurfaceTexture`, or null);
  - `positions` (x, y, z, ... in product coordinates, metres);
  - `uv` (s, t, ... per position, only when textured);
  - `indices` (three per triangle, counter-clockwise seen from outside);
- `lines`: `item`, `color`, `points` (x, y, z, ...);
- `texts`: `item`, `color`, `text`, `placement` (16 numbers by column), `path`, `extent`, `alignment`, `font`, `size`;
- `lights`: `item`, `kind`, `name`, `color`, `intensity`, `ambientIntensity`, `position`, `direction`, `radius`, `attenuation`, `spreadAngle`, `beamWidthAngle`, `concentrationExponent`, `luminousFlux`, `colourTemperature`;
- `errors`.

Ask for products in batches to bound memory: each call meshes only the products named. Every call builds its own engine, so for the whole model the binary stream is faster.

## Console

```bash
ifcforge geometry house.ifc house.glb
ifcforge geometry bridge.ifc bridge.obj --coordinates project --tolerance 5
ifcforge geometry site.ifc --info
```

See [the console application](console.md#geometry).

## Bindings

```python
with ifcforge.Model.open("house.ifc", schemas) as model:
    print(model.location()["georeference"])
    for shape in model.geometry(model.instances_of("IfcWall")):
        ...
    with open("house.glb", "wb") as f:
        model.write_geometry_to(f, ifcforge.GEOMETRY_GLB)
```

The guides have the full examples: [Python](python.md#geometry), [.NET](dotnet.md#geometry), [JavaScript](javascript.md#geometry). The C functions are `ifc_model_geometry_write`, `ifc_model_geometry_write_to`, `ifc_model_geometry_stream`, `ifc_model_geometry_json`, `ifc_model_texture` and `ifc_model_location_json` ([C API](c-api.md#geometry)).

## Memory

Products are meshed one at a time. Repeated items (types, curves) are cached, and the model is read lazily within its memory budget. A GLB keeps only its binary chunk until the end: the console writes it to a temporary file next to the output, and the C API keeps it in memory. An OBJ and the binary stream are written directly, a product at a time.

## Verification

The tests (`crates/ifcforge-geometry/tests`) cover the following:

- every buildingSMART sample is meshed without errors, and its GLB and OBJ are checked;
- map coordinates are checked exactly against the map conversion of the samples (UTM zone 60S, 60° rotation, millimetre units);
- a wall with an opening has exactly 1.8 − 0.3 = 1.5 m³;
- a clothoid matches its series expansion to 1e-8 m;
- an alignment of a line, a clothoid and an arc ends within 1e-6 m of the analytic point, and a linear placement on it is within 1 mm;
- a sectioned solid along it has the volume of its profile times its length;
- an advanced brep cylinder has volume 2π and area 6π;
- a sectioned spine, a sectioned surface and a filleted polygonal swept disk have their exact volume or area;
- colours follow the order above (`tests/data/material-colours.ifc`);
- Boolean union, difference and intersection have exact volumes;
- surfaces bounded by curves in their parameter space, by 2D curves (with a hole) and by an implicit outer boundary, a band bounded by surface curves, a face with a subedge and corners on a curve and on a surface, half spaces bounded by a cylinder and a sphere, an open surface less a block, and a cube coloured by face have their exact area or volume within the tolerance (`tests/data/coverage.ifc`); so do the IFC2x3 crane rails and a Bézier curve of two pieces (`tests/data/coverage-2x3.ifc`);
- every concrete geometric entity of IFC2X3, IFC4 and IFC4X3 is either meshed, read as part of another (loops, edges, vertices, point lists), or has no surface to mesh;
- cases found by the comparison below have their exact volume or area (`tests/data/regressions.ifc`): an elliptic sector whose straight side runs against its line, a bar on a composite curve whose segments repeat their joints, a twisted prism with B-spline sides whose surfaces face inwards, a door cut by two touching blocks, a wall part cut by the opening of its wall, a window frame whose faces with a hole are written as two faces on one plane, a wall with an opening tilted within the tolerance, and a wall cut by 27 openings, some of them a rounding apart.

On an Apple silicon laptop, each buildingSMART sample (up to 2.3 MB) is meshed and written as GLB in under 0.4 s, with a peak of about 27 MB at `--memory 64`. All 35 samples together (1084 products, 164,000 triangles) take 0.32 s.

### Comparison with IfcOpenShell

The engine was compared product by product with IfcOpenShell 0.8.4 on 371 public IFC files: the buildingSMART certification datasets and IFC 4.3 sample models, and the test files of IfcOpenShell and web-ifc. They are IFC2X3, IFC4 and IFC4X3 files of up to 73 MB, holding 54,975 products with a body (spaces, openings, annotations and grids aside). For each product, both engines give the bounds in project coordinates, the area, and the volume taken about the centre of the bounds. Bounds agree within 1 cm or 0.5% of the size, areas within 2% and volumes within 1%. Volumes are compared only where both meshes are closed (every edge shared by two triangles in opposite directions), because the volume of an open mesh depends on where it is taken.

338 products differ (0.6%), and every file is read except one that is not an IFC file. Each kind of difference was traced to the source data:

| Difference | Where it comes from |
|---|---|
| IfcOpenShell leaves out a Boolean operand, or a whole chain | the volume ifcforge gives equals the body less each cutter, checked step by step |
| faces with a hole written as two faces on one plane (Revit doors, windows and fittings) | IfcOpenShell draws both faces, so its area is too large and its volume too small or negative; ifcforge's frame of a window has the exact volume |
| advanced breps with curved faces closed by ifcforge | Monte Carlo sampling agrees with ifcforge (a fitting of 0.00562 m³: sampling 0.00561 ± 0.00007, IfcOpenShell 0.00719) |
| a face with holes joined to its outer boundary by a slit is filled | the exact area of the face, without the holes |
| closed meshes inside out (negative volume) | ifcforge turns closed meshes outwards |
| sweeps (swept disks, sectioned solids, bars) without end caps | ifcforge closes them; their volume is the section times the length |
| B-spline faces facing inwards in the buildingSMART twisted cube | the exact volume is 5/6 m³; ifcforge gives 0.3% less (tessellation), IfcOpenShell −0.17 m³ |
| a face whose sense is written against the faces around it (the buildingSMART basin: its outer bottom) | ifcforge turns it to agree with its neighbours: 0.002042 m³, Monte Carlo sampling 0.002035 ± 0.000021; IfcOpenShell −0.000092 m³ |
| Boolean trees of faceted breps cut from a part, and a product whose placement is missing | Monte Carlo sampling of the operands, each meshed by IfcOpenShell, agrees with ifcforge |
| a face whose outer boundary crosses itself at a notch, with holes | the area of the boundary less the holes; IfcOpenShell keeps less than half of it |
| a closed shell of 1,863 faces in a surface model | the volume summed from the faces of the file equals the one ifcforge gives; IfcOpenShell gives 30% less |
| a curved wall 25 mm thick | an arc approximated within the chord tolerance (1 mm by default) changes its volume by 2.4% (IfcOpenShell 1.4%); a smaller `chord_tolerance` brings it closer |
| a side face of a bridge beam written twice in a closed shell, once whole and once in triangles | ifcforge keeps it once: its area is the beam's less the face; IfcOpenShell counts the face twice (14.666 m³ for ifcforge's 14.279) |
| Boolean results with a cut by a polygonal bounded half space tilted by 0.004° | each step checked by hand (prisms cut by planes) and by Monte Carlo sampling (3.1867 ± 0.0066 m³ for ifcforge's 3.1862, IfcOpenShell 3.3456) |

The comparison found these errors in ifcforge, now fixed: trapezium profiles not centred; sweep parameters on composite, trimmed and polyline directrices; points of a polygon in a straight line, holes on one horizontal and several holes joined to one corner, all of which could leave triangles outside the polygon; Boolean classification against open partial trees; flush cuts leaving slivers; closed edges, periodic B-spline surfaces and profiles with 3D curves in advanced faces; the orientation of curved faces whose surface faces inwards; end sections of sweeps; repeated points along a directrix; trimmed lines running against their line; negative segment lengths, elevation jumps and slopes at the ends of alignments; openings of elements cutting their parts; openings made of touching blocks; profiles running back along themselves; faces with more than one outer boundary, and outer boundaries crossing themselves; a clipping plane flush with an end face, tilted within the tolerance; gaps in face sets and Boolean results within the model precision; corners of a profile in a straight line left out of its caps; slivers between nearly equal intersection lines in Boolean results; blocks of an opening one behind the other on a plane where the element has faces facing both ways; faces with holes written as two overlapping faces; curved faces of advanced breps meeting with gaps along their edges; holes touching the outer boundary at two corners; a long face and an opening tilted within the tolerance, meeting only near the opening, which left the opening closed; a cutter's side running along a face within the tolerance without reaching it; corners a cut leaves a rounding apart, cut again by the next opening along long thin triangles until the gap outgrew the precision; faces written against their neighbours; points just across the seam of a closed B-spline surface placed on the seam, which left triangles out at its corners; holes of curved faces crossing the cells of their tessellation, now cut out of each cell as a whole region; holes with a corner on a side of their face's outer boundary, which split the face there. A cutter written a little off the faces it is meant to be flush with (up to twice the tolerance, or ten times it for a face written a little askew) is moved on to them when that closes more of the result. A profile written as one outline that runs back over a stretch of itself (a hollow box on a plate, the foot of a web on the plate's edge) no longer sweeps that stretch twice into a sheet inside the solid; the boundaries of polygonal bounded half spaces keep such stretches, which mark where the cut was meant to be. A Boolean operand closed but without thickness (its faces folded on to each other) is left out, as it encloses nothing. Boolean trees of finely tessellated convex solids (a sphere of 16,000 triangles) were left unfinished by a bound meant for the polygons splits create; the bound now counts those, and the work of building a tree has a bound of its own. Surfaces of revolution whose profile starts on their axis (the bowl of a ceiling light) took their angle from that point, a rounding off the axis, and turned every point half round; they now take it from the profile's point farthest from the axis, and a corner of a face at a pole is reached and left along its two edges. An opening matching a hole the element already has, tessellated differently, removes only slivers thinner than the chord tolerance: such an opening leaves the element as it is. Closed shells of faceted breps are closed within the model precision, or within the tolerance of Boolean operations where that closes more, and repaired as written: a face written twice is kept once, a missing face whose hole is flat is put back (two flat holes facing each other are a crack, not two faces), and a crack between faces written apart is closed by the strip of least area when it is less than a hundredth of the shell's area. Of the 13,430 products whose meshes were also checked for open edges, none is open in ifcforge but closed in IfcOpenShell (1,036 before these fixes), 1,039 the other way round, and 4,582 open in both (surfaces, or data with real gaps). Over all 55,193 products, the pieces of advanced breps left open went from 1,025 to 15; the rest of the open pieces are surfaces (face sets declared or left open, surface models), breps with gaps wider than the model precision, and solids whose data cross themselves.

On an Apple silicon laptop (8 cores), meshing and writing a GLB:

| File | Size | Products | ifcforge (1 thread) | IfcOpenShell (8 threads) |
|---|---|---|---|---|
| a building (ISSUE_098 of web-ifc) | 73 MB | 11,124 | 4.4 s, 81 MiB | 49.5 s, 1,018 MiB |
| a viaduct on an IFC 4.3 alignment | 33 MB | 6,546 | 3.1 s, 136 MiB | 101 s, 1,641 MiB |

Times are wall-clock times and memory is the peak resident size. IfcOpenShell computes the meshes only; ifcforge also writes them as GLB.

