# Access data: generated SQL project checks

2026-12-22. All data and names in these checks were made for the tests.

## Field names in Access and in the offline project

DAO database format version 12.0, `CollatingOrder=1033`, and exporter 1.0.0.
Each comparison used a text primary key, two table names, and two field names
in the same table unless noted.

| Synthetic pair or group | Text key | Tables | Fields |
|---|---|---|---|
| Latin, accented and full-width case; five kana pairs (type, width and dakuten); `æ`/`ae`, `œ`/`oe`, `²`/`2`; internal ideographic/ASCII space | 12 refused, DAO 3022 | 12 refused, 3010 | 12 refused, 3191 |
| `a` plus two ASCII spaces / `a` | Refused, 3022 | Refused, 3010 | Both accepted and read back exactly |
| One ASCII space / empty | Second key refused, 3022 | First name invalid, 3125 | First name invalid, 3125 |
| `a` / `a` plus one ASCII space; `a` plus one / `a` plus two | Not tested | Not tested | Both variants of each pair accepted and read back exactly |

The prediction written before the run, that Access refuses all 14 pairs in all three
uses, failed: Access accepted the two-space pair as field names. That was the case
these checks were planned for, so they went on, and `access data` was then found to
refuse that pair by name already.

The Access exporter preserved both field names of the two-space pair (`U+0061 U+0020
U+0020` and `U+0061`) and its one synthetic row. `rayfin-migrate access data` exited 1
with `ACC0707` naming each field separately, and published nothing. There was no column
definition, hash view, post-deployment load script or project to build for that table.
SQL comparison of strings in a separate experiment is not evidence that these spellings
are accepted or conflated as SQL column identifiers. A single name ending in a space is
still carried and was not tried live. No other Access collating order was tested.
Both name tests failed when the corresponding guard was disabled: the measured pair lost
both `ACC0707` reasons, and the column containing `$(` lost its reason.

## Builds and live evidence

| Fixture | Local SQL project build | Carried / refused tables | Rows proved offline | SQL row counts / hashes matched live |
|---|---|---:|---:|---:|
| Synthetic 1 | Pass | 3 / 0 | 7 | 3 / 7 |
| Synthetic 2 | Pass | 3 / 1 | 5 | 3 / 5 |
| Synthetic 3 | Pass | 2 / 0 | 2 | 2 / 2 |
| Synthetic 4 | Pass | 2 / 0 | 5 | 2 / 5 |
| Synthetic 5 | Pass | 2 / 3 | 6 | 2 / 6 |
| Synthetic 6 | Pass | 1 / 0 | 0 | 1 / 0 |
| **Six-fixture total** | **6 / 6** | **13 / 4** | **25** | **13 / 25** |
| Supplemental negative zero | Pass | 1 / 0 | 1 | 1 / 1 |
| Supplemental 255-field table | Pass | 1 / 0 | 1 | 1 / 1 |

`rayfin-migrate access data` generated each project from its Access exporter bundle. The
generated project built locally with `dotnet build`; DacFx published it to an empty SQL
database in Fabric (`SQL_Latin1_General_CP1_CI_AS`, read in the first database of each session).
Over a SQL connection, the check compared `COUNT(*)` and the generated hash view with the
exporter's row count and hash multiset.
All 13 table counts and 25 hash occurrences matched, with 11 nonempty and two empty
tables. The four named refusals were not loaded. The two supplemental projects are
outside those totals.

The first session published Synthetic 1 and stopped when the database for Synthetic 2
couldn't be confirmed. The cause isn't known: the error's message wasn't kept. The
second published the other five and both supplemental projects. Every database was
deleted.

The tree does not contain the script that publishes the projects, compares the results,
changes rows and names the differences. It also does not contain the two supplemental
databases, the name probes or the raw record. Repeating the checks requires those inputs,
a Fabric workspace with a running capacity, and permission to create and delete SQL
databases there.

## Deliberate changes and repeat deployment

| Deliberate change | Synthetic table | How the check identified the differing row |
|---|---|---|
| Integer decreased by one | Order Details | Primary key; one old and one new hash occurrence |
| One trailing space added to text | Order Details | Primary key; one old and one new hash occurrence |
| Negative zero changed to positive zero | Bits | Primary key; one old and one new hash occurrence |
| Last digit changed in a double | Pair | Composite key; one old and one new hash occurrence |
| Null text replaced by empty text | Shelf | Primary key; one old and one new hash occurrence |
| Two column values swapped | Order Details | Primary key; one old and one new hash occurrence |
| One of two equal rows deleted | Loose | One missing occurrence of the duplicated hash |
| One row added | Loose | One unexpected hash occurrence |

Eight deliberate changes were reported: six by key, two by row hash. Each was rolled
back. After republishing, the counts and hashes matched again for Order Details, Pair,
Shelf and Loose. There is no recheck receipt for Bits. Republishing the five fixture
projects of the second session (Synthetic 2 to 6) added no rows and changed no hashes.
Synthetic 1 was not republished. An insert without an AutoNumber
into Order Details returned 3; the highest loaded key was 2. The wide project deployed
with all 255 columns and its one row hash matched the export.

A script outside this repository compared row counts and hashes, and counted one table's
columns; it did not compare column types, keys, relationships, the connector or REST
deployment. No table has more than three rows; the 25 rows hold seven of the 14 mapped
types. No real database was tried.
