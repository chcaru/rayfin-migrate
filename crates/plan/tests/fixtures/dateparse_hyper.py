"""Measure how Tableau's extract engine, Hyper, reads text with DATEPARSE.

Run where Python and the Tableau Hyper API are available (``pip install tableauhyperapi``,
or ``pip install --target <dir> tableauhyperapi`` and that directory on ``PYTHONPATH``):

    python dateparse_hyper.py

For every pattern and text of ``dateparse_cases.json`` beside this script, and in each locale
the planner maps names for, it asks Hyper for ``tableau.dateparse(pattern, text)`` (the function
Tableau's ``DATEPARSE`` runs on an extract) and writes ``dateparse_hyper.json`` beside it: by
locale, pattern and text, the year, month, day, hour, minute and second of the value, null, or
the first line of the error Hyper raised. The unit tests of ``crates/plan/src/dateparse.rs``
check the planner's reading of every mapped pattern against it. Every text is invented. Hyper's
own log goes to a temporary directory that is removed afterwards.
"""

import json
import os
import shutil
import tempfile

import tableauhyperapi
from tableauhyperapi import Connection, HyperProcess, Telemetry

HERE = os.path.dirname(os.path.abspath(__file__))
LOCALES = ["en_US", "en_GB"]
PARTS = ["YEAR", "MONTH", "DAY", "HOUR", "MINUTE", "SECOND"]


def quoted(text):
    return "'" + text.replace("'", "''") + "'"


def main():
    with open(os.path.join(HERE, "dateparse_cases.json"), encoding="utf-8") as f:
        cases = json.load(f)
    parts = ", ".join(f"CAST(FLOOR(EXTRACT({p} FROM v)) AS BIGINT)" for p in PARTS)
    out = {"hyperApi": tableauhyperapi.__version__, "locales": {}}
    logs = tempfile.mkdtemp()
    try:
        with HyperProcess(
            Telemetry.DO_NOT_SEND_USAGE_DATA_TO_TABLEAU, parameters={"log_dir": logs}
        ) as hyper, Connection(hyper.endpoint) as c:
            for locale in LOCALES:
                c.execute_command(f"SET lc_time = {quoted(locale)}")
                readings = {}
                for pattern in sorted(cases):
                    texts = {}
                    for text in sorted(cases[pattern]):
                        query = (
                            f"SELECT {parts} FROM (SELECT tableau.dateparse("
                            f"{quoted(pattern)}, {quoted(text)}) AS v) AS x"
                        )
                        try:
                            row = c.execute_list_query(query)[0]
                            if row[0] is None:
                                texts[text] = None
                            else:
                                # EXTRACT counts years before 1 from -1 (1 BC); Hyper reads
                                # the year as written, 0 included.
                                year = int(row[0])
                                year = year + 1 if year < 0 else year
                                texts[text] = [year] + [int(v) for v in row[1:]]
                        except Exception as e:  # noqa: BLE001 (the error is the record)
                            texts[text] = str(e).splitlines()[0]
                    readings[pattern] = texts
                out["locales"][locale] = readings
    finally:
        shutil.rmtree(logs, ignore_errors=True)
    # One line a text, so that a change of Hyper's reading is one line of the diff.
    dump = lambda v: json.dumps(v, ensure_ascii=True)
    lines = ["{", f' "hyperApi": {dump(out["hyperApi"])},', ' "locales": {']
    for i, (locale, readings) in enumerate(out["locales"].items()):
        lines.append(f"  {dump(locale)}: {{")
        for j, (pattern, texts) in enumerate(readings.items()):
            lines.append(f"   {dump(pattern)}: {{")
            items = [f"    {dump(t)}: {dump(v)}" for t, v in texts.items()]
            lines.append(",\n".join(items))
            lines.append("   }" + ("," if j + 1 < len(readings) else ""))
        lines.append("  }" + ("," if i + 1 < len(out["locales"]) else ""))
    lines += [" }", "}"]
    with open(os.path.join(HERE, "dateparse_hyper.json"), "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
