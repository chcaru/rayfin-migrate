# rayfin-migrate: describe the tables a source binding names (generated; do not edit in Fabric).
#
# A source binding gives a workbook's data source tables that are already in this lakehouse, in
# place of a copy of its extract. This program reads each bound table at the Delta version the
# plan names (the latest commit when rayfin-migrate listed its log; the statistics and derive
# programs read the same version), records its schema and, for the columns the workbook reads,
# the counts the planner uses (rows, NULLs, distinct values), and writes one JSON document,
# shaped like a staging result, to CONFIG["resultPath"]. No checksum, minimum or maximum is
# computed: no gate compares a bound table with an extract. It never writes a table: a bound
# table belongs to its owner.
#
# The cells above this one are CONFIG (the bind plan, with RFM_NO_MAIN set so that staging's
# program does not run) and stage.py, whose helpers (Timer, utc_now, fs, write_result) this
# program calls. Which columns the workbook reads from a bound table, and
# whether their types agree with Tableau's, is decided by rayfin-migrate on the document (G0b),
# never here.

# Spark's type names (DataType.simpleString) → (the Delta type the document records, the kind
# stage.py's statistics read). A type not listed is not supported and its column is not bound.
BIND_TYPES = {
    "boolean": ("boolean", "bool"),
    "tinyint": ("byte", "int"),
    "smallint": ("short", "int"),
    "int": ("int", "int"),
    "bigint": ("long", "int"),
    "float": ("float", "float"),
    "double": ("double", "float"),
    "string": ("string", "string"),
    "binary": ("binary", "binary"),
    "date": ("date", "date"),
    "timestamp": ("timestamp", "timestamp"),
}


def bind_type(simple):
    """(deltaType, kind, note) of a Spark simple type name; kind None when it is not supported."""
    if simple in BIND_TYPES:
        delta_type, kind = BIND_TYPES[simple]
        return delta_type, kind, None
    if simple.startswith("decimal("):
        return simple.replace(" ", ""), "decimal", None
    if simple.startswith("varchar(") or simple.startswith("char("):
        return "string", "string", "%s read as string" % simple
    if simple == "timestamp_ntz":
        return None, None, "timestamp_ntz is not a type the model is proven to read"
    return None, None, "Spark type %s has no model type" % simple


def bound_stats(frame, counted):
    """rowCount, and per counted column nullCount and distinctCount (binary comparison for text,
    as staging counts a copy), in one pass over the frame."""
    from pyspark.sql import functions as F

    aggregates = [F.count(F.lit(1))]
    for name in counted:
        col = F.col("`%s`" % name.replace("`", "``"))
        aggregates.append(F.count(col))
        aggregates.append(F.countDistinct(col))
    row = frame.agg(*aggregates).collect()[0]
    total = row[0]
    columns = []
    for i, name in enumerate(counted):
        columns.append({"name": name, "nullCount": total - row[1 + 2 * i],
                        "distinctCount": row[2 + 2 * i]})
    return {"rowCount": total, "columns": columns}


def bind_table(spark_session, onelake, entry):
    record = {
        "extract": entry["extract"],
        "schema": entry["schema"],
        "table": entry["table"],
        "deltaTable": entry["deltaTable"],
        "status": "running",
        "timings": {},
        "columns": [],
    }
    if entry.get("path"):
        record["path"] = entry["path"]
    version = entry.get("version")
    if version is not None:
        record["version"] = version
    try:
        path = onelake("Tables/" + entry.get("path", entry["deltaTable"]))
        reader = spark_session.read.format("delta")
        if version is not None:
            reader = reader.option("versionAsOf", version)
        frame = reader.load(path)
        described = []
        for field in frame.schema.fields:
            simple = field.dataType.simpleString()
            delta_type, kind, note = bind_type(simple)
            info = {
                "name": field.name,
                "hyperType": simple,
                "nullable": bool(field.nullable),
                "mapping": "bound" if kind else "unsupported",
            }
            if note:
                info["note"] = note
            if kind:
                info["deltaName"] = field.name
                info["deltaType"] = delta_type
                described.append({"source": field.name, "kind": kind, "deltaName": field.name,
                                  "deltaType": delta_type})
            record["columns"].append(info)
        if not described:
            raise RuntimeError("no column of this table has a type the model can read")
        wanted = entry.get("columns")
        counted = [c["deltaName"] for c in described if wanted is None or c["deltaName"] in wanted]
        record["counted"] = counted
        with Timer(record["timings"], "g0Delta"):  # noqa: F821 (stage.py's)
            record["deltaStats"] = bound_stats(frame, counted)
        record["status"] = "succeeded"
    except Exception as error:
        record["status"] = "failed"
        # A version the table no longer has (its log cleaned up, or vacuumed after a later write)
        # reads as an error here: the run fails rather than read another version.
        at = "" if version is None else "reading at Delta version %d, the one this run listed: " % version
        record["error"] = {"message": "%s%s: %s" % (at, type(error).__name__, error),
                           "traceback": traceback.format_exc()[-4000:]}
    return record


def bind_main(config):
    started = time.perf_counter()
    result = {
        "schemaVersion": RESULT_SCHEMA_VERSION,  # noqa: F821 (stage.py's)
        "stagingId": config["bindingId"],
        "bound": True,
        "runId": config.get("runId"),
        "inputKey": config.get("inputKey"),
        "status": "running",
        "startedUtc": utc_now(),  # noqa: F821
        "environment": {},
        "timings": {},
        "extracts": [],
        "tables": [],
        "notes": [],
    }
    root = "abfss://%s@onelake.dfs.fabric.microsoft.com/%s" % (config["workspaceId"], config["lakehouseId"])

    def onelake(relative):
        return root + "/" + relative.lstrip("/")

    try:
        spark_session = globals()["spark"]
        spark_session.conf.set("spark.sql.session.timeZone", "UTC")
        result["environment"]["spark"] = spark_session.version
        result["environment"]["python"] = sys.version.split()[0]  # noqa: F821
        for entry in config["tables"]:
            record = bind_table(spark_session, onelake, entry)
            result["tables"].append(record)
            for key, seconds in record["timings"].items():
                result["timings"][key] = round(result["timings"].get(key, 0.0) + seconds, 3)
        failed = [t for t in result["tables"] if t["status"] != "succeeded"]
        result["status"] = "failed" if failed else "succeeded"
    except Exception as error:
        result["status"] = "failed"
        result["error"] = {"message": "%s: %s" % (type(error).__name__, error),
                           "traceback": traceback.format_exc()[-8000:]}
    result["finishedUtc"] = utc_now()  # noqa: F821
    result["timings"]["total"] = round(time.perf_counter() - started, 3)
    write_result(config, result)  # noqa: F821
    if result["status"] != "succeeded":
        raise RuntimeError("binding %s failed; see %s" % (config["bindingId"], config["resultPath"]))
    return result


bind_main(CONFIG)  # noqa: F821
