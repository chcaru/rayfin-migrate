# USGS Geographic Names Information System: public domain

`us-gnis.tsv.gz` is written by `cargo xtask maps gnis` from the Geographic Names Information
System (GNIS) of the U.S. Geological Survey, the federal repository of the names of the U.S.
Board on Geographic Names:

- `DomesticNames_National.txt` (pipe-separated), of the file "Geographic Names Information
  System (GNIS) Domestic Names National", published 2026-12-08;
- downloaded on 2026-12-13 from
  https://prd-tnm.s3.amazonaws.com/StagedProducts/GeographicNames/DomesticNames/DomesticNames_National_Text.zip
  (47,259,272 bytes; The National Map's staged products).

Of it, the features of class "Populated Place" in the states the bundled Natural Earth file
holds, each at its primary point (`prim_lat_dec`, `prim_long_dec`, rounded to four decimals),
under the (state, name) keys the bundled US Census and Natural Earth files do not hold.

The data are a work of the United States Government, prepared by officers and employees of the
U.S. Geological Survey as part of their official duties. Under 17 U.S.C. § 105 they are not
subject to copyright protection in the United States and are in the public domain. They may be
used, copied, modified and redistributed without permission. The file's metadata states its use
constraints as: "None. Acknowledgment of the U.S. Geological Survey would be appreciated for
products derived from these data."

Acknowledgment: US populated places from the U.S. Geological Survey's Geographic Names
Information System. This tool and the apps it generates are not endorsed by the U.S. Geological
Survey or the U.S. Board on Geographic Names.
