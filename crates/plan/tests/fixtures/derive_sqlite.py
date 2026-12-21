"""Run the derive notebook's table loop on an in-memory SQL fixture, without Spark or Fabric.

The stand-in refuses two cases, and the table's error names why:
- `date_trunc` with a unit other than the year.
- `CAST(x AS STRING)` of a value that is neither text nor null. SQLite writes a number as text
  unlike Spark: a real from 1e7 up or under 1e-3 in another notation (`10000000.0` and `0.0001`,
  where Spark writes `1.0E7` and `1.0E-4`), a boolean as 1 or 0, and the digits of a real
  differently by version (SQLite 3.50 writes 0.1 + 0.2 as `0.3`, where Spark and SQLite 3.53
  write `0.30000000000000004`). An integer, which both write alike, is refused too, since SQLite
  holds a boolean as an integer and the two cannot be told apart.
It also refuses SQL with an `AS STRING` that it does not rewrite. Anything else is SQLite's own
answer, with no error: a cast to DATE keeps any text, for example, and `lower` changes only
ASCII letters.
"""

import json
import re
import sqlite3
import sys

test = json.load(sys.stdin)
db = sqlite3.connect(":memory:")
db.create_function("char_length", 1, lambda text: None if text is None else len(text))
# SQLite reports only that a function raised, so a stand-in's reason is kept here.
refusals = []


def refuse(reason):
    refusals.append(reason)
    raise ValueError(reason)


def date_trunc(unit, value):
    """The start of a date's year as a date's text: what Spark's `date_trunc` gives once the
    derive SQL casts it to a date. Only the units the fixtures emit; any other raises, so that
    no value is truncated wrongly."""
    if unit != "YEAR":
        refuse("date_trunc: the unit %r is not implemented" % (unit,))
    return None if value is None else value[:4] + "-01-01"


def cast_string(value):
    """`CAST(value AS STRING)` for text or null; any other value raises (see the notes above)."""
    if value is None or isinstance(value, str):
        return value
    refuse("CAST(%r AS STRING): SQLite writes a value of type %s as text unlike Spark"
           % (value, type(value).__name__))


def string_casts(sql):
    """`sql` with each `CAST(x AS STRING)` written as `cast_string(x)`. Quoted text, where a
    backslash escapes the next character, is skipped. Any other spelling of `AS STRING` raises:
    SQLite would read it as a cast to a number."""
    marker = " AS STRING)"
    spelled = re.compile(r"\bAS\s+STRING\b", re.IGNORECASE)
    edits, opens, quote, i = [], [], None, 0
    while i < len(sql):
        c = sql[i]
        if quote:
            if c == "\\" and quote != "`":
                i += 1
            elif c == quote:
                quote = None
        elif c in "'\"`":
            quote = c
        elif c == "(":
            opens.append(i)
        elif sql.startswith(marker, i):
            start = opens.pop() if opens else 0
            before = sql[max(0, start - 5):max(0, start - 4)]
            if sql[max(0, start - 4):start].upper() != "CAST" or before.isalnum() or before == "_":
                raise ValueError("AS STRING outside a CAST: " + sql[max(0, start - 20):i + len(marker)])
            edits += [(start - 4, start + 1, "cast_string("), (i, i + len(marker), ")")]
            i += len(marker) - 1
        elif spelled.match(sql, i):
            last = spelled.match(sql, i).end()
            raise ValueError("AS STRING not written as ` AS STRING)`: " + sql[max(0, i - 20):last + 2])
        elif c == ")" and opens:
            opens.pop()
        i += 1
    for start, end, text in sorted(edits, reverse=True):
        sql = sql[:start] + text + sql[end:]
    return sql


def refused(error):
    """SQLite's error, or the reason a stand-in gave for raising in its place."""
    return ValueError(refusals.pop()) if refusals else error


db.create_function("date_trunc", 2, date_trunc)
db.create_function("cast_string", 1, cast_string)
db.executescript(test["data"])
reads = []
versioned_reads = []


class Frame:
    def __init__(self, *, source=None, sql=None, version=None):
        self.source = source
        self.statement = sql
        self.version = version
        self.write = self

    def createOrReplaceTempView(self, name):
        assert self.source == name
        reads.append(name)
        versioned_reads.append((name, self.version))

    def count(self):
        return db.execute('SELECT COUNT(*) FROM "%s"' % self.source).fetchone()[0]

    def collect(self):
        try:
            return db.execute(self.statement).fetchall()
        except sqlite3.OperationalError as error:
            raise refused(error) from None

    def format(self, _):
        return self

    def mode(self, _):
        return self

    def option(self, *_):
        return self

    def save(self, path):
        if self.statement:
            try:
                db.execute('CREATE TABLE "%s" AS %s' % (path.rsplit("/", 1)[-1], self.statement))
            except sqlite3.OperationalError as error:
                raise refused(error) from None


class Reader:
    def __init__(self):
        self.version = None

    def format(self, _):
        return self

    def option(self, key, value):
        assert key == "versionAsOf"
        self.version = value
        return self

    def load(self, path):
        return Frame(source=path.rsplit("/", 1)[-1], version=self.version)


class Spark:
    version = "sqlite"

    def __init__(self):
        self.conf = self

    @property
    def read(self):
        return Reader()

    def set(self, *_):
        pass

    def get(self, _, default):
        return default

    def sql(self, sql):
        sql = re.sub(r"\b(\d+)L\b", r"\1", sql)
        sql = re.sub(r"\bDATE\s*('[^']+')", r"\1", sql)
        return Frame(sql=string_casts(re.sub(r" AS DATE\)", " AS TEXT)", sql)))


spark = Spark()
notebook = {"RFM_NO_MAIN": True, "spark": spark}
exec(test["notebook"], notebook)
result = {"tables": [], "environment": {}}
notebook["derive"](
    {"workspaceId": "fixture", "lakehouseId": "fixture", "tables": [test["table"]],
     "versions": test.get("versions", {})},
    result,
)
table = result["tables"][0]
output = {"table": table, "reads": reads, "versionedReads": versioned_reads}
if table["status"] == "succeeded":
    output["value"] = db.execute(test["query"]).fetchone()[0]
print(json.dumps(output))
