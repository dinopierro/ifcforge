# Formats and how they are read

## STEP physical files (ISO 10303-21)

Editions 1, 2 and 3 are read: the `ISO-10303-21;` and `END-ISO-10303-21;` markers, the HEADER section, one or more DATA sections, and the ANCHOR, REFERENCE and SIGNATURE sections of edition 3. Strings are decoded with every directive (`\S\`, `\P\`, `\X\`, `\X2\`, `\X4\`), binaries and enumerations are checked, and instance names must be unique.

The file is read in slices: the reader keeps an index of the instances (about 20 bytes each) and decodes an instance only when a check needs it. With a memory budget, the index and the other structures that grow with the file are spilled to a temporary file.

The schema is the first name of `FILE_SCHEMA`. It is matched against the registry of IFC releases (IFC 1.5.1 to the IFC 4.4 previews); a name that was never published (for example `IFC4X3_RC1`) is read with the closest release and reported as an approximate match. Any other STEP file is read and checked for syntax; give its EXPRESS schema with `--schema file.exp` (console) or the schema field (web) to validate it.

## ifcXML (ISO 10303-28)

ifcXML has no FILE_SCHEMA: the schema comes from the namespace of the document (for example `http://www.iai-tech.org/ifcXML/IFC2x3/FINAL`, `http://www.buildingsmart-tech.org/ifcXML/IFC4/Add2`, `https://standards.buildingsmart.org/IFC/RELEASE/IFC4/3/ADD2`), or from `xsi:schemaLocation` and the `express` attribute. A namespace cannot tell IFC4 addenda apart, so IFC4 documents are read with the latest IFC4 release (IFC4 ADD2 TC1).

The document is transcoded, streaming, into the equivalent STEP data, which then goes through every check of a STEP file. Two encodings are read, both driven by the EXPRESS schema:

| | IFC2x2, IFC2x3 | IFC4, IFC4.3 |
|---|---|---|
| Root | `iso_10303_28` with a header and a `uos` element | `ifcXML` with an optional `header` |
| Simple attributes | child elements with text | XML attributes (`Name="Wall"`); lists separated by spaces (`Coordinates="0 0 0"`) |
| Entity attributes | the attribute element wraps the instance or a reference | the attribute element is the instance (`xsi:type` gives its type) or a reference |
| SELECT values | an element named after the type (`<IfcLabel>`) | a wrapper (`<IfcLabel-wrapper>`) |
| Aggregates | one element per item (`<ex:double-wrapper>`, `<IfcLengthMeasure>`) | items in an attribute, or one element per item |
| Relationships | top-level elements with both ends | also nested in inverse attributes (`IsDecomposedBy`, `ContainsElements`, `IsDefinedBy`, ...), the forward attribute left out |

Both forms are accepted in either release, as real files mix them. References use `ref` or `href`, may point forward, and must name an `id` of the document. Nested lists written flat (`CoordList`, `CoordIndex`, control points) are split into rows by the bounds of the schema, `arraySize` or `pos`.

Deviations that do not change the meaning are read with a warning, once per attribute:

- a decimal comma (`0,0254`), found in some published examples;
- a value for a derived attribute (it is ignored);
- an empty attribute for an unset list (`MiddleNames=""`);
- an element that is not an attribute of the entity (it is ignored).

Errors include values that do not fit their type (`NAN`, `INF`, text for a number), unknown ids, duplicated ids, and malformed XML. An empty element (`<Description/>`) is an empty string; `xsi:nil="true"` without a reference is an unset value.

In the report, the instances of an ifcXML document are numbered `#1`, `#2`, ... in document order, as in the equivalent STEP data, and every problem gives the line of the document where the instance starts.

IFC2x ifcXML 1 (2001) is not supported.

## ifcZIP

An ifcZIP is a ZIP archive holding one IFC file, STEP or ifcXML. The central directory is read (ZIP64 included) and the entry read is the first whose name ends with `.ifc`, `.ifcxml`, `.xml`, `.stp`, `.step` or `.p21` (folders, `__MACOSX/` and `._` files are skipped). A stored entry is read in place; a DEFLATE-compressed one is decompressed, streaming, to the temporary spill file (OPFS in the browser). Either way its data is checked against the CRC-32 and size of the directory. Encrypted entries and other compression methods are reported as errors. Every entry of the archive is listed in the report.

## Writing

The model runtime writes every format it reads: STEP (edition 2 data, or edition 3 with its sections), ifcXML in either encoding (chosen by the schema, or given), and ifcZIP holding STEP or ifcXML, compressed with ifcforge's own DEFLATE. ifcXML gets the official namespace of IFC2x3, IFC4 and IFC4.3, and `https://standards.buildingsmart.org/IFC/RELEASE/<FILE_SCHEMA name>` for releases that have none, which the reader recognizes so that the exact release is read back. A typed SELECT value holding references (`IfcPropertySetDefinitionSet`) is written as its wrapper element holding one reference per item.

What is covered, and how it is tested, is in [coverage](coverage.md).
