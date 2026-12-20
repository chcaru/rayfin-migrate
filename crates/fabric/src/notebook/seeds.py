# Seed tables of the derive step: data the derive SQL reads that is not staged from the workbook
# (the bundled gazetteer of generated map coordinates, docs/spikes/maps.md). The caller uploads
# each seed beside the run as a UTF-8, tab-separated file with a header row and no quoting; the
# derive program calls register_seeds before any statement runs, which registers each seed as a
# temporary view under the table's name, so the derive SQL reads it as it reads a staged table.
# Prepended to the derive program only when the plan has seeds, so that the derive notebook of
# every other model is unchanged.
#
# Nothing is dropped silently: the file is parsed strictly (a malformed row is an error, not a
# row of nulls), and the rows read are counted against the rows the caller wrote. A seed that is
# missing, empty, truncated or misparsed fails the derive step with an error naming it, before
# any model table is written.


class SeedError(Exception):
    pass


def register_seeds(config, spark_session, records):
    root = "abfss://%s@onelake.dfs.fabric.microsoft.com/%s" % (config["workspaceId"], config["lakehouseId"])
    for seed in config.get("seeds", []):
        record = {"table": seed["table"], "path": seed["path"], "expectedRows": seed["rows"]}
        records.append(record)
        try:
            frame = (spark_session.read.option("header", "true").option("sep", "\t").option("quote", "")
                     .option("encoding", "UTF-8").option("mode", "FAILFAST").schema(seed["schema"])
                     .csv(root + "/" + seed["path"]))
            frame.createOrReplaceTempView(seed["table"])
            required = seed.get("required", [])
            counts = ["COUNT(*)"] + ["COUNT(`%s`)" % c for c in required]
            row = spark_session.sql("SELECT %s FROM `%s`" % (", ".join(counts), seed["table"])).collect()[0]
        except Exception as error:
            record["error"] = "%s: %s" % (type(error).__name__, error)
            raise SeedError("the seed table %s cannot be read from %s: %s" % (
                seed["table"], seed["path"], record["error"]))
        record["rows"] = row[0]
        if row[0] != seed["rows"]:
            raise SeedError("the seed table %s has %d rows; its file %s was written with %d" % (
                seed["table"], row[0], seed["path"], seed["rows"]))
        for column, n in zip(required, row[1:]):
            if n != row[0]:
                raise SeedError("the seed table %s has %d rows without a %s; every row of %s has one" % (
                    seed["table"], row[0] - n, column, seed["path"]))