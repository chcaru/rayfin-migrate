# US Census Bureau gazetteer and boundary files: public domain

`us-places.tsv` and `us-postal.tsv` are written by `cargo xtask maps gazetteer --us-census`
from the US Census Bureau's 2023 national gazetteer files:

- `2023_Gaz_place_national.txt`: incorporated places and census-designated places, with the
  internal point of each (`INTPTLAT`, `INTPTLONG`);
- `2023_Gaz_cousubs_national.txt`: county subdivisions, of which the New England towns are taken
  (in those six states a town is the place most people name);
- `2023_Gaz_zcta_national.txt`: ZIP Code Tabulation Areas, with the internal point of each.

`us-counties.tsv` and `us-cbsa.tsv` (in `crates/geo/data`), and the outlines `counties/840.json`
and `metros/840.json` (in `packages/kit/geo`, copied into an app whose map draws US counties or
metro areas, with this file beside them), are written by `cargo xtask maps us-areas` from:

- `2023_Gaz_counties_national.txt`: counties and county equivalents, with the internal point of
  each;
- `2023_Gaz_cbsa_national.txt`: core-based statistical areas (metropolitan and micropolitan
  statistical areas), with the internal point of each;
- `cb_2023_us_county_20m` and `cb_2023_us_cbsa_20m`: the 2023 cartographic boundary files of the
  same areas at 1:20,000,000, simplified (Douglas-Peucker at 0.01 degrees, coordinates rounded to
  three decimals) with every area kept;
- `2018_Gaz_cbsa_national.txt` and `cb_2018_us_cbsa_20m`: the 2018 files of the same kind, whose
  point, outline and former name a core-based statistical area takes when both years hold its
  code (Tableau places those areas by the 2013 delineation the 2018 files follow).

Sources: https://www.census.gov/geographies/reference-files/time-series/geo/gazetteer-files.html
and https://www.census.gov/geographies/mapping-files/time-series/geo/cartographic-boundary.html

These files are works of the United States Government, prepared by officers and employees of
the US Census Bureau as part of their official duties. Under 17 U.S.C. § 105 they are not
subject to copyright protection in the United States and are in the public domain. They may be
used, copied, modified and redistributed without permission and without attribution.

The Census Bureau asks that derived products not imply its endorsement. This tool and the apps
it generates are not endorsed by the US Census Bureau.

ZIP Code is a trademark of the United States Postal Service. A ZIP Code Tabulation Area is the
Census Bureau's approximation of the area of a five-digit ZIP Code; its code and point are not
the Postal Service's own data.
