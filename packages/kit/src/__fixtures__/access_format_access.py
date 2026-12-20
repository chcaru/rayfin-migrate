r"""Record the text Microsoft Access outputs for formatted datasheet controls.

Run in a worktree on Windows with Access and Python 3 with pywin32 installed:

    python packages\kit\src\__fixtures__\access_format_access.py

Every value in access_format_cases.json is invented. This script writes one line per
typed case to access_format_access.json beside it, together with Access's version,
the regional settings, and a completion marker. The database and HTML are kept in
a scratch directory under the working directory and removed when Access quits.
"""

from datetime import datetime, timezone
from decimal import Decimal
from html.parser import HTMLParser
from itertools import product
import json
import os
from pathlib import Path
import re
import shutil
import sys
from time import sleep
import winreg

import pythoncom
from win32com.client import DispatchEx, VARIANT

HERE = Path(__file__).resolve().parent
TYPES = {
    "currency": ("cur", pythoncom.VT_CY, Decimal),
    "double": ("dbl", pythoncom.VT_R8, float),
    "long": ("lng", pythoncom.VT_I4, int),
    "dateTime": ("dt", pythoncom.VT_DATE, lambda v: datetime(*v, tzinfo=timezone.utc)),
    "yesNo": ("yn", pythoncom.VT_BOOL, bool),
}
REGISTRY = (
    ("localeName", "LocaleName", str),
    ("decimal", "sDecimal", str),
    ("groupingSymbol", "sThousand", str),
    ("grouping", "sGrouping", str),
    ("digits", "iDigits", int),
    ("leadingZero", "iLZero", lambda v: int(v) == 1),
    ("negativeNumber", "iNegNumber", int),
    ("negativeSign", "sNegativeSign", str),
    ("currencySymbol", "sCurrency", str),
    ("currencyPositive", "iCurrency", int),
    ("currencyNegative", "iNegCurr", int),
    ("currencyDigits", "iCurrDigits", int),
    ("currencyDecimal", "sMonDecimalSep", str),
    ("currencyGroupingSymbol", "sMonThousandSep", str),
    ("currencyGrouping", "sMonGrouping", str),
    ("dateSeparator", "sDate", str),
    ("shortDate", "sShortDate", str),
    ("longDate", "sLongDate", str),
    ("timeSeparator", "sTime", str),
    ("longTime", "sTimeFormat", str),
    ("shortTime", "sShortTime", str),
    ("am", "s1159", str),
    ("pm", "s2359", str),
)

AC_FORM = 2
AC_OUTPUT_FORM = 2
AC_DETAIL = 0
AC_TEXT_BOX = 109
AC_FORM_DATASHEET = 2
AC_SAVE_NO = 2
AC_QUIT_SAVE_NONE = 2
DB_FAIL_ON_ERROR = 128
DB_OPEN_DYNASET = 2


def first_line(error):
    info = getattr(error, "excepinfo", None)
    text = (info[2] if info else None) or getattr(error, "strerror", None) or str(error)
    line = next(iter(text.splitlines()), type(error).__name__)
    line = re.sub(r"""(?i)(?:[a-z]:[\\/]|\\\\)[^'"\r\n]+""", "<path>", line)
    for name in ("USERNAME", "USERDOMAIN", "COMPUTERNAME"):
        value = os.environ.get(name)
        if value:
            line = re.sub(rf"\b{re.escape(value)}\b", "<private>", line, flags=re.I)
    return line


def regional_settings(access):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Control Panel\International") as key:
        regional = {
            field: read(winreg.QueryValueEx(key, name)[0])
            for field, name, read in REGISTRY
        }
    for field, dates, pattern in (
        ("months", [f"DateSerial(2026, {m}, 1)" for m in range(1, 13)], "mmmm"),
        ("monthsShort", [f"DateSerial(2026, {m}, 1)" for m in range(1, 13)], "mmm"),
        ("days", [f"DateSerial(2026, 1, {3 + d})" for d in range(1, 8)], "dddd"),
        ("daysShort", [f"DateSerial(2026, 1, {3 + d})" for d in range(1, 8)], "ddd"),
    ):
        regional[field] = [access.Eval(f'Format({date}, "{pattern}")') for date in dates]
    return regional


def read_groups():
    source = json.loads((HERE / "access_format_cases.json").read_text(encoding="utf-8"))
    groups = []
    case_id = 0
    for group in source["groups"]:
        for pattern, places, kind in product(group["patterns"], group["places"], group["types"]):
            cases = []
            for value in group.get("values", source["values"][kind]):
                case_id += 1
                cases.append({
                    "id": case_id, "pattern": pattern, "decimalPlaces": places,
                    "type": kind, "value": value,
                })
            groups.append(cases)
    return groups


def insert_rows(db, groups):
    db.Execute(
        "CREATE TABLE cases (id LONG PRIMARY KEY, grp LONG, cur CURRENCY, "
        "dbl DOUBLE, lng LONG, dt DATETIME, yn BIT)",
        DB_FAIL_ON_ERROR,
    )
    rows = db.OpenRecordset("cases", DB_OPEN_DYNASET)
    try:
        fields = rows.Fields
        for group_id, cases in enumerate(groups, 1):
            for case in cases:
                column, variant_type, convert = TYPES[case["type"]]
                try:
                    rows.AddNew()
                    fields.Item("id").Value = case["id"]
                    fields.Item("grp").Value = group_id
                    if case["value"] is not None:
                        fields.Item(column).Value = VARIANT(variant_type, convert(case["value"]))
                    rows.Update()
                except Exception as error:
                    case["error"] = first_line(error)
                    if rows.EditMode:
                        rows.CancelUpdate()
    finally:
        rows.Close()


def make_form(access, group_id, column, pattern, places):
    form = access.CreateForm()
    name = form.Name
    try:
        form.DefaultView = AC_FORM_DATASHEET
        form.AllowAdditions = False
        form.RecordSource = f"SELECT id, {column} AS v FROM cases WHERE grp = {group_id} ORDER BY id"
        key = access.CreateControl(name, AC_TEXT_BOX, AC_DETAIL, "", "id", 0, 0, 1000, 300)
        key.Name = "id"
        field = access.CreateControl(name, AC_TEXT_BOX, AC_DETAIL, "", "v", 1000, 0, 6000, 300)
        field.Name = "v"
        field.Format = pattern
        field.DecimalPlaces = 255 if places is None else places
        access.DoCmd.Save(AC_FORM, name)
    finally:
        access.DoCmd.Close(AC_FORM, name, AC_SAVE_NO)
    return name


class FormRows(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.rows = {}
        self.row = None
        self.cell = None

    def handle_starttag(self, tag, _attrs):
        if tag == "tr":
            self.row = []
        elif tag == "td" and self.row is not None:
            self.cell = []

    def handle_data(self, text):
        if self.cell is not None:
            self.cell.append(text)

    def handle_endtag(self, tag):
        if tag == "td" and self.cell is not None:
            self.row.append("".join(self.cell))
            self.cell = None
        elif tag == "tr" and self.row is not None:
            if self.row and re.fullmatch(r"[0-9]+", self.row[0].strip()):
                if len(self.row) != 2:
                    raise ValueError("Expected two cells in the exported row")
                case_id = int(self.row[0])
                if case_id in self.rows:
                    raise ValueError("Duplicate case id in the exported table")
                self.rows[case_id] = "" if self.row[1] == "\u00a0" else self.row[1]
            self.row = None


def shown_rows(path):
    html = path.read_bytes()
    meta = re.search(rb"""<meta\b[^>]*\bcharset\s*=\s*["']?([-\w.]+)""", html, re.I)
    encoding = meta[1].decode("ascii") if meta else "windows-1252"
    parser = FormRows()
    parser.feed(html.decode(encoding))
    parser.close()
    return parser.rows


def vba_format(access, column, case):
    if case["value"] is None or case["decimalPlaces"] is not None:
        return None
    pattern = case["pattern"].replace('"', '""')
    return access.Eval(f'Format(DLookUp("{column}", "cases", "id = {case["id"]}"), "{pattern}")')


def read_forms(access, scratch, groups):
    for group_id, cases in enumerate(groups, 1):
        pending = [case for case in cases if "error" not in case]
        if not pending:
            continue
        first = pending[0]
        column = TYPES[first["type"]][0]
        try:
            name = make_form(access, group_id, column, first["pattern"], first["decimalPlaces"])
            html = scratch / f"form-{group_id}.html"
            access.DoCmd.OutputTo(AC_OUTPUT_FORM, name, "HTML (*.html)", str(html))
            shown = shown_rows(html)
        except Exception as error:
            for case in pending:
                case["error"] = first_line(error)
            continue
        for case in pending:
            try:
                if case["id"] not in shown:
                    raise ValueError("Case id missing from the exported table")
                vba = vba_format(access, column, case)
                case.update(shown=shown[case["id"]], vba=vba)
            except Exception as error:
                case["error"] = first_line(error)


def write_record(version, regional, cases):
    def dump(value):
        return json.dumps(value, ensure_ascii=True)

    lines = [
        "{",
        '  "about": "Formatted datasheet controls in Microsoft Access (invented values)",',
        f'  "access": {dump(version)},',
        f'  "regional": {dump(regional)},',
        '  "cases": [',
        ",\n".join("    " + dump(case) for case in cases),
        "  ],",
        '  "complete": true',
        "}",
    ]
    (HERE / "access_format_access.json").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")


def remove_scratch(scratch):
    # Access can still have the database open briefly after Quit returns.
    for _ in range(50):
        try:
            shutil.rmtree(scratch)
            return
        except PermissionError as error:
            if error.winerror not in (32, 33):
                raise
            sleep(0.1)
    shutil.rmtree(scratch)


def main():
    groups = read_groups()
    scratch = Path(".access-format-oracle").resolve()
    scratch.mkdir()
    try:
        try:
            access = DispatchEx("Access.Application")
        except Exception as error:
            print(f"Access DispatchEx failed: {first_line(error)}", file=sys.stderr)
            return 1
        try:
            access.NewCurrentDatabase(str(scratch / "formats.accdb"))
            version = {"version": str(access.Version), "build": str(access.Build)}
            regional = regional_settings(access)
            db = access.CurrentDb()
            insert_rows(db, groups)
            del db
            read_forms(access, scratch, groups)
            cases = [case for group in groups for case in group]
            write_record(version, regional, cases)
        finally:
            try:
                access.Quit(AC_QUIT_SAVE_NONE)
            finally:
                del access
    finally:
        remove_scratch(scratch)
    errors = sum("error" in case for case in cases)
    print(f"Access {version['version']} build {version['build']}: {len(cases)} cases, {errors} errors")
    return int(errors != 0)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as error:
        print(f"Access format capture failed: {first_line(error)}", file=sys.stderr)
        sys.exit(1)
