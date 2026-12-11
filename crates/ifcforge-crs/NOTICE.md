# EPSG Dataset notice

The tables in `data/` (`crs.tsv`, `datum.tsv`, `helmert.tsv`) are a subset of
the **EPSG Geodetic Parameter Dataset**, which is owned by **IOGP**
(International Association of Oil & Gas Producers) and published at
<https://epsg.org>. They are used, and passed on, under the EPSG Dataset
Terms of Use: <https://epsg.org/terms-of-use.html>. Anyone who receives these
tables, in source form or built into a program, receives them under those
terms.

The data is provided "as is", without warranty of any kind; neither IOGP nor
its members warrant its accuracy or accept liability for its use.

The tables are written by `scripts/build-epsg.py` from the copy of the
dataset that PROJ distributes (`proj.db`, PROJ 9.8.1, in pyproj 3.8.0), EPSG
Dataset version v12.029 of 2025-10-02. The subset keeps, for each coordinate
reference system, datum and Helmert transformation to WGS 84, the elements the
library needs. The only change to values is the one the terms of use permit:
parameters are converted to other units (sexagesimal degrees, grads and feet
to decimal degrees and metres) with the conversion factors of the dataset's
own unit table.

This notice does not change the licence of the rest of ifcforge.
