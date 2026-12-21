# The derive step of rayfin-migrate: writes the model tables of one model id from a staging run.
#
# The configuration cell before this one defines CONFIG (see DerivePlan in notebook/mod.rs). The
# result document echoes the staging id, the model id and the caller's input key, so that a later
# run can decide from the document alone whether the model tables are current. For each model
# table, the generated Spark SQL reads the staged Delta tables (each registered as a temporary
# view under its own name: the source table and any other it reads) and the result replaces the
# model table in place, with V-Order enabled explicitly. The result document lists the row count
# of every written table and of its source (and, when the statement filters rows, of the rows it
# keeps), so the caller can check that the derive step kept exactly the rows it should. A date the
# semantic model cannot hold (before 1899-12-30 or after 9999-12-31) is written as null by the
# statement, its row kept; the document lists, per table, how many such values each column had.
# A seed table (the gazetteer of a map's generated coordinates) is registered from its uploaded
# file by register_seeds (seeds.py, prepended when the plan has seeds), which fails the run by name
# when the file does not read back with the rows it was written with; a seed is never read from a
# staged table of the same name. For a table that geocodes places, the document lists per geocoded
# column how many distinct members the gazetteer resolved, found ambiguous or did not know.
# Any SQL or write error fails the run: the error is recorded and the cell raises.
# A many-to-one lookup that changes the staged row count fails before filters or windows.

import datetime
import json
import time
import traceback

RESULT_SCHEMA_VERSION = 1

# V-Order: the session settings of Fabric runtimes 1.2 (`enabled`) and 1.3 and later (`default`),
# and the writer option, all set explicitly so that the model tables are V-Ordered whatever the
# workspace default is.
VORDER_SESSION = ("spark.sql.parquet.vorder.enabled", "spark.sql.parquet.vorder.default")
VORDER_WRITER = ("parquet.vorder.enabled", "parquet.vorder.default")


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def fs():
    try:
        import notebookutils

        return notebookutils.fs
    except ImportError:
        from notebookutils import mssparkutils

        return mssparkutils.fs


def derive(config, result):
    root = "abfss://%s@onelake.dfs.fabric.microsoft.com/%s" % (config["workspaceId"], config["lakehouseId"])
    spark_session = globals()["spark"]
    spark_session.conf.set("spark.sql.session.timeZone", "UTC")
    for key in VORDER_SESSION:
        spark_session.conf.set(key, "true")
    result["environment"]["spark"] = spark_session.version
    result["environment"]["vorder"] = {key: spark_session.conf.get(key, None) for key in VORDER_SESSION}

    seeds = config.get("seeds", [])
    if seeds:
        register = globals().get("register_seeds")
        if register is None:
            raise RuntimeError("the plan has seed tables but the derive program cannot register them")
        result["seeds"] = []
        register(config, spark_session, result["seeds"])
    seed_tables = set(seed["table"] for seed in seeds)

    # A bound table is read at the Delta version its bind result recorded, the version the
    # planner's statistics are of, however its owner writes it meanwhile.
    versions = config.get("versions", {})
    # A bound table in a lakehouse with schemas is read from its own path, under its view name.
    paths = config.get("sources", {})
    sources = {}
    for table in config["tables"]:
        for source in [table["sourceTable"]] + table.get("reads", []):
            if source not in sources and source not in seed_tables:
                reader = spark_session.read.format("delta")
                if source in versions:
                    reader = reader.option("versionAsOf", versions[source])
                frame = reader.load(root + "/Tables/" + paths.get(source, source))
                frame.createOrReplaceTempView(source)
                sources[source] = frame.count()

    for table in config["tables"]:
        record = {"table": table["table"], "deltaTable": table["deltaTable"],
                  "sourceTable": table["sourceTable"], "sourceRows": sources[table["sourceTable"]],
                  "status": "running"}
        result["tables"].append(record)
        started = time.perf_counter()
        try:
            if table.get("lookupRowsSql"):
                lookup_rows = spark_session.sql(table["lookupRowsSql"]).collect()[0][0]
                if lookup_rows != record["sourceRows"]:
                    raise RuntimeError("lookupChangedRowCount: %s has %s rows before and %s after its lookups"
                                       % (table["table"], record["sourceRows"], lookup_rows))
            if table.get("keptSql"):
                record["keptRows"] = spark_session.sql(table["keptSql"]).collect()[0][0]
            if table.get("unheldSql"):
                counts = spark_session.sql(table["unheldSql"]).collect()[0].asDict()
                record["unheldDates"] = {name: n for name, n in sorted(counts.items()) if n}
            if table.get("geocodeSql"):
                geocoded = {}
                for name, n in spark_session.sql(table["geocodeSql"]).collect()[0].asDict().items():
                    column, _, count = name.rpartition(":")
                    geocoded.setdefault(column, {})[count] = n
                record["geocoded"] = dict(sorted(geocoded.items()))
            schema = config.get("tableSchema")
            path = root + "/Tables/" + (schema + "/" if schema else "") + table["deltaTable"]
            writer = spark_session.sql(table["sql"]).write.format("delta").mode("overwrite")
            writer = writer.option("overwriteSchema", "true")
            for option in VORDER_WRITER:
                writer = writer.option(option, "true")
            writer.save(path)
            record["rows"] = spark_session.read.format("delta").load(path).count()
            record["status"] = "succeeded"
        except Exception as error:
            record["status"] = "failed"
            record["error"] = {"message": "%s: %s" % (type(error).__name__, error),
                               "traceback": traceback.format_exc()[-4000:]}
        record["seconds"] = round(time.perf_counter() - started, 3)


def write_result(config, result):
    text = json.dumps(result, indent=2, sort_keys=True, allow_nan=False)
    url = "abfss://%s@onelake.dfs.fabric.microsoft.com/%s/%s" % (
        config["workspaceId"], config["lakehouseId"], config["resultPath"].lstrip("/"))
    fs().put(url, text, True)


def main(config):
    started = time.perf_counter()
    result = {
        "schemaVersion": RESULT_SCHEMA_VERSION,
        "stagingId": config["stagingId"],
        "modelId": config["modelId"],
        "runId": config.get("runId"),
        "inputKey": config.get("inputKey"),
        "status": "running",
        "startedUtc": utc_now(),
        "environment": {},
        "tables": [],
    }
    try:
        derive(config, result)
        failed = [t for t in result["tables"] if t["status"] != "succeeded"]
        result["status"] = "failed" if failed else "succeeded"
    except Exception as error:
        result["status"] = "failed"
        result["error"] = {"message": "%s: %s" % (type(error).__name__, error),
                           "traceback": traceback.format_exc()[-8000:]}
    result["finishedUtc"] = utc_now()
    result["seconds"] = round(time.perf_counter() - started, 3)
    write_result(config, result)
    if result["status"] != "succeeded":
        raise RuntimeError("the derive step for %s failed; see %s" % (config["modelId"], config["resultPath"]))
    return result


if not globals().get("RFM_NO_MAIN"):
    main(CONFIG)  # noqa: F821
