# rayfin-migrate staging notebook (generated; do not edit in Fabric).
#
# Copies every table of one or more Tableau Hyper extracts, uploaded as files to this lakehouse,
# into Delta tables, and computes the G0 parity statistics on both sides independently: on the
# extract through the Hyper API, and on the Delta table through Spark. The result is one JSON
# document written to CONFIG["resultPath"]; rayfin-migrate reads it back through OneLake and
# decides pass or fail. The notebook itself never decides parity.
#
# CONFIG is defined by the cell above this one.

import datetime
import decimal
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import traceback
import unicodedata

RESULT_SCHEMA_VERSION = 1
MASK64 = (1 << 64) - 1
EPOCH_ORDINAL = datetime.date(1970, 1, 1).toordinal()
MAX_NAME = 120
DEFAULT_SCHEMAS = {"extract", "public"}
GUID_SUFFIX = re.compile(r"_[0-9A-Fa-f]{32}$")
DISPLAY_LIMIT = 256
MEMO_LIMIT = 200_000


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


class Timer:
    """Adds the elapsed seconds of a `with` block to timings[key]."""

    def __init__(self, timings, key):
        self.timings, self.key = timings, key

    def __enter__(self):
        self.start = time.perf_counter()
        return self

    def __exit__(self, *exc):
        elapsed = time.perf_counter() - self.start
        self.timings[self.key] = round(self.timings.get(self.key, 0.0) + elapsed, 3)
        return False


# ---------------------------------------------------------------------------------------------
# Names. A name is NFKD-folded to ASCII, lowercased, every run of other characters becomes "_",
# and leading or trailing "_" are trimmed. Table names are
#   <stagingId>[_<extract>][_<schema>]_<table>
# where <extract> appears only when the workbook has more than one extract, <schema> only when
# it is not "Extract" or "public", and a trailing "_<32 hex digits>" (Tableau's object id) is
# removed from the table name. Names longer than 120 characters keep 111 and get "_<8 hex of
# SHA-256 of the full name>". Collisions, decided in sorted (extract, schema, table) order, get
# "_2", "_3", ...; column names follow the same folding, start with "c_" when they would start
# with a digit, and are "col" when nothing is left.
# ---------------------------------------------------------------------------------------------


def slug(text):
    folded = unicodedata.normalize("NFKD", text).encode("ascii", "ignore").decode("ascii")
    return re.sub(r"[^a-z0-9]+", "_", folded.lower()).strip("_")


def shorten(name, limit=MAX_NAME):
    if len(name) <= limit:
        return name
    digest = hashlib.sha256(name.encode("utf-8")).hexdigest()[:8]
    return name[: limit - 9].rstrip("_") + "_" + digest


def make_unique(name, used):
    candidate, n = name, 2
    while candidate in used:
        suffix = "_%d" % n
        candidate = shorten(name, MAX_NAME - len(suffix)) + suffix
        n += 1
    used.add(candidate)
    return candidate


def table_base_name(staging_id, extract_slug, several_extracts, schema, table):
    parts = [slug(staging_id)]
    if several_extracts:
        parts.append(extract_slug)
    schema_slug = slug(schema)
    if schema_slug and schema_slug not in DEFAULT_SCHEMAS:
        parts.append(schema_slug)
    parts.append(slug(GUID_SUFFIX.sub("", table)) or "table")
    return shorten("_".join(p for p in parts if p))


# ---------------------------------------------------------------------------------------------
# Ownership. Staging overwrites the Delta table it names, so it first decides that a table already
# at that name is a copy this staging id wrote: either the previous result document of this
# staging id names it, or the table's property rfm.stagingId (written by every copy from now on)
# is this staging id. A table that is neither is refused, never overwritten: the lakehouse may hold
# tables that are not ours.
# ---------------------------------------------------------------------------------------------

OWNER_PROPERTY = "rfm.stagingId"


def may_overwrite(name, staging_id, previous_tables, owner):
    """Whether staging may write the table `name`. `owner` is None when no table is there, else
    the value of its rfm.stagingId property ("" when it has none or cannot be read)."""
    if owner is None:
        return True
    return name in previous_tables or owner == staging_id


def table_owner(spark_session, path):
    """None when nothing is at `path`; else the table's rfm.stagingId, "" when it has none or is
    not a Delta table that can be described."""
    if not fs().exists(path):
        return None
    try:
        detail = spark_session.sql("DESCRIBE DETAIL delta.`%s`" % path).collect()[0]
        return (detail["properties"] or {}).get(OWNER_PROPERTY, "")
    except Exception:
        return ""


def sql_text(value):
    return "'" + value.replace("\\", "\\\\").replace("'", "\\'") + "'"


def column_base_name(name):
    s = slug(name) or "col"
    if s[0].isdigit():
        s = "c_" + s
    return shorten(s)


# ---------------------------------------------------------------------------------------------
# Types. For every Hyper column: the Delta (Spark SQL) type, how faithful the mapping is
# ("exact", "noted", "converted"), the Hyper expression that produces the copied value, and the
# canonical kind used by the checksum. "unsupported" columns are not copied and make the
# staging incomplete.
# ---------------------------------------------------------------------------------------------


def map_type(sql_type):
    tag = sql_type.tag.name
    text = 'CAST({c} AS TEXT)'
    if tag == "BOOL":
        return ("boolean", "exact", "{c}", "bool", None)
    if tag == "SMALL_INT":
        return ("short", "exact", "{c}", "int", None)
    if tag == "INT":
        return ("int", "exact", "{c}", "int", None)
    if tag == "BIG_INT":
        return ("long", "exact", "{c}", "int", None)
    if tag == "NUMERIC":
        p, s = sql_type.precision, sql_type.scale
        if p is None or s is None or p > 38:
            return (None, "unsupported", None, None, "NUMERIC(%s, %s) exceeds Spark's decimal(38)" % (p, s))
        return ("decimal(%d,%d)" % (p, s), "exact", "{c}", "decimal", None)
    if tag == "DOUBLE":
        return ("double", "exact", "{c}", "float", None)
    if tag == "FLOAT":
        return ("float", "exact", "{c}", "float", None)
    if tag == "OID":
        return ("long", "converted", "CAST(CAST({c} AS TEXT) AS BIGINT)", "int",
                "OID (unsigned 32-bit) stored as long")
    if tag in ("TEXT", "VARCHAR"):
        return ("string", "exact", "{c}", "string", None)
    if tag == "CHAR":
        # The Hyper API pads CHAR(n) values with blanks but COPY ... TO parquet does not; casting
        # to TEXT gives the unpadded value on both paths.
        return ("string", "converted", text, "string",
                "CHAR(n) stored as text without trailing blanks; the length is not enforced")
    if tag == "JSON":
        return ("string", "converted", text, "string", "JSON stored as its text")
    if tag == "BYTES":
        return ("binary", "exact", "{c}", "binary", None)
    if tag == "DATE":
        return ("date", "exact", "{c}", "date", None)
    if tag == "TIMESTAMP":
        return ("timestamp", "noted", "{c}", "timestamp",
                "timestamp without time zone: the wall-clock value is stored as a UTC instant")
    if tag == "TIMESTAMP_TZ":
        return ("timestamp", "exact", "{c}", "timestamp", None)
    if tag == "TIME":
        return ("string", "converted", text, "string",
                "TIME stored as Hyper's text form HH:MM:SS[.ffffff]; Delta has no time type")
    if tag == "INTERVAL":
        return ("string", "converted", text, "string", "INTERVAL stored as ISO 8601 duration text")
    if tag == "TABGEOGRAPHY":
        return ("string", "converted", text, "string",
                "geography stored as WKT text as Hyper renders it (7 decimal places)")
    return (None, "unsupported", None, None, "Hyper type %s has no Delta mapping" % sql_type)


# ---------------------------------------------------------------------------------------------
# Checksums. Every non-null value is turned into canonical bytes, tag + payload:
#   int, date (days since 1970-01-01), timestamp (microseconds since 1970-01-01T00:00:00 UTC):
#       "i" / "d" / "t" + decimal digits
#   float (DOUBLE and FLOAT, FLOAT widened exactly): "f" + 8 bytes IEEE 754 big-endian, every NaN
#       as 0x7ff8000000000000; -0.0 stays distinct from 0.0
#   decimal: "n" + plain decimal text without trailing fractional zeros ("-0" becomes "0")
#   string: "s" + UTF-8; binary: "x" + bytes; bool: "b0" / "b1"
# The value hash is the 8-byte BLAKE2b digest of the canonical bytes, read as an unsigned
# big-endian integer. A column checksum is the sum of its value hashes modulo 2^64: independent
# of row order, sensitive to duplicates, and NULLs are counted separately. The row checksum is
# the sum modulo 2^64 of BLAKE2b over the concatenation, per column, of 0x00 for NULL or 0x01 +
# the value digest, which also catches values moved between rows. Both sides run this same code
# on plain Python values; only the conversion from each engine's values differs.
# ---------------------------------------------------------------------------------------------

CANON_NAN = b"f" + bytes.fromhex("7ff8000000000000")
KIND_TAG = {"int": b"i", "date": b"d", "timestamp": b"t"}


def decimal_text(value):
    text = format(value, "f")
    if "." in text:
        text = text.rstrip("0").rstrip(".")
    if text in ("-0", ""):
        text = "0"
    return text


def canonical(kind, value):
    if kind == "float":
        if value != value:
            return CANON_NAN
        return b"f" + struct.pack(">d", value)
    tag = KIND_TAG.get(kind)
    if tag is not None:
        return tag + str(int(value)).encode("ascii")
    if kind == "string":
        return b"s" + value.encode("utf-8", "surrogatepass")
    if kind == "decimal":
        return b"n" + decimal_text(value).encode("ascii")
    if kind == "binary":
        return b"x" + bytes(value)
    if kind == "bool":
        return b"b1" if value else b"b0"
    raise ValueError("unknown kind %r" % kind)


def new_accumulator(n):
    return {"rows": 0, "rowSum": 0, "sums": [0] * n}


def consume(acc, kinds, rows):
    """Adds rows (tuples of canonical-ready Python values, None for NULL) to acc."""
    n = len(kinds)
    memos = [{} for _ in range(n)]
    sums = acc["sums"]
    row_sum = acc["rowSum"]
    count = acc["rows"]
    blake = hashlib.blake2b
    columns = range(n)
    floats = [k == "float" for k in kinds]
    for row in rows:
        count += 1
        parts = []
        for i in columns:
            value = row[i]
            if value is None:
                parts.append(b"\x00")
                continue
            memo = memos[i]
            # 0.0 == -0.0 and NaN != NaN as dictionary keys, so floats are keyed by their bytes.
            key = canonical("float", value) if floats[i] else value
            hit = memo.get(key)
            if hit is None:
                digest = blake(key if floats[i] else canonical(kinds[i], value), digest_size=8).digest()
                hit = (digest, int.from_bytes(digest, "big"))
                if len(memo) >= MEMO_LIMIT:
                    memo.clear()
                memo[key] = hit
            sums[i] = (sums[i] + hit[1]) & MASK64
            parts.append(b"\x01" + hit[0])
        row_sum = (row_sum + int.from_bytes(blake(b"".join(parts), digest_size=8).digest(), "big")) & MASK64
    acc["rows"] = count
    acc["rowSum"] = row_sum


def merge(total, part):
    total["rows"] += part["rows"]
    total["rowSum"] = (total["rowSum"] + part["rowSum"]) & MASK64
    total["sums"] = [(a + b) & MASK64 for a, b in zip(total["sums"], part["sums"])]


def days_of(value):
    return datetime.date(value.year, value.month, value.day).toordinal() - EPOCH_ORDINAL


def micros_of(value):
    """Microseconds since the epoch of a Hyper Timestamp's fields (UTC for TIMESTAMP_TZ)."""
    return (((days_of(value) * 24 + value.hour) * 60 + value.minute) * 60 + value.second) * 1_000_000 + value.microsecond


def display(kind, value):
    """The text shown for a min or max, identical on both sides for equal values."""
    if value is None:
        return None
    if kind == "date":
        return datetime.date.fromordinal(int(value) + EPOCH_ORDINAL).isoformat()
    if kind == "timestamp":
        moment = datetime.datetime(1970, 1, 1) + datetime.timedelta(microseconds=int(value))
        return moment.strftime("%Y-%m-%dT%H:%M:%S.%f")
    if kind == "float":
        return repr(float(value))
    if kind == "decimal":
        return decimal_text(value)
    if kind == "int":
        return str(int(value))
    if kind == "string":
        return value if len(value) <= DISPLAY_LIMIT else value[:DISPLAY_LIMIT] + "..."
    return str(value)


ORDERED = {"int", "float", "decimal", "string", "date", "timestamp"}


def column_stats(columns, rows, row_sum, sums, nulls, distincts, mins, maxs):
    stats = {"rowCount": rows, "rowChecksum": "%016x" % row_sum, "columns": []}
    for i, column in enumerate(columns):
        kind = column["kind"]
        stats["columns"].append({
            "name": column["deltaName"],
            "nullCount": nulls[i],
            "distinctCount": distincts[i],
            "min": display(kind, mins[i]) if kind in ORDERED else None,
            "max": display(kind, maxs[i]) if kind in ORDERED else None,
            "checksum": "%016x" % sums[i],
        })
    return stats


# ---------------------------------------------------------------------------------------------
# Extract side (Hyper API)
# ---------------------------------------------------------------------------------------------


def hyper_value_converter(kind):
    if kind == "date":
        return lambda v: None if v is None else days_of(v)
    if kind == "timestamp":
        return lambda v: None if v is None else micros_of(v)
    return None


def hyper_projection(columns, quote):
    return ", ".join("%s AS %s" % (c["projection"].format(c=quote(c["source"])), quote(c["alias"])) for c in columns)


def hyper_stats(connection, table_sql, columns, quote):
    projection = hyper_projection(columns, quote)
    aggregates = ["COUNT(*)"]
    for c in columns:
        ref = quote(c["alias"])
        if c["kind"] == "string":
            ref = '%s COLLATE "binary"' % ref
        aggregates.append("COUNT(%s)" % ref)
        aggregates.append("COUNT(DISTINCT %s)" % ref)
        if c["kind"] in ORDERED:
            aggregates.append("MIN(%s)" % ref)
            aggregates.append("MAX(%s)" % ref)
    query = "SELECT %s FROM (SELECT %s FROM %s) AS s" % (", ".join(aggregates), projection, table_sql)
    row = connection.execute_list_query(query)[0]
    total = row[0]
    nulls, distincts, mins, maxs = [], [], [], []
    position = 1
    for c in columns:
        nulls.append(total - row[position])
        distincts.append(row[position + 1])
        position += 2
        if c["kind"] in ORDERED:
            convert = hyper_value_converter(c["kind"]) or (lambda v: v)
            mins.append(convert(row[position]))
            maxs.append(convert(row[position + 1]))
            position += 2
        else:
            mins.append(None)
            maxs.append(None)

    kinds = [c["kind"] for c in columns]
    converters = [hyper_value_converter(k) for k in kinds]
    acc = new_accumulator(len(columns))
    query = "SELECT %s FROM %s" % (projection, table_sql)

    def rows(result):
        if not any(converters):
            for row in result:
                yield row
            return
        for row in result:
            yield [conv(v) if conv else v for conv, v in zip(converters, row)]

    with connection.execute_query(query) as result:
        consume(acc, kinds, rows(result))
    if acc["rows"] != total:
        raise RuntimeError("row count changed while reading the extract (%d, then %d)" % (total, acc["rows"]))
    return column_stats(columns, acc["rows"], acc["rowSum"], acc["sums"], nulls, distincts, mins, maxs)


def candidate_key_hyper(connection, table_sql, columns, quote, key_columns):
    by_source = {c["source"]: c for c in columns}
    refs = []
    for name in key_columns:
        c = by_source[name]
        ref = quote(c["alias"])
        refs.append('%s COLLATE "binary"' % ref if c["kind"] == "string" else ref)
    projection = hyper_projection(columns, quote)
    inner = "(SELECT %s FROM %s) AS s" % (projection, table_sql)
    duplicates = connection.execute_scalar_query(
        "SELECT COUNT(*) FROM (SELECT 1 FROM %s GROUP BY %s HAVING COUNT(*) > 1) AS d" % (inner, ", ".join(refs)))
    null_rows = connection.execute_scalar_query(
        "SELECT COUNT(*) FROM %s WHERE %s" % (inner, " OR ".join("%s IS NULL" % quote(by_source[n]["alias"]) for n in key_columns)))
    return duplicates, null_rows


# ---------------------------------------------------------------------------------------------
# Delta side (Spark)
# ---------------------------------------------------------------------------------------------


def arrow_column_values(array, kind):
    import pyarrow as pa

    if kind == "date":
        return array.cast(pa.int32()).to_pylist()
    if kind == "timestamp":
        return array.cast(pa.int64()).to_pylist()
    return array.to_pylist()


def delta_checksums(df, columns):
    kinds = [c["kind"] for c in columns]
    names = [c["deltaName"] for c in columns]

    def partial(batches):
        import pickle

        import pyarrow as pa

        acc = new_accumulator(len(kinds))
        for batch in batches:
            values = [arrow_column_values(batch.column(i), kinds[i]) for i in range(len(kinds))]
            consume(acc, kinds, zip(*values) if values else ([] for _ in range(batch.num_rows)))
        yield pa.RecordBatch.from_pydict({"part": [pickle.dumps(acc)]}, schema=pa.schema([("part", pa.binary())]))

    import pickle

    total = new_accumulator(len(kinds))
    for row in df.select(*["`%s`" % n for n in names]).mapInArrow(partial, "part binary").collect():
        merge(total, pickle.loads(row["part"]))
    return total


def delta_stats(spark, path, columns):
    from pyspark.sql import functions as F

    df = spark.read.format("delta").load(path)
    aggregates = [F.count(F.lit(1))]
    for c in columns:
        col = F.col("`%s`" % c["deltaName"])
        aggregates.append(F.count(col))
        aggregates.append(F.countDistinct(col))
        if c["kind"] in ORDERED:
            ordered = F.unix_date(col) if c["kind"] == "date" else F.unix_micros(col) if c["kind"] == "timestamp" else col
            aggregates.append(F.min(ordered))
            aggregates.append(F.max(ordered))
    row = df.agg(*aggregates).collect()[0]
    total = row[0]
    nulls, distincts, mins, maxs = [], [], [], []
    position = 1
    for c in columns:
        nulls.append(total - row[position])
        distincts.append(row[position + 1])
        position += 2
        if c["kind"] in ORDERED:
            mins.append(row[position])
            maxs.append(row[position + 1])
            position += 2
        else:
            mins.append(None)
            maxs.append(None)
    acc = delta_checksums(df, columns)
    if acc["rows"] != total:
        raise RuntimeError("row count changed while reading the Delta table (%d, then %d)" % (total, acc["rows"]))
    return column_stats(columns, acc["rows"], acc["rowSum"], acc["sums"], nulls, distincts, mins, maxs)


def candidate_key_delta(spark, path, columns, key_columns):
    from pyspark.sql import functions as F

    by_source = {c["source"]: c for c in columns}
    names = [by_source[n]["deltaName"] for n in key_columns]
    df = spark.read.format("delta").load(path)
    duplicates = df.groupBy(*["`%s`" % n for n in names]).count().where(F.col("count") > 1).count()
    condition = None
    for n in names:
        test = F.col("`%s`" % n).isNull()
        condition = test if condition is None else (condition | test)
    null_rows = df.where(condition).count()
    return duplicates, null_rows


# ---------------------------------------------------------------------------------------------
# Orchestration
# ---------------------------------------------------------------------------------------------


def fs():
    try:
        import notebookutils

        return notebookutils.fs
    except ImportError:
        from notebookutils import mssparkutils

        return mssparkutils.fs


def ensure_hyper_api(config, result):
    timings = result["timings"]
    install = {"package": config["hyperApi"]["package"], "requested": config["hyperApi"]["version"]}
    result["environment"]["hyperApiInstall"] = install
    with Timer(timings, "install"):
        try:
            import tableauhyperapi  # noqa: F401

            install["method"] = "preinstalled"
        except ImportError:
            target = os.path.join(tempfile.gettempdir(), "rfm", "pylib")
            spec = "%s==%s" % (config["hyperApi"]["package"], config["hyperApi"]["version"])
            completed = subprocess.run(
                [sys.executable, "-m", "pip", "install", "--quiet", "--disable-pip-version-check",
                 "--no-input", "--target", target, spec],
                capture_output=True, text=True)
            install["method"] = "pip --target (driver only)"
            if completed.returncode != 0:
                raise RuntimeError("pip install %s failed (%d): %s" % (spec, completed.returncode, completed.stderr[-2000:]))
            if target not in sys.path:
                sys.path.insert(0, target)
            import tableauhyperapi  # noqa: F401
    import tableauhyperapi

    install["version"] = getattr(tableauhyperapi, "__version__", None)
    install["seconds"] = timings["install"]


def read_previous(config, onelake):
    """The table names a previous run for this staging id wrote, so stale ones can be removed."""
    local = os.path.join(tempfile.gettempdir(), "rfm", config["stagingId"], "previous-g0.json")
    try:
        if os.path.exists(local):
            os.remove(local)
        fs().cp(onelake(config["resultPath"]), "file:" + local)
        with open(local, encoding="utf-8") as f:
            previous = json.load(f)
        return [t["deltaTable"] for t in previous.get("tables", []) if t.get("deltaTable")]
    except Exception:
        return []


def stage(config, result):
    from tableauhyperapi import Connection, CreateMode, HyperProcess, Telemetry, TableName, escape_name

    root = "abfss://%s@onelake.dfs.fabric.microsoft.com/%s" % (config["workspaceId"], config["lakehouseId"])

    def onelake(relative):
        return root + "/" + relative.lstrip("/")

    spark_session = globals()["spark"]
    spark_session.conf.set("spark.sql.session.timeZone", "UTC")
    for key in ("datetimeRebaseModeInRead", "datetimeRebaseModeInWrite", "int96RebaseModeInRead", "int96RebaseModeInWrite"):
        spark_session.conf.set("spark.sql.parquet." + key, "CORRECTED")
    result["environment"]["spark"] = spark_session.version
    result["environment"]["python"] = sys.version.split()[0]

    timings = result["timings"]
    previous_tables = read_previous(config, onelake)
    work = os.path.join(tempfile.gettempdir(), "rfm", config["stagingId"])
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work, exist_ok=True)
    several = len(config["extracts"]) > 1
    used_tables = set()
    keys_by_table = {}
    for key in config.get("candidateKeys", []):
        keys_by_table.setdefault(key["table"], []).append(key["columns"])
    parquet_dir = config["stagingDir"].rstrip("/") + "/parquet"

    def quote(name):
        return escape_name(name)

    with HyperProcess(Telemetry.DO_NOT_SEND_USAGE_DATA_TO_TABLEAU,
                      parameters={"log_dir": work}) as hyper:
        for extract in config["extracts"]:
            entry = {"asset": extract["asset"], "path": extract["path"], "tables": []}
            result["extracts"].append(entry)
            local = os.path.join(work, extract["slug"] + ".hyper")
            with Timer(timings, "download"):
                fs().cp(onelake(extract["path"]), "file:" + local)
            entry["bytes"] = os.path.getsize(local)
            with Connection(hyper.endpoint, local, CreateMode.NONE) as connection:
                catalog = connection.catalog
                found = []
                for schema in sorted(catalog.get_schema_names(), key=lambda s: s.name.unescaped):
                    for table in sorted(catalog.get_table_names(schema), key=lambda t: t.name.unescaped):
                        found.append((schema.name.unescaped, table.name.unescaped))
                for schema_name, table_name in found:
                    entry["tables"].append("%s.%s" % (schema_name, table_name))
                    record = {
                        "extract": extract["asset"],
                        "schema": schema_name,
                        "table": table_name,
                        "status": "running",
                        "timings": {},
                        "columns": [],
                    }
                    result["tables"].append(record)
                    try:
                        stage_table(spark_session, connection, quote, TableName(schema_name, table_name),
                                    record, extract, several, used_tables, keys_by_table, onelake, parquet_dir, work, config,
                                    previous_tables)
                        record["status"] = "succeeded"
                    except Exception as error:
                        record["status"] = "failed"
                        record["error"] = {"message": "%s: %s" % (type(error).__name__, error),
                                           "traceback": traceback.format_exc()[-4000:]}
                    for key, seconds in record["timings"].items():
                        timings[key] = round(timings.get(key, 0.0) + seconds, 3)
            os.remove(local)

    current = {t.get("deltaTable") for t in result["tables"]}
    prefix = slug(config["stagingId"]) + "_"
    removed = []
    for name in sorted(set(previous_tables) - current):
        if name and name.startswith(prefix):
            try:
                fs().rm(onelake("Tables/" + name), True)
                removed.append(name)
            except Exception as error:
                result["notes"].append("could not remove the stale table %s: %s" % (name, error))
    result["removedTables"] = removed
    if not config.get("keepIntermediate", False):
        try:
            fs().rm(onelake(parquet_dir), True)
        except Exception:
            pass
    shutil.rmtree(work, ignore_errors=True)


def stage_table(spark_session, connection, quote, table_name, record, extract, several, used_tables,
                keys_by_table, onelake, parquet_dir, work, config, previous_tables):
    from pyspark.sql import functions as F

    t = record["timings"]
    definition = connection.catalog.get_table_definition(table_name)
    table_sql = str(table_name)
    delta_name = make_unique(table_base_name(config["stagingId"], extract["slug"], several,
                                             record["schema"], record["table"]), used_tables)
    path = onelake("Tables/" + delta_name)
    owner = table_owner(spark_session, path)
    if not may_overwrite(delta_name, config["stagingId"], previous_tables, owner):
        # Not recorded as deltaTable: a later run would read the name from this result document
        # and take the table for its own.
        record["refusedTable"] = delta_name
        raise RuntimeError(
            "Tables/%s exists and is not a copy of staging id %s: no result document of this staging "
            "id names it and its %s property is %s; staging does not overwrite it. Remove or rename "
            "that table, or choose another staging id" % (
                delta_name, config["stagingId"], OWNER_PROPERTY, repr(owner) if owner else "absent"))
    record["deltaTable"] = delta_name
    used_columns = set()
    copied = []
    for index, column in enumerate(definition.columns):
        source = column.name.unescaped
        delta_type, mapping, projection, kind, note = map_type(column.type)
        info = {
            "name": source,
            "hyperType": str(column.type),
            "nullable": str(column.nullability) != "Nullability.NOT_NULLABLE",
            "collation": column.collation,
            "mapping": mapping,
        }
        if note:
            info["note"] = note
        if mapping != "unsupported":
            info["deltaName"] = make_unique(column_base_name(source), used_columns)
            info["deltaType"] = delta_type
            copied.append({"source": source, "alias": "c%d" % index, "projection": projection,
                           "kind": kind, "deltaName": info["deltaName"], "deltaType": delta_type})
        record["columns"].append(info)
    if not copied:
        raise RuntimeError("no column of this table can be copied")

    local_parquet = os.path.join(work, delta_name + ".parquet")
    with Timer(t, "export"):
        connection.execute_command("COPY (SELECT %s FROM %s) TO %s WITH (FORMAT PARQUET)" % (
            hyper_projection(copied, quote), table_sql, "'" + local_parquet.replace("'", "''") + "'"))
    record["parquetBytes"] = os.path.getsize(local_parquet)
    remote_parquet = onelake(parquet_dir + "/" + delta_name + ".parquet")
    with Timer(t, "upload"):
        fs().cp("file:" + local_parquet, remote_parquet)
    os.remove(local_parquet)

    # Spark's vectorized parquet reader intermittently fails (ArrayIndexOutOfBoundsException) on
    # the INT64 timestamp pages of parquet files written by Hyper; the page layout differs from one
    # export to the next. pyarrow and the row-based reader read the same files correctly, so the
    # Hyper parquet is read with the row-based reader. The setting is lazy: it must hold while the
    # write action runs.
    vectorized = spark_session.conf.get("spark.sql.parquet.enableVectorizedReader", None)
    spark_session.conf.set("spark.sql.parquet.enableVectorizedReader", "false")
    try:
        with Timer(t, "write"):
            frame = spark_session.read.parquet(remote_parquet)
            frame = frame.select(*[F.col("`%s`" % c["alias"]).cast(c["deltaType"]).alias(c["deltaName"]) for c in copied])
            (frame.write.format("delta").mode("overwrite").option("overwriteSchema", "true").save(path))
            spark_session.sql("ALTER TABLE delta.`%s` SET TBLPROPERTIES (%s = %s)" % (
                path, sql_text(OWNER_PROPERTY), sql_text(config["stagingId"])))
    finally:
        if vectorized is None:
            spark_session.conf.unset("spark.sql.parquet.enableVectorizedReader")
        else:
            spark_session.conf.set("spark.sql.parquet.enableVectorizedReader", vectorized)

    with Timer(t, "g0Extract"):
        record["extractStats"] = hyper_stats(connection, table_sql, copied, quote)
    with Timer(t, "g0Delta"):
        record["deltaStats"] = delta_stats(spark_session, path, copied)

    keys = keys_by_table.get("%s.%s" % (record["schema"], record["table"]), []) + keys_by_table.get(record["table"], [])
    record["candidateKeys"] = []
    known = {c["source"] for c in copied}
    for key_columns in keys:
        check = {"columns": key_columns}
        missing = [n for n in key_columns if n not in known]
        if missing:
            check["error"] = "unknown or uncopied columns: %s" % ", ".join(missing)
        else:
            with Timer(t, "g0Extract"):
                check["extractDuplicateGroups"], check["extractNullRows"] = candidate_key_hyper(
                    connection, table_sql, copied, quote, key_columns)
            with Timer(t, "g0Delta"):
                check["deltaDuplicateGroups"], check["deltaNullRows"] = candidate_key_delta(
                    spark_session, path, copied, key_columns)
        record["candidateKeys"].append(check)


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
        "runId": config.get("runId"),
        "inputKey": config.get("inputKey"),
        "status": "running",
        "startedUtc": utc_now(),
        "environment": {},
        "timings": {},
        "extracts": [],
        "tables": [],
        "notes": [],
    }
    try:
        ensure_hyper_api(config, result)
        stage(config, result)
        failed = [t for t in result["tables"] if t["status"] != "succeeded"]
        result["status"] = "failed" if failed else "succeeded"
    except Exception as error:
        result["status"] = "failed"
        result["error"] = {"message": "%s: %s" % (type(error).__name__, error),
                           "traceback": traceback.format_exc()[-8000:]}
    result["finishedUtc"] = utc_now()
    result["timings"]["total"] = round(time.perf_counter() - started, 3)
    write_result(config, result)
    if result["status"] != "succeeded":
        raise RuntimeError("staging %s failed; see %s" % (config["stagingId"], config["resultPath"]))
    return result


if not globals().get("RFM_NO_MAIN"):
    main(CONFIG)  # noqa: F821
