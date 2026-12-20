# The scale fixture of rayfin-migrate (`cargo xtask scale generate`): synthetic Delta tables with
# controlled cardinalities, for benchmarking the query forms and the physical design at scale.
#
# The configuration cell before this one defines CONFIG (see xtask/src/scale.rs). Every value is
# a pure function of the row number and a column's seed (xxhash64), so a table of a given size is
# the same on every run. No value comes from a sample: the names are invented.
#
# Three kinds of job:
# - `tables`: a fact table of N rows and the product dimension (many-to-one on `product_key`),
#   written the way the derive step writes model tables (V-Order on, Delta overwrite); or a
#   table of the rows given in the job (`rows`: the text variants of the collation probe).
# - `variants`: copies of an existing table with one physical lever changed (V-Order off, a sort
#   order, a partitioning, a row-group size, columns dropped), for measuring each lever alone.
# - `counts`: read-only; per text column of existing tables, the exact distinct count and the
#   distinct count after lower-casing (as the staging program records them), so that the
#   `caseVariants` rule can be evaluated on staged copies recorded before it existed.
#
# The result document records, per table written: rows, Delta files and bytes, Parquet row groups
# (read from the footers), the approximate distinct count and the null count of every column,
# and the seconds each write took.

import datetime
import json
import time
import traceback

RESULT_SCHEMA_VERSION = 1
VORDER_SESSION = ("spark.sql.parquet.vorder.enabled", "spark.sql.parquet.vorder.default")
VORDER_WRITER = ("parquet.vorder.enabled", "parquet.vorder.default")
START_DATE = "2015-01-01"
DAYS = 3653  # 2015-01-01 to 2024-12-31
PRODUCTS = 10000
BRANDS = 200
DEPARTMENTS = 20
NOTES = 100000


def utc_now():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def fs():
    try:
        import notebookutils

        return notebookutils.fs
    except ImportError:
        from notebookutils import mssparkutils

        return mssparkutils.fs


def unit(F, seed):
    # A uniform double in [0, 1) from the row number and a per-column seed.
    return (F.abs(F.xxhash64(F.col("id"), F.lit(seed))) % F.lit(1000000007)) / F.lit(1000000007.0)


def customers(rows):
    return int(min(max(rows // 10, 100000), 10000000))


def fact_frame(spark, F, rows, partitions):
    frame = spark.range(0, rows, 1, partitions)
    names = ["region", "category", "product", "customer", "day", "second", "channel_null",
             "channel", "note", "quantity", "amount", "discount_null", "discount", "returned"]
    u = {name: unit(F, seed) for seed, name in enumerate(names, start=1)}
    # Skewed: 40/25/15/12/8 per cent.
    region = (F.when(u["region"] < 0.40, "North").when(u["region"] < 0.65, "South")
              .when(u["region"] < 0.80, "East").when(u["region"] < 0.92, "West")
              .otherwise("Central"))
    # Skewed: the cube of a uniform value puts about 46% of the rows on the first 10% of products.
    product_index = F.floor(F.pow(u["product"], F.lit(3.0)) * PRODUCTS).cast("long")
    customer_index = F.floor(u["customer"] * customers(rows)).cast("long")
    day = F.floor(u["day"] * DAYS).cast("int")
    sold_on = F.date_add(F.lit(START_DATE).cast("date"), day)
    seconds = F.floor(u["second"] * 86400).cast("long")
    sold_at = (F.unix_timestamp(sold_on.cast("timestamp")) + seconds).cast("timestamp")
    date_key = F.year(sold_on) * 10000 + F.month(sold_on) * 100 + F.dayofmonth(sold_on)
    quantity = (F.floor(u["quantity"] * 100) + 1).cast("long")
    channel = (F.when(u["channel_null"] < 0.20, F.lit(None).cast("string"))
               .when(u["channel"] < 0.50, "Retail").when(u["channel"] < 0.85, "Wholesale")
               .otherwise("Internal"))
    note = F.format_string(
        "Note %06d: the quick brown fox jumps over the lazy dog while the "
        "five boxing wizards jump quickly over the sphinx of black quartz",
        F.floor(u["note"] * NOTES).cast("int"))
    discount = (F.when(u["discount_null"] < 0.10, F.lit(None).cast("double"))
                .otherwise(F.round(u["discount"] * 0.5, 2)))
    returned = (F.when(u["returned"] < 0.10, F.lit(None).cast("boolean"))
                .otherwise(u["returned"] < 0.15))
    return frame.select(
        F.col("id").alias("order_id"),
        region.alias("region"),
        F.format_string("Category %02d", F.floor(u["category"] * 50).cast("int")).alias("category"),
        F.format_string("Product %05d", product_index).alias("product"),
        (product_index + 1).alias("product_key"),
        F.format_string("C%08d", customer_index).alias("customer"),
        customer_index.alias("customer_key"),
        sold_on.alias("sold_on"),
        sold_at.alias("sold_at"),
        date_key.cast("int").alias("date_key"),
        F.year(sold_on).cast("int").alias("sold_year"),
        F.trunc(sold_on, "month").alias("sold_month"),
        channel.alias("channel"),
        note.alias("note"),
        quantity.alias("quantity"),
        F.round(quantity * (F.lit(1.0) + u["amount"] * 99), 2).alias("amount"),
        discount.alias("discount"),
        returned.alias("returned"),
    )


def product_frame(spark, F):
    frame = spark.range(0, PRODUCTS, 1, 1)
    return frame.select(
        (F.col("id") + 1).alias("product_key"),
        F.format_string("Product %05d", F.col("id")).alias("product"),
        F.format_string("Brand %03d", (F.col("id") % BRANDS)).alias("brand"),
        F.format_string("Department %02d", (F.col("id") % DEPARTMENTS)).alias("department"),
    )


def set_vorder(spark, on):
    for key in VORDER_SESSION:
        spark.conf.set(key, "true" if on else "false")


def write(spark, frame, path, vorder=True, partition_by=None, block_size=None):
    set_vorder(spark, vorder)
    writer = frame.write.format("delta").mode("overwrite").option("overwriteSchema", "true")
    for option in VORDER_WRITER:
        writer = writer.option(option, "true" if vorder else "false")
    if block_size:
        writer = writer.option("parquet.block.size", str(block_size))
    if partition_by:
        writer = writer.partitionBy(*partition_by)
    writer.save(path)


def describe(spark, F, root, name, with_stats):
    path = root + "/Tables/" + name
    detail = spark.sql("DESCRIBE DETAIL delta.`%s`" % path).collect()[0].asDict()
    frame = spark.read.format("delta").load(path)
    record = {"table": name, "rows": frame.count(), "files": detail.get("numFiles"),
              "bytes": detail.get("sizeInBytes"),
              "partitionColumns": detail.get("partitionColumns")}
    record["rowGroups"] = row_groups(spark, path)
    if with_stats:
        aggs = []
        for column in frame.columns:
            aggs.append(F.approx_count_distinct(column).alias("d_" + column))
            aggs.append(F.sum(F.when(F.col(column).isNull(), 1).otherwise(0)).alias("n_" + column))
        stats = frame.agg(*aggs).collect()[0].asDict()
        record["columns"] = [{"name": c, "approxDistinct": stats["d_" + c],
                              "nulls": stats["n_" + c]} for c in frame.columns]
    return record


def row_groups(spark, path):
    # The row groups of the current version's files, from the Parquet footers (best effort).
    try:
        jvm = spark._jvm
        conf = spark._jsc.hadoopConfiguration()
        reader = jvm.org.apache.parquet.hadoop.ParquetFileReader
        no_filter = jvm.org.apache.parquet.format.converter.ParquetMetadataConverter.NO_FILTER
        files = spark.read.format("delta").load(path).inputFiles()
        sizes = []
        for url in files:
            blocks = reader.readFooter(conf, jvm.org.apache.hadoop.fs.Path(url), no_filter).getBlocks()
            sizes.extend(blocks.get(i).getRowCount() for i in range(blocks.size()))
        return {"files": len(files), "rowGroups": len(sizes),
                "rowsPerGroupMin": min(sizes) if sizes else None,
                "rowsPerGroupMax": max(sizes) if sizes else None}
    except Exception as error:
        return {"error": "%s: %s" % (type(error).__name__, error)}

def run_job(record, action):
    started = time.perf_counter()
    try:
        action(record)
        record["status"] = "succeeded"
    except Exception as error:
        record["status"] = "failed"
        record["error"] = {"message": "%s: %s" % (type(error).__name__, error),
                           "traceback": traceback.format_exc()[-4000:]}
    record["seconds"] = round(time.perf_counter() - started, 3)


def run(config, result):
    from pyspark.sql import functions as F

    spark = globals()["spark"]
    spark.conf.set("spark.sql.session.timeZone", "UTC")
    root = "abfss://%s@onelake.dfs.fabric.microsoft.com/%s" % (
        config["workspaceId"], config["lakehouseId"])
    result["environment"]["spark"] = spark.version

    for job in config.get("tables", []):
        record = {"table": job["table"], "kind": job["kind"], "status": "running"}
        result["tables"].append(record)

        def table(record, job=job):
            started = time.perf_counter()
            if job["kind"] == "fact":
                frame = fact_frame(spark, F, int(job["rows"]), int(job["partitions"]))
            elif job["kind"] == "rows":
                # Rows given in the job, in order, in one file (the collation probe).
                frame = spark.createDataFrame(job["values"], job["schema"]).coalesce(1)
            else:
                frame = product_frame(spark, F)
            write(spark, frame, root + "/Tables/" + job["table"])
            record["writeSeconds"] = round(time.perf_counter() - started, 3)
            record.update(describe(spark, F, root, job["table"], job.get("stats", True)))

        run_job(record, table)

    for job in config.get("variants", []):
        record = {"table": job["table"], "kind": "variant", "source": job["source"],
                  "lever": job.get("lever"), "status": "running"}
        result["tables"].append(record)

        def variant(record, job=job):
            started = time.perf_counter()
            frame = spark.read.format("delta").load(root + "/Tables/" + job["source"])
            if job.get("drop"):
                frame = frame.drop(*job["drop"])
            if job.get("sortBy"):
                # One sorted range per output partition, so row groups hold ordered ranges.
                frame = (frame.repartitionByRange(int(job.get("files", 8)), *job["sortBy"])
                         .sortWithinPartitions(*job["sortBy"]))
            elif job.get("files"):
                frame = frame.repartition(int(job["files"]))
            write(spark, frame, root + "/Tables/" + job["table"], vorder=job.get("vorder", True),
                  partition_by=job.get("partitionBy"), block_size=job.get("blockSize"))
            record["writeSeconds"] = round(time.perf_counter() - started, 3)
            record.update(describe(spark, F, root, job["table"], False))

        run_job(record, variant)

    for job in config.get("counts", []):
        record = {"table": job["table"], "kind": "counts", "status": "running"}
        result["tables"].append(record)

        def counts(record, job=job):
            frame = spark.read.format("delta").load(root + "/Tables/" + job["table"])
            columns = job["columns"]
            aggregates = [F.count(F.lit(1)).alias("rows")]
            for i, name in enumerate(columns):
                column = F.col("`%s`" % name.replace("`", "``"))
                aggregates.append(F.countDistinct(column).alias("d%d" % i))
                aggregates.append(F.countDistinct(F.lower(column)).alias("f%d" % i))
            row = frame.agg(*aggregates).collect()[0]
            record["rows"] = row["rows"]
            record["columns"] = [{"name": name, "distinct": row["d%d" % i],
                                  "caseFolded": row["f%d" % i]}
                                 for i, name in enumerate(columns)]

        run_job(record, counts)
    set_vorder(spark, True)


def write_result(config, result):
    text = json.dumps(result, indent=2, sort_keys=True, allow_nan=False, default=str)
    url = "abfss://%s@onelake.dfs.fabric.microsoft.com/%s/%s" % (
        config["workspaceId"], config["lakehouseId"], config["resultPath"].lstrip("/"))
    fs().put(url, text, True)


def main(config):
    started = time.perf_counter()
    result = {"schemaVersion": RESULT_SCHEMA_VERSION, "runId": config.get("runId"),
              "status": "running", "startedUtc": utc_now(), "environment": {}, "tables": []}
    try:
        run(config, result)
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
        raise RuntimeError("the scale job failed; see %s" % config["resultPath"])
    return result


if not globals().get("RFM_NO_MAIN"):
    main(CONFIG)  # noqa: F821
