"""Package the generated workbooks as .twbx files with Hyper extracts.

Run where Python and the Tableau Hyper API are available (``pip install tableauhyperapi``,
or ``pip install --target <dir> tableauhyperapi`` and that directory on ``PYTHONPATH``):

    python build_twbx.py                  # every *.json package spec beside this script
    python build_twbx.py <dir>            # every *.json package spec in <dir>
    python build_twbx.py <dir>/x.json     # one package spec

A package spec (``conformance.json``, ``relationships.json``, ...; written by
``cargo xtask conformance write``, which takes ``--out <dir>`` and ``--option`` to change a
format guess) names its workbook, its data, the extracts each data source has and the
tables of each, the text collation, and any CSV files to package beside them. The script
writes each extract with the Hyper API into the ``Extract`` schema, then zips the workbook,
its extracts and those files into ``<workbook>.twbx`` beside the spec. Everything it reads
is committed and synthetic; the output is not committed. Hyper's own log goes to a
temporary directory that is removed afterwards.
"""

import datetime
import glob
import json
import os
import shutil
import sys
import tempfile
import zipfile

from tableauhyperapi import (
    Connection,
    CreateMode,
    HyperProcess,
    Inserter,
    NULLABLE,
    SchemaName,
    SqlType,
    TableDefinition,
    TableName,
    Telemetry,
)

HERE = os.path.dirname(os.path.abspath(__file__))

TYPES = {
    "integer": SqlType.big_int,
    "real": SqlType.double,
    "string": SqlType.text,
    "boolean": SqlType.bool,
    "date": SqlType.date,
    "datetime": SqlType.timestamp,
}


def value(v, t):
    if v is None:
        return None
    if t == "date":
        return datetime.date.fromisoformat(v)
    if t == "datetime":
        return datetime.datetime.fromisoformat(v)
    if t == "real":
        return float(v)
    return v


def definition(name, columns, collation):
    def column(c):
        if c["type"] == "string" and collation != "binary":
            return TableDefinition.Column(
                c["name"], TYPES[c["type"]](), NULLABLE, collation=collation
            )
        return TableDefinition.Column(c["name"], TYPES[c["type"]](), NULLABLE)

    return TableDefinition(TableName("Extract", name), [column(c) for c in columns])


def build(hyper, spec_path, work):
    here = os.path.dirname(os.path.abspath(spec_path))
    with open(spec_path, encoding="utf-8") as f:
        spec = json.load(f)
    collation = spec.get("collation", "binary")
    for extract in spec["extracts"]:
        path = os.path.join(work, *extract["file"].split("/"))
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with Connection(hyper.endpoint, path, CreateMode.CREATE_AND_REPLACE) as c:
            c.catalog.create_schema(SchemaName("Extract"))
            for table in extract["tables"]:
                data = spec["data"][table["data"]]
                columns = data["columns"]
                tdef = definition(table["name"], columns, collation)
                c.catalog.create_table(tdef)
                rows = [
                    [value(v, col["type"]) for v, col in zip(row, columns)]
                    for row in data["rows"]
                ]
                if rows:
                    with Inserter(c, tdef) as inserter:
                        inserter.add_rows(rows)
                        inserter.execute()
    out = os.path.join(here, spec["workbook"].replace(".twb", ".twbx"))
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        z.write(os.path.join(here, spec["workbook"]), spec["workbook"])
        for extract in spec["extracts"]:
            z.write(os.path.join(work, *extract["file"].split("/")), extract["file"])
        for file in spec.get("files", []):
            z.write(os.path.join(here, file["from"]), file["to"])
    print("wrote", out)


def specs(args):
    if not args:
        args = [HERE]
    out = []
    for arg in args:
        if os.path.isdir(arg):
            out.extend(sorted(glob.glob(os.path.join(arg, "*.json"))))
        else:
            out.append(arg)
    return out


def main():
    work = tempfile.mkdtemp()
    try:
        logs = os.path.join(work, "logs")
        os.makedirs(logs)
        with HyperProcess(
            Telemetry.DO_NOT_SEND_USAGE_DATA_TO_TABLEAU, parameters={"log_dir": logs}
        ) as hyper:
            for spec in specs(sys.argv[1:]):
                build(hyper, spec, os.path.join(work, "out", os.path.basename(spec)))
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()