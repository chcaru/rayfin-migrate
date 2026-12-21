# rayfin-migrate statistics notebook (generated; do not edit in Fabric).
#
# Computes statistics of a staged copy that staging does not record, for the planner's rules.
# It only reads the staged Delta tables; the one thing it writes is the statistics document,
# CONFIG["resultPath"] (Files/rfm/staging/<staging id>/stats.json), beside the staging result.
#
# The document belongs to one staging run (CONFIG["stagingRunId"] and CONFIG["stagingInputKey"],
# copied from the staging result). A document an earlier program wrote for the same staging run
# is added to: each statistic this program computes replaces the earlier value, and every other
# value is kept (but for the counts of relationship keys, below), so a newer program adds to what
# an older one wrote. A document for another staging run is replaced. Each program run is listed
# in "runs" with its program key (a hash of this program, chosen by the caller) and the
# statistics it computed.
#
# Statistics, per text (string) column of each table:
#   distinctCount            distinct non-NULL values, compared exactly (as G0 counts them)
#   caseFoldedDistinctCount  distinct non-NULL values of lower(value) (Spark's lower: Unicode
#                            case mapping, per character); fewer than distinctCount when some
#                            values differ only in case
#   trailingSpaceCount       distinct non-NULL values that end in white space (Java's \s); a
#                            relationship key with any is not related (rule R2.6: how Tableau
#                            compares trailing spaces is not established)
#   nonAsciiCount            distinct non-NULL values holding a character other than printable
#                            ASCII (U+0020 to U+007E), tab, line feed and carriage return; when
#                            none does, no two values differ only in accents or in characters
#                            ICU's primary strength ignores (`collation:accentInsensitive`)
# per time-stamp (timestamp) column of each table:
#   offGridCount             non-NULL values whose microseconds since the epoch are not a
#                            multiple of 10,000: values the model's date-time type, which keeps
#                            time in steps of 1/300 s, cannot hold (rule `timeOffGrid`)
# per double column of each table:
#   offScaleCounts           for k = 0 to 4 decimal places, the non-NULL values that are not a
#                            decimal of at most k places with at most 15 - k digits before
#                            the point (NaN and infinities never are); where one count is 0,
#                            the shortest decimal of each value is that decimal, which is what
#                            STR of the real writes (`function:STR(real)`)
# per table:
#   rowCount                 rows
# and per end ("first", "second") of each relationship of CONFIG["relationships"], whose key is
# one Spark SQL expression per part over the end's table (the derive step's own expressions,
# compared as it compares them: equal when every part is equal, never on a NULL part):
#   distinct                 distinct keys with no NULL part
#   nullKeys                 rows whose key has a NULL part
#   unmatched                rows whose key has no NULL part and equals no key of the other end
# kept under the relationship's "id" (a hash of its ends, chosen by the caller), which changes
# when an end's table or expressions do, with the "program" key that counted them. Unlike the
# other statistics, counts of keys an earlier program wrote are not kept: this program drops
# them when it writes the document, and its readers take only those of their own program.
#
# What is counted is decided here and only here (tables_to_count, config_from_staging): the
# separate statistics notebook reads the staging result at CONFIG["stagingResultPath"], and the
# staging notebook's last cell (stats_inline.py) hands over the result it just wrote; both then
# run the same selection and the same main. The program key covers this file and that cell.
#
# CONFIG (the statistics plan: ids, the program key, the two paths and the relationships) is
# defined by the cell above this one. The staging notebook's plan has no relationships: the
# pipeline asks the separate notebook for them.

import datetime
import json
import os
import tempfile
import time
import traceback

RESULT_SCHEMA_VERSION = 1
STATISTICS = ["rowCount", "distinctCount", "caseFoldedDistinctCount", "trailingSpaceCount", "nonAsciiCount", "offGridCount", "offScaleCounts"]
# The statistics of each end of a relationship.
RELATIONSHIP_STATISTICS = ["distinct", "nullKeys", "unmatched"]
# The decimal places offScaleCounts counts the values off: 0 to MAX_PLACES.
MAX_PLACES = 4
# A value with any character outside this class is counted by nonAsciiCount (a Java regex).
NON_ASCII = "[^\\x20-\\x7E\\t\\n\\r]"
KEPT_RUNS = 20


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def fs():
    try:
        import notebookutils

        return notebookutils.fs
    except ImportError:
        from notebookutils import mssparkutils

        return mssparkutils.fs


def onelake(config, relative):
    return "abfss://%s@onelake.dfs.fabric.microsoft.com/%s/%s" % (
        config["workspaceId"], config["lakehouseId"], relative.lstrip("/"))


def read_previous(config):
    """The document an earlier program wrote, when it is for this staging run; else None."""
    local = os.path.join(tempfile.gettempdir(), "rfm", config["stagingId"], "previous-stats.json")
    try:
        os.makedirs(os.path.dirname(local), exist_ok=True)
        if os.path.exists(local):
            os.remove(local)
        fs().cp(onelake(config, config["resultPath"]), "file:" + local)
        with open(local, encoding="utf-8") as f:
            previous = json.load(f)
    except Exception:
        return None
    same = (previous.get("stagingId") == config["stagingId"]
            and previous.get("stagingRunId") == config.get("stagingRunId")
            and previous.get("stagingInputKey") == config.get("stagingInputKey"))
    return previous if same else None


def read_staging(plan):
    """The staging result document at plan["stagingResultPath"]."""
    local = os.path.join(tempfile.gettempdir(), "rfm", plan["stagingId"], "stats-g0.json")
    os.makedirs(os.path.dirname(local), exist_ok=True)
    if os.path.exists(local):
        os.remove(local)
    fs().cp(onelake(plan, plan["stagingResultPath"]), "file:" + local)
    with open(local, encoding="utf-8") as f:
        return json.load(f)


def tables_to_count(result):
    """The staged tables to count: each table staging wrote (status succeeded, with a Delta
    table), with the Delta names of its text (string) and time-stamp (timestamp) columns, in the
    staging result's order. A bound table (a bind result's) is counted at the Delta version the
    bind program read ("version") and only in the columns it counted ("counted"), those the
    workbook reads. A table not at Tables/<deltaTable> (a bound table in a lakehouse with
    schemas) is read at its "path"."""
    def named(table, kind):
        counted = table.get("counted")
        return [c["deltaName"] for c in table.get("columns", [])
                if c.get("deltaType") == kind and c.get("deltaName")
                and (counted is None or c["deltaName"] in counted)]

    tables = []
    for table in result.get("tables", []):
        if table.get("status") != "succeeded" or not table.get("deltaTable"):
            continue
        entry = {"deltaTable": table["deltaTable"], "columns": named(table, "string"),
                 "timestamps": named(table, "timestamp"), "doubles": named(table, "double")}
        if table.get("version") is not None:
            entry["version"] = table["version"]
        if table.get("path"):
            entry["path"] = table["path"]
        tables.append(entry)
    return tables


def config_from_staging(plan, result):
    """main's configuration: the statistics plan with what the staging result says (the run the
    tables are of, its input key, and the tables to count)."""
    if result.get("stagingId") != plan["stagingId"]:
        raise ValueError("the staging result is of staging id %r, not %r"
                         % (result.get("stagingId"), plan["stagingId"]))
    config = dict(plan)
    config["stagingRunId"] = result.get("runId")
    config["stagingInputKey"] = result.get("inputKey")
    config["tables"] = tables_to_count(result)
    return config


def off_scale(name, places):
    """The SQL of offScaleCounts[places] for the double column `name`: on the scale when finite,
    below 10^(15 - places) in magnitude and equal to its decimal of that scale. Below the bound
    the decimal always exists, so the condition is never NULL for a non-NULL value."""
    x = "`%s`" % name
    on_scale = ("NOT isnan(%s) AND abs(%s) < 1e%d AND try_cast(try_cast(%s AS DECIMAL(38, %d)) "
                "AS DOUBLE) = %s" % (x, x, 15 - places, x, places, x))
    return "sum(CASE WHEN %s IS NOT NULL AND NOT coalesce(%s, false) THEN 1 ELSE 0 END)" % (
        x, on_scale)


def read_table(spark, config, table):
    """A table to count, at its fixed Delta version when it has one, from its path."""
    reader = spark.read.format("delta")
    if table.get("version") is not None:
        reader = reader.option("versionAsOf", table["version"])
    return reader.load(onelake(config, "Tables/" + table.get("path", table["deltaTable"])))


def table_statistics(spark, config, table):
    """rowCount, per text column distinctCount, caseFoldedDistinctCount, trailingSpaceCount and
    nonAsciiCount, per time-stamp column offGridCount, and per double column offScaleCounts, in
    one pass."""
    from pyspark.sql import functions as F

    df = read_table(spark, config, table)
    aggregates = [F.count(F.lit(1))]
    for name in table["columns"]:
        col = F.col("`%s`" % name)
        aggregates.append(F.countDistinct(col))
        aggregates.append(F.countDistinct(F.lower(col)))
        aggregates.append(F.countDistinct(F.when(col.rlike("\\s$"), col)))
        aggregates.append(F.countDistinct(F.when(col.rlike(NON_ASCII), col)))
    timestamps = table.get("timestamps", [])
    for name in timestamps:
        col = F.col("`%s`" % name)
        aggregates.append(F.sum(F.when((F.unix_micros(col) % 10000) != 0, 1).otherwise(0)))
    doubles = table.get("doubles", [])
    for name in doubles:
        for places in range(MAX_PLACES + 1):
            aggregates.append(F.expr(off_scale(name, places)))
    row = df.agg(*aggregates).collect()[0]
    columns = []
    for i, name in enumerate(table["columns"]):
        columns.append({
            "name": name,
            "distinctCount": row[1 + 4 * i],
            "caseFoldedDistinctCount": row[2 + 4 * i],
            "trailingSpaceCount": row[3 + 4 * i],
            "nonAsciiCount": row[4 + 4 * i],
        })
    first = 1 + 4 * len(table["columns"])
    for i, name in enumerate(timestamps):
        columns.append({"name": name, "offGridCount": row[first + i] or 0})
    first += len(timestamps)
    for i, name in enumerate(doubles):
        at = first + (MAX_PLACES + 1) * i
        counts = [row[at + places] or 0 for places in range(MAX_PLACES + 1)]
        columns.append({"name": name, "offScaleCounts": counts})
    return {"deltaTable": table["deltaTable"], "rowCount": row[0], "columns": columns}


def key_frame(spark, config, tables, end):
    """The key of one end of a relationship, one column per part (k0, k1, ...), one row per row
    of the end's table, read as the table's statistics are."""
    from pyspark.sql import functions as F

    table = tables.get(end["deltaTable"])
    if table is None:
        raise ValueError("the relationship's table %s is not a counted table" % end["deltaTable"])
    df = read_table(spark, config, table)
    return df.select(*[F.expr(part).alias("k%d" % i) for i, part in enumerate(end["parts"])])


def end_statistics(own, other, names):
    """distinct, nullKeys and unmatched of the end `own`, against the end `other`."""
    from functools import reduce
    from pyspark.sql import functions as F

    def complete(df):
        return df.where(reduce(lambda a, b: a & b, [F.col(n).isNotNull() for n in names]))

    keys = complete(own)
    others = complete(other).select(*names).distinct()
    row = own.agg(F.count(F.lit(1))).collect()[0]
    with_keys = keys.count()
    return {
        "distinct": keys.select(*names).distinct().count(),
        "nullKeys": row[0] - with_keys,
        "unmatched": keys.join(others, on=names, how="left_anti").count(),
    }


def relationship_statistics(spark, config, relationship):
    """The statistics of both ends of one relationship, under its id. Keys are computed in UTC,
    as the derive step computes them."""
    spark.conf.set("spark.sql.session.timeZone", "UTC")
    tables = {t["deltaTable"]: t for t in config["tables"]}
    first, second = relationship["first"], relationship["second"]
    if len(first["parts"]) != len(second["parts"]) or not first["parts"]:
        raise ValueError("relationship %s: its ends have different numbers of parts"
                         % relationship["id"])
    names = ["k%d" % i for i in range(len(first["parts"]))]
    a = key_frame(spark, config, tables, first)
    b = key_frame(spark, config, tables, second)
    return {"id": relationship["id"], "program": config["program"],
            "first": end_statistics(a, b, names), "second": end_statistics(b, a, names)}


def merge_relationships(previous, computed, program):
    """The relationships of `previous` that `program` counted, with those of `computed`
    replacing them by id. An entry another program counted, or one that records no program, is
    dropped: its counts may be computed otherwise."""
    relationships = {r["id"]: r for r in (previous or {}).get("relationships", [])
                     if r.get("program") == program}
    for relationship in computed:
        relationships[relationship["id"]] = relationship
    return [relationships[key] for key in sorted(relationships)]


def merge(previous, computed):
    """The tables of `previous` with the values of `computed` laid over them."""
    tables = {t["deltaTable"]: t for t in (previous or {}).get("tables", [])}
    for table in computed:
        old = tables.get(table["deltaTable"], {"deltaTable": table["deltaTable"], "columns": []})
        merged = dict(old)
        merged["rowCount"] = table["rowCount"]
        columns = {c["name"]: dict(c) for c in old.get("columns", [])}
        for column in table["columns"]:
            columns.setdefault(column["name"], {"name": column["name"]}).update(column)
        merged["columns"] = [columns[name] for name in sorted(columns)]
        tables[table["deltaTable"]] = merged
    return [tables[name] for name in sorted(tables)]


def write_result(config, document):
    text = json.dumps(document, indent=2, sort_keys=True, allow_nan=False)
    fs().put(onelake(config, config["resultPath"]), text, True)


def main(config):
    started = time.perf_counter()
    run = {
        "runId": config["runId"],
        "program": config["program"],
        "statistics": STATISTICS + (["relationships"] if config.get("relationships") else []),
        "startedUtc": utc_now(),
        "status": "running",
        "tables": len(config["tables"]),
    }
    previous = read_previous(config)
    computed = []
    related = []
    try:
        spark = globals()["spark"]
        for table in config["tables"]:
            one = time.perf_counter()
            stats = table_statistics(spark, config, table)
            stats["seconds"] = round(time.perf_counter() - one, 3)
            computed.append(stats)
        for relationship in config.get("relationships", []):
            one = time.perf_counter()
            stats = relationship_statistics(spark, config, relationship)
            stats["seconds"] = round(time.perf_counter() - one, 3)
            related.append(stats)
        run["status"] = "succeeded"
    except Exception as error:
        run["status"] = "failed"
        run["error"] = {"message": "%s: %s" % (type(error).__name__, error),
                        "traceback": traceback.format_exc()[-8000:]}
    run["finishedUtc"] = utc_now()
    run["seconds"] = round(time.perf_counter() - started, 3)
    document = {
        "schemaVersion": RESULT_SCHEMA_VERSION,
        "stagingId": config["stagingId"],
        "stagingRunId": config.get("stagingRunId"),
        "stagingInputKey": config.get("stagingInputKey"),
        "runs": ((previous or {}).get("runs", []) + [run])[-KEPT_RUNS:],
        "tables": merge(previous, computed),
    }
    relationships = merge_relationships(previous, related, config["program"])
    if relationships:
        document["relationships"] = relationships
    write_result(config, document)
    if run["status"] != "succeeded":
        raise RuntimeError("statistics of %s failed; see %s" % (config["stagingId"], config["resultPath"]))
    return document


if not globals().get("RFM_NO_MAIN"):
    main(config_from_staging(CONFIG, read_staging(CONFIG)))  # noqa: F821
