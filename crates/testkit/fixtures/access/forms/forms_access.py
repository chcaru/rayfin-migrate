r"""Record the layouts and values Microsoft Access reads from invented forms.

Run at the source root on Windows with Access, Python 3, and pywin32:

    python -B crates\testkit\fixtures\access\forms\forms_access.py --out .synthetic7-record

The script removes the temporary database, copies and HTML exports. For an
existing template, pass --sample <template> --out <new-directory>. That output
must be outside the source tree. If the engine cannot read an entity, the
script marks it and its dependent readings notJudged without substituting rows.

The engine file and reference share one regional-settings reading. The
engine file records the stated order of SQL list sources. A column is marked
generatedForAggregate only when absent in the source and added for a total.

The synthetic template is pinned. Measured on 2026-12-19, a rebuild kept all
98 paths but changed generated GUIDs, index identifiers, timestamps, checksums
and the manifest. Use --out to write measurements without replacing the template.
"""

import argparse
from collections import Counter
from contextlib import contextmanager
from ctypes import windll, WINFUNCTYPE, wintypes
from datetime import datetime, timezone
from decimal import Decimal
from html.parser import HTMLParser
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import socket
import struct
import subprocess
import sys
from threading import Event, Timer
import time
import winreg
import xml.etree.ElementTree as ET
from zipfile import ZipFile
import zlib

import pythoncom
import win32api
import win32process
from win32com.client import Dispatch, DispatchEx, VARIANT

HERE = Path(__file__).resolve().parent
AC_FORM = 2
AC_QUERY = 1
AC_SAVE_NO = 2
AC_SAVE_YES = 1
AC_NORMAL = 0
AC_DESIGN = 1
AC_DATASHEET = 3
AC_CURRENT_DATASHEET = 2
AC_DATA_EDIT = 1
AC_FORM_PROPERTY_SETTINGS = -1
AC_DIALOG = 3
AC_FORM_HEADER_FOOTER = 36
AC_PAGE_HEADER_FOOTER = 182
AC_NEW_CONTINUOUS_FORM = 594
DB_FAIL_ON_ERROR = 128
DB_OPEN_DYNASET = 2
DB_OPEN_SNAPSHOT = 4
DB_CURRENCY = 5
DB_BIGINT = 16
DB_DECIMAL = 20
ENGINE_UNAVAILABLE = "engine entity unavailable"
TEXT_READER_LIMITS = (2110, 2427)
REFERENCE_READ_SECONDS = 840

LABEL, RECTANGLE, IMAGE, BUTTON = 100, 101, 103, 104
OPTION, GROUP, TEXT, COMBO, SUBFORM = 105, 107, 109, 111, 112
DETAIL, HEADER, FOOTER = 0, 1, 2
MEASURE_TWIPS = (0, 1, 7, 8, 14, 16, 22, 1441, 1447)
RECT_PROPS = ("Left", "Top", "Width", "Height")
FORM_STATE = (
    "DefaultView", "CurrentView", "AllowEdits", "AllowAdditions", "AllowDeletions",
    "DataEntry", "PopUp", "Modal", "NavigationButtons", "RecordSelectors",
    "InsideWidth", "InsideHeight",
)
KINDS = {
    LABEL: "Label", RECTANGLE: "Rectangle", IMAGE: "Image", BUTTON: "CommandButton",
    OPTION: "OptionButton", GROUP: "OptionGroup", TEXT: "TextBox", COMBO: "ComboBox",
    SUBFORM: "Subform",
}


def first_line(error):
    info = getattr(error, "excepinfo", None)
    text = (info[2] if info else None) or getattr(error, "strerror", None) or str(error)
    return next(iter(text.splitlines()), type(error).__name__)


def text_read_fault(error):
    number = None
    if isinstance(error, pythoncom.com_error):
        info = error.excepinfo
        number = (info[0] or info[5] if info else None) or error.hresult
        # Automation errors in FACILITY_CONTROL carry the Access number in the low word.
        if number & 0xFFFF0000 == 0x800A0000:
            number &= 0xFFFF
    if number in TEXT_READER_LIMITS:
        return {"notJudged": "sourceReaderLimit", "accessError": number}
    fault = {"error": "accessReadError"}
    if number is not None:
        fault["accessError"] = number
    return fault


@contextmanager
def access(limit=90):
    previous = set(win32process.EnumProcesses())
    app = DispatchEx("Access.Application")
    hwnd = app.hWndAccessApp
    pid = win32process.GetWindowThreadProcessId(hwnd() if callable(hwnd) else hwnd)[1]
    if not pid or pid in previous:
        raise RuntimeError("DispatchEx did not start a distinct Access process")
    # Keep the handle to the process opened by DispatchEx, not just a reusable PID.
    process_terminate = 0x0001
    handle = win32api.OpenProcess(process_terminate, False, pid)
    expired = Event()

    def timeout():
        expired.set()
        win32api.TerminateProcess(handle, 4)

    timer = Timer(limit, timeout)
    timer.daemon = True
    timer.start()
    try:
        app.AutomationSecurity = 3
        if app.AutomationSecurity != 3:
            raise RuntimeError("Access did not disable code")
        try:
            yield app
        finally:
            if not expired.is_set():
                app.Quit(AC_SAVE_NO)
    finally:
        timer.cancel()
        timer.join()
        handle.Close()
        if expired.is_set():
            raise TimeoutError("Access time limit")


def set_properties(item, **properties):
    for name, value in properties.items():
        setattr(item, name, value)
    return item


def indexed_property(item, name, *indexes):
    ole = item._oleobj_
    return ole.Invoke(ole.GetIDsOfNames(name), 0, pythoncom.DISPATCH_PROPERTYGET, True, *indexes)


def control(app, form, kind, name, rect, *, section=DETAIL, source="", parent="", **properties):
    item = app.CreateControl(form.Name, kind, section, parent, source, *rect)
    return set_properties(item, Name=name, **properties)


def save_form(app, form, name):
    old = form.Name
    app.DoCmd.Save(AC_FORM, old)
    app.DoCmd.Close(AC_FORM, old, AC_SAVE_YES)
    app.DoCmd.Rename(name, AC_FORM, old)


def read_dpi():
    screen = windll.user32.GetDC(None)
    if not screen:
        raise RuntimeError("Could not open screen device context")
    try:
        return windll.gdi32.GetDeviceCaps(screen, 88)
    finally:
        windll.user32.ReleaseDC(None, screen)


@contextmanager
def observe_focus(app):
    hwnd = app.hWndAccessApp
    pid = win32process.GetWindowThreadProcessId(hwnd() if callable(hwnd) else hwnd)[1]
    notify = WINFUNCTYPE(None, wintypes.HANDLE, wintypes.DWORD, wintypes.HWND,
                        wintypes.LONG, wintypes.LONG, wintypes.DWORD, wintypes.DWORD)
    count = 0

    @notify
    def on_focus(_hook, _event, _hwnd, _object, _child, _thread, _time):
        nonlocal count
        count += 1

    install = windll.user32.SetWinEventHook
    install.argtypes = (wintypes.DWORD, wintypes.DWORD, wintypes.HMODULE, notify,
                        wintypes.DWORD, wintypes.DWORD, wintypes.DWORD)
    install.restype = wintypes.HANDLE
    remove = windll.user32.UnhookWinEvent
    remove.argtypes = (wintypes.HANDLE,)
    remove.restype = wintypes.BOOL
    event_object_focus = 0x8005
    hook = install(event_object_focus, event_object_focus, None, on_focus, pid, 0, 0)

    def observed():
        if not hook:
            return None
        pythoncom.PumpWaitingMessages()
        return count

    try:
        yield observed
    finally:
        if hook:
            remove(hook)


def make_views(app, database, name):
    app.OpenCurrentDatabase(str(database), False)
    try:
        if name == "M4":
            try:
                app.DoCmd.SelectObject(0, "Parts", True)
                app.DoCmd.RunCommand(AC_NEW_CONTINUOUS_FORM)
            except pythoncom.com_error as error:
                return {"notMade": first_line(error)}
            form = app.Forms.Item(0)
            result = {"createdDefaultView": form.DefaultView, "createdCurrentView": form.CurrentView}
        else:
            form = app.CreateForm()
            form.RecordSource = "Parts"
            if name == "P":
                app.DoCmd.RunCommand(AC_FORM_HEADER_FOOTER)
                app.DoCmd.RunCommand(AC_PAGE_HEADER_FOOTER)
                for section in range(5):
                    for size in MEASURE_TWIPS:
                        label = control(app, form, LABEL, f"S{section}_{size}", (size,) * 4,
                                        section=section, Caption="Gauge")
                        set_properties(label, **dict.fromkeys(RECT_PROPS, size))
                control(app, form, BUTTON, "DefaultButton", (1800, 0, 1200))
            else:
                form.DefaultView = (0, 1, 2, 5)[int(name[1:])]
                control(app, form, TEXT, "KeyBox", (100, 100, 1000, 300), source="PartID")
                if name == "M2":
                    for index, (box, pattern, places) in enumerate((
                        ("FormatPattern", '"P"0.0000', 255),
                        ("FormatZero", "Fixed", 0), ("FormatTwo", "Fixed", 2),
                    )):
                        text_box(app, form, box, "PartPrice", 1300 + index * 3300, 100,
                                 width=3100, Format=pattern, DecimalPlaces=places)
            result = {}
        save_form(app, form, name)
        return result
    finally:
        app.CloseCurrentDatabase()


DDL = (
    "CREATE TABLE Parts (PartID COUNTER PRIMARY KEY, PartCode TEXT(20), PartName TEXT(60), "
    "PartPrice CURRENCY, PartNumber BIGINT, Retired YESNO)",
    "CREATE TABLE Stages (StageID LONG PRIMARY KEY, StageName TEXT(30))",
    "CREATE TABLE Lots (LotID LONG PRIMARY KEY, Received DATETIME, PartID LONG, StageID LONG)",
    "CREATE TABLE LotLines (LineID LONG PRIMARY KEY, LotID LONG, PartID LONG, "
    "Units SHORT, LinePrice CURRENCY)",
)

QUERIES = {
    "qParts": "SELECT Parts.* FROM Parts ORDER BY Parts.PartCode",
    "qPartLots": (
        "SELECT LotLines.LineID, LotLines.LotID, LotLines.PartID, Lots.Received, "
        "LotLines.Units, LotLines.LinePrice * LotLines.Units AS LineTotal "
        "FROM (Lots INNER JOIN LotLines ON Lots.LotID = LotLines.LotID) "
        "INNER JOIN Parts ON LotLines.PartID = Parts.PartID"
    ),
    "qLots": (
        "SELECT Lots.LotID, Lots.Received, Lots.PartID, Lots.StageID, Stages.StageName "
        "FROM Lots LEFT JOIN Stages ON Lots.StageID = Stages.StageID ORDER BY Lots.LotID"
    ),
    "qLotLines": "SELECT LotLines.* FROM LotLines",
    "qLineHistory": (
        "SELECT LotLines.LineID, Lots.LotID, Lots.Received, LotLines.PartID, "
        "LotLines.Units, LotLines.LinePrice FROM Lots INNER JOIN LotLines ON Lots.LotID = LotLines.LotID"
    ),
    "qNewestLots": "SELECT TOP 2 qLineHistory.* FROM qLineHistory ORDER BY qLineHistory.Received DESC",
    "qPartList": "SELECT PartID, PartName FROM Parts ORDER BY PartName",
    "qStageList": "SELECT StageID, StageName FROM Stages ORDER BY StageName",
    "qLinePartList": "SELECT PartID, PartName, PartCode FROM Parts ORDER BY PartName",
}
SQL_FIND = "SELECT PartID, PartName FROM Parts ORDER BY PartName"


def synthetic_rows():
    tie = datetime(2004, 7, 12, 8, 15, tzinfo=timezone.utc)
    return {
        "Parts": [
            dict(PartCode="A16", PartName="Pin", PartPrice=Decimal("922337203685477.5807"),
                 PartNumber=9007199254740993, PartRatio=Decimal("123456789.0123456789"),
                 Retired=False),
            dict(PartCode="B04", PartName="Shaft", PartPrice=Decimal("-922337203685477.5808"),
                 PartNumber=17, PartRatio=Decimal("0.0000000001"), Retired=True),
            dict(Retired=False),
        ],
        "Stages": [
            dict(StageID=1, StageName="Stocked"), dict(StageID=2, StageName="Checked"), dict(StageID=3),
        ],
        "Lots": [
            dict(LotID=1, Received=tie, PartID=1, StageID=1),
            dict(LotID=2, Received=tie, PartID=2, StageID=2),
            dict(LotID=3),
        ],
        "LotLines": [
            dict(LineID=1, LotID=1, PartID=1, Units=2, LinePrice=Decimal("0.0001")),
            dict(LineID=2, LotID=1, PartID=2, Units=3, LinePrice=Decimal("1234.5678")),
            dict(LineID=3, LotID=2, PartID=2, Units=1, LinePrice=Decimal("-5.6789")),
            dict(LineID=4, LotID=2, PartID=1),
            dict(LineID=5),
        ],
    }


def create_tables(app, database):
    app.NewCurrentDatabase(str(database), 12)
    db = app.CurrentDb()
    try:
        for sql in DDL:
            db.Execute(sql, DB_FAIL_ON_ERROR)
    finally:
        db.Close()
        app.CloseCurrentDatabase()


def declare_decimal(database):
    # The DAO DDL does not accept DECIMAL(p,s). Use the provider for this DDL only.
    powershell = Path(os.environ["WINDIR"]) / r"System32\WindowsPowerShell\v1.0\powershell.exe"
    script = """
        $ErrorActionPreference = 'Stop'
        $db = New-Object -ComObject ADODB.Connection
        try {
            $db.Open('Provider=Microsoft.ACE.OLEDB.12.0;Data Source=' + $env:ACCESS_FIXTURE_DB)
            [void]$db.Execute('ALTER TABLE Parts ADD COLUMN PartRatio DECIMAL(28,10)')
            $db.Close()
        } catch { exit 1 }
    """
    result = subprocess.run(
        [str(powershell), "-NoProfile", "-NonInteractive", "-Command", script],
        env=dict(os.environ, ACCESS_FIXTURE_DB=str(database)), timeout=30, capture_output=True,
    )
    if result.returncode:
        raise RuntimeError("Could not declare the Decimal field")


@contextmanager
def dao_database(database, *, read_only):
    engine = DispatchEx("DAO.DBEngine.120")
    db = engine.OpenDatabase(str(database), False, read_only)
    try:
        yield db
    finally:
        db.Close()


def put(field, value):
    variant_type = {
        DB_CURRENCY: pythoncom.VT_CY, DB_BIGINT: pythoncom.VT_I8, DB_DECIMAL: pythoncom.VT_DECIMAL,
        8: pythoncom.VT_DATE,
    }.get(field.Type)
    try:
        field.Value = VARIANT(variant_type, value) if variant_type is not None else value
    except (OverflowError, TypeError, pythoncom.com_error) as error:
        raise ValueError(f"Could not write typed {field.Name}: {first_line(error)}") from error


def populate(database):
    with dao_database(database, read_only=False) as db:
        for table, name in (("Parts", "PartPrice"), ("LotLines", "LinePrice")):
            field = db.TableDefs.Item(table).Fields.Item(name)
            field.Properties.Append(db.CreateProperty("Format", 10, "Currency"))
        for table, records in synthetic_rows().items():
            rows = db.OpenRecordset(table, DB_OPEN_DYNASET)
            try:
                for record in records:
                    rows.AddNew()
                    try:
                        for name, value in record.items():
                            put(rows.Fields.Item(name), value)
                        rows.Update()
                    except Exception:
                        rows.CancelUpdate()
                        raise
            finally:
                rows.Close()
        for name, sql in QUERIES.items():
            db.CreateQueryDef(name, sql)


def text_box(app, form, name, source, left, top, *, width=2000, section=DETAIL,
             label=None, **properties):
    if source.startswith("="):
        properties["ControlSource"] = source
        source = ""
    item = control(app, form, TEXT, name, (left, top, width, 300),
                   section=section, source=source, **properties)
    if label:
        control(app, form, LABEL, name + "Label", (left - 1300, top, 1200, 300),
                section=section, parent=name, Caption=label)
    return item


def combo(app, form, name, rows, rect, *, section=DETAIL, source="", **properties):
    item = control(app, form, COMBO, name, rect, section=section, source=source)
    return set_properties(item, RowSource=rows, **properties)


def header_footer(app, form, header, detail, footer):
    app.DoCmd.RunCommand(AC_FORM_HEADER_FOOTER)
    for section, height in ((HEADER, header), (DETAIL, detail), (FOOTER, footer)):
        Dispatch(indexed_property(form, "Section", section)).Height = height


def f1(app, form):
    set_properties(form, DefaultView=0, PopUp=True, RecordSource="qParts", Caption="Part card")
    header_footer(app, form, 1120, 4000, 400)
    control(app, form, RECTANGLE, "Frame", (155, 70, 6570, 1000), section=HEADER)
    control(app, form, IMAGE, "Badge", (240, 130, 360, 360),
            section=HEADER, PictureType=2, Picture="Emblem")
    control(app, form, LABEL, "Title", (760, 130, 1900, 360), section=HEADER, Caption="Part card")
    for i, (name, caption) in enumerate((("Browse", "Browse"), ("Review", "Review"), ("Help", "Help"))):
        button = control(app, form, BUTTON, name, (2900 + 1150 * i, 140, 1050, 320),
                         section=HEADER, Caption=caption)
        if name == "Help":
            set_properties(button, PictureType=2, Picture="Emblem")
    combo(app, form, "FindPart", SQL_FIND, (1550, 600, 2870, 350), section=HEADER,
          ColumnCount=2, ColumnWidths="0;1440")
    text_box(app, form, "CodeBox", "PartCode", 1560, 150, label="Code")
    text_box(app, form, "NameBox", "PartName", 1560, 555, label="Name")
    text_box(app, form, "NumberBox", "PartNumber", 1560, 975, label="Number")
    text_box(app, form, "PriceBox", "PartPrice", 1560, 1390, width=3100, label="Price")
    text_box(app, form, "LotHeading", '="Lots for " & Nz([PartName],"this part")',
             170, 1800, width=5250, Locked=True, TabStop=False)
    control(app, form, SUBFORM, "PartLots", (170, 2190, 6530, 1610), SourceObject="Form.F2",
            LinkMasterFields="PartID", LinkChildFields="PartID")
    text_box(app, form, "PartKey", "PartID", 170, 25, section=FOOTER, Visible=False)
    text_box(app, form, "RetiredFlag", "Retired", 1200, 25, section=FOOTER, Visible=False)
    text_box(app, form, "Audit", '=IIf([Retired],"Retired ","Active ") & Nz([PartCode],"")',
             170, 25, section=FOOTER, width=5800, Locked=True)


def f2(app, form):
    set_properties(form, DefaultView=2, RecordSource="qPartLots", AllowEdits=False,
                   AllowAdditions=False, AllowDeletions=False, RecordSelectors=False)
    for index, (name, source) in enumerate((
        ("LotNumber", "LotID"), ("ReceivedBox", "Received"), ("UnitsBox", "Units"),
        ("LineTotalBox", "LineTotal"), ("LineNumber", "LineID"), ("LinkedPart", "PartID"),
    )):
        text_box(app, form, name, source, 1570 * index, 0, width=1500,
                 **({"ColumnHidden": True, "Visible": False} if index == 5 else
                    {"Format": "Currency"} if index == 3 else {}))


def f3(app, form):
    set_properties(form, DefaultView=0, RecordSource="qLots", PopUp=True, Modal=True,
                   Caption="Lot card", NavigationButtons=False, RecordSelectors=False)
    header_footer(app, form, 480, 4350, 390)
    control(app, form, LABEL, "Title", (120, 70, 2350, 350), section=HEADER, Caption="Lot card")
    combo(app, form, "ListDefault", "qStageList", (2540, 70, 1910, 340), section=HEADER)
    combo(app, form, "ListColumnTwo", "qStageList", (4610, 70, 1910, 340), section=HEADER,
          ColumnCount=2, BoundColumn=2)
    text_box(app, form, "LotKey", "LotID", 1560, 150, label="Lot", Locked=True)
    text_box(app, form, "ReceiptDate", "Received", 1560, 560, label="Received", Enabled=False)
    text_box(app, form, "StageText", "StageName", 1560, 970, label="Stage", Locked=True)
    text_box(app, form, "StageHint", '="Stage details"', 1560, 1380, Locked=True, TabStop=False)
    combo(app, form, "ChoosePart", "qPartList", (3780, 150, 2340, 340), source="PartID",
          ColumnCount=2, ColumnWidths="0;1440", LimitToList=True)
    combo(app, form, "ChooseStage", "qStageList", (3780, 560, 2340, 340), source="StageID",
          ColumnCount=2, ColumnWidths="0;1440", LimitToList=True)
    control(app, form, SUBFORM, "LotLines", (140, 1780, 6300, 1190), SourceObject="Form.F4",
            LinkMasterFields="LotID", LinkChildFields="LotID")
    history = control(app, form, SUBFORM, "History", (140, 3040, 8300, 1190), SourceObject="Form.F5")
    set_properties(history, LinkMasterFields="", LinkChildFields="")
    control(app, form, BUTTON, "NewLot", (140, 40, 1700, 330), section=FOOTER, Caption="New lot")


def f4(app, form):
    set_properties(form, DefaultView=1, RecordSource="qLotLines", AllowAdditions=False)
    header_footer(app, form, 0, 410, 420)
    combo(app, form, "LinePart", "qLinePartList", (150, 45, 1780, 300), source="PartID",
          ColumnCount=3, ColumnWidths="0;1440;0", LimitToList=True)
    text_box(app, form, "UnitPrice", "LinePrice", 1980, 45, width=1400, Format="Fixed", DecimalPlaces=0)
    text_box(app, form, "Quantity", "Units", 3460, 45, width=700)
    text_box(app, form, "LineTotal", "=[LinePrice]*[Units]", 4220, 45, width=1700,
             Format="Fixed", DecimalPlaces=255)
    text_box(app, form, "LotTotal", "=Sum([LinePrice]*[Units])", 4220, 50,
             width=1700, section=FOOTER, Format="Currency")


def f5(app, form):
    set_properties(form, DefaultView=1, RecordSource="qNewestLots")
    header_footer(app, form, 880, 375, 0)
    control(app, form, GROUP, "Period", (110, 80, 7140, 430), section=HEADER, DefaultValue="1")
    for value in range(1, 5):
        control(app, form, OPTION, f"Period{value}", (200 + (value - 1) * 1700, 120, 250, 250),
                section=HEADER, parent="Period", OptionValue=value)
    for index, (field, title) in enumerate((
        ("LineID", "Line"), ("LotID", "Lot"), ("Received", "Received"),
        ("PartID", "Part"), ("Units", "Units"), ("LinePrice", "Price"),
    )):
        left = 140 + index * 1220
        control(app, form, LABEL, field + "Label", (left, 520, 1170, 290), section=HEADER, Caption=title)
        text_box(app, form, field + "Box", field, left, 40, width=1170)


def create_shape(app, database, name, make):
    app.OpenCurrentDatabase(str(database), False)
    try:
        form = app.CreateForm()
        make(app, form)
        save_form(app, form, name)
    finally:
        close_startup_objects(app)
        app.CloseCurrentDatabase()


MACROS = {
    "F2": (
        ("LotNumber", "OnClick", "OpenForm",
         {"FormName": "F3", "WhereCondition": '"[LotID] = " & [LotID]',
          "DataMode": "Edit", "WindowMode": "Dialog"},
         ("F3", "0", "", '"[LotID] = " & [LotID]', "1", "3")),
    ),
    "F3": (
        (None, "OnCurrent", "SetProperty",
         {"ControlName": "StageHint", "Property": "Enabled", "Value": "False"},
         ("StageHint", "0", "False")),
        ("NewLot", "OnClick", "GoToRecord", {"Record": "New"}, ("", "", "5", "")),
    ),
}


def access_quoted(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def macro_lines(form, target, event, action, arguments, legacy):
    root = ET.Element("UserInterfaceMacro", {
        "For": target or form, "Event": event,
        "xmlns": "http://schemas.microsoft.com/office/accessservices/2009/11/application",
    })
    statements = ET.SubElement(root, "Statements")
    step = ET.SubElement(statements, "Action", {"Name": action})
    for name, value in arguments.items():
        ET.SubElement(step, "Argument", {"Name": name}).text = value
    payload = '_AXL:<?xml version="1.0" encoding="UTF-16"?>' + ET.tostring(root, encoding="unicode")
    chunks = [access_quoted(payload[i:i + 120]) for i in range(0, len(payload), 120)]
    return [
        f'{event} ="[Embedded Macro]"',
        f"{event}EmMacro = Begin",
        "    Version =196611",
        "    ColumnsShown =0",
        "    Begin",
        "        Comment =" + chunks[0],
        *("            " + chunk for chunk in chunks[1:]),
        "    End",
        "    Begin",
        f"        Action ={access_quoted(action)}",
        *(f"        Argument ={access_quoted(argument)}" for argument in legacy),
        "    End",
        "End",
    ]


def attach_macros(app, database, folder):
    app.OpenCurrentDatabase(str(database), False)
    try:
        for name, macros in MACROS.items():
            text_file = folder / f"{name}.txt"
            app.SaveAsText(AC_FORM, name, str(text_file))
            text = text_file.read_text(encoding="utf-16")
            for target, event, action, arguments, legacy in macros:
                anchor = (
                    re.compile(rf'(?m)^([ \t]+)Name ="{re.escape(target)}"$')
                    if target else re.compile(r"(?m)^Begin Form$")
                )
                found = anchor.search(text)
                if not found:
                    raise RuntimeError("Macro anchor not found")
                indent = found[1] if target else "    "
                lines = macro_lines(name, target, event, action, arguments, legacy)
                text = text[:found.end()] + "\n" + "\n".join(indent + line for line in lines) + text[found.end():]
            text_file.write_text(text, encoding="utf-16", newline="\r\n")
            app.DoCmd.DeleteObject(AC_FORM, name)
            app.LoadFromText(AC_FORM, name, str(text_file))
    finally:
        app.CloseCurrentDatabase()


def png_chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))


EMBLEM = (
    b"\x89PNG\r\n\x1a\n"
    + png_chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 2, 0, 0, 0))
    + png_chunk(b"IDAT", zlib.compress(b"\x00\x35\x76\x82\xda\xd8\xbb\x00\xda\xd8\xbb\x35\x76\x82"))
    + png_chunk(b"IEND", b"")
)


def add_picture(app, database, folder):
    image = folder / "Emblem.png"
    image.write_bytes(EMBLEM)
    app.OpenCurrentDatabase(str(database), False)
    try:
        app.CurrentProject.AddSharedImage("Emblem", str(image))
    finally:
        app.CloseCurrentDatabase()


def save_template(app, database, package):
    app.OpenCurrentDatabase(str(database), False)
    try:
        for name in QUERIES:
            app.DoCmd.OpenQuery(name, AC_DESIGN)
            app.DoCmd.Save(AC_QUERY, name)
            app.DoCmd.Close(AC_QUERY, name, AC_SAVE_YES)
        missing = pythoncom.Missing
        app.SaveAsTemplate(
            str(package), "Parts and lots", "", "", "Synthetic", missing,
            "Invented forms for parts and lots", missing, missing, True,
        )
    finally:
        app.CloseCurrentDatabase()


def build_database(folder):
    database = folder / "forms.accdb"
    with access() as app:
        create_tables(app, database)
    declare_decimal(database)
    populate(database)
    with access() as app:
        add_picture(app, database, folder)
    for name, make in (("F5", f5), ("F4", f4), ("F3", f3), ("F2", f2), ("F1", f1)):
        with access() as app:
            create_shape(app, database, name, make)
    # Restore the two host definitions only after their subforms have been saved.
    with access() as app:
        attach_macros(app, database, folder)
    measured = {}
    for name in ("M0", "M1", "M2", "M3", "M4", "P"):
        with access() as app:
            measured[name] = make_views(app, database, name)
    package = folder / "forms.accdt"
    with access() as app:
        save_template(app, database, package)
    return database, package, measured


def exact(value, scale=None):
    if value is None:
        return {"kind": "null"}
    if isinstance(value, bool):
        return {"kind": "boolean", "value": value}
    if isinstance(value, str):
        return {"kind": "text", "value": value}
    if isinstance(value, datetime):
        return {"kind": "dateTime", "value": value.replace(tzinfo=None).isoformat()}
    if isinstance(value, (int, float, Decimal)):
        number = value if isinstance(value, Decimal) else Decimal(str(value))
        if not number.is_finite():
            raise ValueError("Non-finite number")
        fraction = max(0, -number.as_tuple().exponent)
        scale = fraction if scale is None else max(fraction, scale)
        return {"kind": "number", "decimal": format(number, f".{scale}f"), "scale": scale}
    raise TypeError(f"No exact value for {type(value).__name__}")


def sql_name(name):
    if "]" in name or "\x00" in name:
        raise ValueError("Cannot quote the identifier")
    return f"[{name}]"


def column_meta(field):
    kind = field.Type
    precision, scale = None, None
    if kind == DB_DECIMAL:
        precision = field.Properties.Item("Precision").Value
        scale = field.Properties.Item("Scale").Value
    elif kind == DB_CURRENCY:
        precision, scale = 19, 4
    elif kind == DB_BIGINT:
        precision, scale = 19, 0
    return {"name": field.Name, "type": kind, "size": field.Size, "precision": precision, "scale": scale}


def dao_snapshot(rows):
    fields = list(rows.Fields)
    columns = [column_meta(field) for field in fields]
    records = []
    if rows.BOF and rows.EOF:
        return columns, records
    rows.MoveFirst()
    while not rows.EOF:
        records.append([
            exact(field.Value, column["scale"]) for field, column in zip(fields, columns, strict=True)
        ])
        rows.MoveNext()
    return columns, records


def dao_read(db, source):
    rows = db.OpenRecordset(source, DB_OPEN_SNAPSHOT)
    try:
        columns, records = dao_snapshot(rows)
        return {"columns": columns, "rows": records}
    finally:
        rows.Close()


SQL_ORDER_TOKEN = re.compile(r"""\[[^\]]*\]|'(?:''|[^'])*'|"(?: "" | [^"] )*"|[()]|\bORDER\s+BY\b""",
                             re.IGNORECASE | re.VERBOSE)
SQL_IDENTIFIER = r"(?:\[[^\]]+\]|[^\W\d]\w*)"
SQL_ORDER_TERM = re.compile(
    rf"\s*(?:{SQL_IDENTIFIER}\s*\.\s*)*({SQL_IDENTIFIER})\s*(?:(ASC|DESC)\b)?\s*(,|$)",
    re.IGNORECASE,
)


def stated_order(sql):
    depth = 0
    for token in SQL_ORDER_TOKEN.finditer(sql):
        if token[0] == "(":
            depth += 1
        elif token[0] == ")":
            depth -= 1
        elif depth == 0 and token[0].upper().startswith("ORDER"):
            tail = sql[token.end():].strip().removesuffix(";").rstrip()
            terms, position = [], 0
            while match := SQL_ORDER_TERM.match(tail, position):
                field, direction, separator = match.groups()
                terms.append({"field": field.removeprefix("[").removesuffix("]"),
                              "descending": (direction or "").upper() == "DESC"})
                if not separator:
                    return terms
                position = match.end()
            raise ValueError("The SQL row source states an order that is not a list of fields")
    return []


def unavailable_entity(error):
    return {"notJudged": ENGINE_UNAVAILABLE, "engineError": first_line(error)}


def column_index(entity, name):
    return next(i for i, col in enumerate(entity["columns"]) if col["name"].casefold() == name.casefold())


def integer_keys(entity, name):
    index = column_index(entity, name)
    return sorted({int(row[index]["decimal"]) for row in entity["rows"] if row[index]["kind"] != "null"})


def sample_aggregates(db, plan, entities):
    spec = plan["aggregate"]
    identity, host_identity = spec["entity"], spec["hostEntity"]
    if any("notJudged" in entities[name] for name in (identity, host_identity)):
        return []
    source = sql_name(plan["sources"][identity])
    field = sql_name(spec["field"])
    link = sql_name(spec["link"])
    argument = " * ".join(sql_name(name) for name in spec["factors"])
    if any(col["name"].casefold() == spec["field"].casefold() for col in entities[identity]["columns"]):
        raise ValueError("The aggregate column already exists")
    try:
        columns = dao_read(db, f"SELECT {source}.*, {argument} AS {field} FROM {source}")
        columns["columns"][column_index(columns, spec["field"])]["generatedForAggregate"] = True
        totals = []
        for key in integer_keys(entities[host_identity], spec["hostKey"]):
            value = dao_read(db, f"SELECT Sum({argument}) AS Total FROM {source} WHERE {link} = {key}")
            totals.append({"entity": identity, "field": spec["field"], "parent": [exact(key)],
                           "value": value["rows"][0][0]})
        entities[identity] = columns
        return totals
    except pythoncom.com_error as error:
        entities[identity] = unavailable_entity(error)
        return []


def engine_record(database, *, sample_plan=None):
    with dao_database(database, read_only=True) as db:
        if sample_plan is not None:
            entities = {}
            for identity, source in sample_plan["sources"].items():
                try:
                    read = dao_read(db, source)
                    if identity.startswith("rowsource:"):
                        read["order"] = stated_order(source)
                    entities[identity] = read
                except pythoncom.com_error as error:
                    entities[identity] = unavailable_entity(error)
            aggregates = sample_aggregates(db, sample_plan, entities)
            return {"version": 1, "entities": entities, "aggregates": aggregates, "complete": True}
        entities = {
            f"table:{table}": dao_read(db, f"SELECT * FROM {sql_name(table)} ORDER BY {sql_name(key)}")
            for table, key in (("Parts", "PartID"), ("Stages", "StageID"), ("Lots", "LotID"), ("LotLines", "LineID"))
        }
        for name in QUERIES:
            entities[f"query:{name}"] = dao_read(db, name)
        entities["rowsource:F1.FindPart"] = dao_read(db, SQL_FIND)
        entities["rowsource:F1.FindPart"]["order"] = stated_order(SQL_FIND)
        # The footer is the fifth control in this form.
        field = "rfm_sum_4"
        if any(col["name"].casefold() == field.casefold()
               for col in entities["query:qLotLines"]["columns"]):
            raise ValueError("The aggregate column already exists")
        entities["query:qLotLines"] = dao_read(
            db, f"SELECT qLotLines.*, LinePrice * Units AS {field} FROM qLotLines"
        )
        columns = entities["query:qLotLines"]
        columns["columns"][column_index(columns, field)]["generatedForAggregate"] = True
        aggregates = []
        for lot in entities["table:Lots"]["rows"]:
            key = lot[0]
            total = dao_read(
                db, f"SELECT Sum(LinePrice * Units) AS Total FROM qLotLines WHERE LotID = {key['decimal']}"
            )
            aggregates.append({
                "entity": "query:qLotLines", "field": field, "parent": [key], "value": total["rows"][0][0],
            })
        return {"version": 1, "entities": entities, "aggregates": aggregates, "complete": True}


HEX_VALUE_TAIL = r"((?:[ \t]+0x[0-9a-fA-F]+ *,?\n)+)([ \t]*End)$"
PRINTER = re.compile(r"(?m)^([ \t]+Prt(?:Mip|DevModeW?|DevNamesW?) = Begin\n)" + HEX_VALUE_TAIL)
IMAGE = re.compile(r"(?m)^([ \t]+ImageData = Begin\n)" + HEX_VALUE_TAIL)
GENERATED = re.compile(r'(<dataroot\b[^>]*\bgenerated=")[^"]*(")')
DATA_SOURCE = re.compile(r"(<DataSourceName>)[^<]*(</DataSourceName>)")
SCRUBBED_SOURCE = r"C:\synthetic\linked.accdb"


def zero_value_block(match):
    body = re.sub(r"0x([0-9a-fA-F]+)", lambda hexes: "0x" + "0" * len(hexes[1]), match[2])
    return match[1] + body + match[3]


def decode_part(raw):
    if raw.startswith(b"\xff\xfe"):
        return raw[2:].decode("utf-16le"), "utf-16le", True
    if raw.startswith(b"\xef\xbb\xbf"):
        return raw[3:].decode("utf-8"), "utf-8", True
    if len(raw) >= 4 and raw[1] == raw[3] == 0 and raw[0] != 0:
        return raw.decode("utf-16le"), "utf-16le", False
    return raw.decode("utf-8"), "utf-8", False


def json_bytes(value):
    return (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode("utf-8")


def parts(package):
    manifest = []
    files = {}
    picture_suffixes = {".png", ".jpg", ".jpeg", ".gif", ".bmp", ".ico"}
    with ZipFile(package) as archive:
        for member in sorted(archive.infolist(), key=lambda part: part.filename):
            if member.is_dir():
                continue
            name = PurePosixPath(member.filename)
            if name.is_absolute() or ".." in name.parts or "\\" in member.filename or ":" in member.filename:
                raise ValueError("Unsafe template part name")
            if name.as_posix() in files or any(part["name"] == name.as_posix() for part in manifest):
                raise ValueError("Duplicate template part")
            raw = archive.read(member)
            entry = {"name": member.filename, "bytes": len(raw)}
            manifest.append(entry)
            extension = name.suffix.lower()
            if extension == ".thmx" or extension in picture_suffixes:
                entry["binary"] = True
                if raw == EMBLEM:
                    entry["stored"] = True
                    files[member.filename] = raw
                continue
            text, encoding, bom = decode_part(raw)
            newline = "crlf" if "\r\n" in text else "none"
            text = text.replace("\r\n", "\n")
            if "\r" in text or (newline == "none" and "\n" in text):
                raise ValueError("Unexpected template line endings")
            entry.update(encoding=encoding, bom=bom, newline=newline)
            scrubbed = []
            for kind, pattern, substitute in (
                ("generated", GENERATED, lambda m: m[1] + "2000-01-01T00:00:00" + m[2]),
                ("printer", PRINTER, zero_value_block),
                ("image", IMAGE, zero_value_block),
                ("dataSource", DATA_SOURCE, lambda m: m[1] + SCRUBBED_SOURCE + m[2]),
            ):
                text, changes = pattern.subn(substitute, text)
                if changes:
                    scrubbed.append(kind)
            if scrubbed:
                entry["scrubbed"] = scrubbed
            files[member.filename] = text.encode("utf-8")
    files["parts.json"] = json_bytes(manifest)
    return files


PRIVATE_PATH = re.compile(r"(?i)\b[a-z]:[\\/]|\\\\[a-z0-9.$_-]+\\[a-z0-9.$_-]+")
UPN = re.compile(r"(?i)\b[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}\b")
HEX_LINE = re.compile(r"(?m)^[ \t]*0x([0-9a-fA-F]+) *,?[ \t]*$")


def assert_public(files, scratch):
    private = {socket.gethostname(), str(scratch), str(scratch).replace("\\", "/")}
    for name in ("USERNAME", "USERDOMAIN", "COMPUTERNAME", "USERDNSDOMAIN",
                 "AZURE_TENANT_ID", "TENANT_ID", "ENTRA_TENANT_ID"):
        private.add(os.environ.get(name, ""))
    private = {item.casefold() for item in private if len(item) >= 3}

    def check(text):
        low = text.casefold()
        if any(needle in low for needle in private):
            raise ValueError("Output contains a private identifier")
        if PRIVATE_PATH.search(text.replace(SCRUBBED_SOURCE, "")) or UPN.search(text):
            raise ValueError("Output contains a path or account name")

    for name, blob in files.items():
        check(name)
        if blob == EMBLEM:
            # The only retained binary member is the invented picture.
            continue
        text = blob.decode("utf-8")
        check(text)
        for block in re.findall(r"(?m)(?:^[ \t]*0x[\da-fA-F]+ *,?[ \t]*\n)+", text):
            raw = bytes.fromhex("".join(HEX_LINE.findall(block)))
            check(raw.decode("latin-1"))
            check(raw.decode("utf-16le", errors="ignore"))


REGISTRY = {
    "localeName": "LocaleName", "decimal": "sDecimal", "groupingSymbol": "sThousand",
    "grouping": "sGrouping", "digits": "iDigits", "leadingZero": "iLZero",
    "negativeNumber": "iNegNumber", "negativeSign": "sNegativeSign", "currencySymbol": "sCurrency",
    "currencyPositive": "iCurrency", "currencyNegative": "iNegCurr", "currencyDigits": "iCurrDigits",
    "currencyDecimal": "sMonDecimalSep", "currencyGroupingSymbol": "sMonThousandSep",
    "currencyGrouping": "sMonGrouping", "dateSeparator": "sDate", "shortDate": "sShortDate",
    "longDate": "sLongDate", "timeSeparator": "sTime", "longTime": "sTimeFormat",
    "shortTime": "sShortTime", "am": "s1159", "pm": "s2359",
}


def regional_settings(app):
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Control Panel\International") as registry:
        settings = {name: winreg.QueryValueEx(registry, key)[0] for name, key in REGISTRY.items()}
    for name in ("digits", "negativeNumber", "currencyPositive", "currencyNegative", "currencyDigits"):
        settings[name] = int(settings[name])
    settings["leadingZero"] = settings["leadingZero"] == "1"
    for name, date, count, pattern in (
        ("months", "DateSerial(2000, {}, 1)", 12, "mmmm"),
        ("monthsShort", "DateSerial(2000, {}, 1)", 12, "mmm"),
        ("days", "DateSerial(2000, 1, 1 + {})", 7, "dddd"),
        ("daysShort", "DateSerial(2000, 1, 1 + {})", 7, "ddd"),
    ):
        settings[name] = [app.Eval(f'Format({date.format(i)}, "{pattern}")') for i in range(1, count + 1)]
    return settings


UNAVAILABLE = (AttributeError, pythoncom.com_error)


def get(item, prop, default=None):
    try:
        return getattr(item, prop)
    except UNAVAILABLE:
        return default


def rectangle(left, top, width, height):
    return dict(unit="twips", left=left, top=top, width=width, height=height)


def where_key(name, key):
    if type(key) is not int:
        raise TypeError("Expected an integer key")
    return f"{sql_name(name)} = {key}"


@contextmanager
def opened_form(app, name, where="", *, view=AC_NORMAL, edit=False, window=AC_NORMAL):
    # Supply the form filter and window mode with all intervening arguments.
    mode = AC_DATA_EDIT if edit else AC_FORM_PROPERTY_SETTINGS
    app.DoCmd.OpenForm(name, view, "", where, mode, window, "")
    try:
        yield app.Forms.Item(name)
    finally:
        app.DoCmd.Close(AC_FORM, name, AC_SAVE_NO)


def check_opened_key(form, field, key):
    clone = form.RecordsetClone
    try:
        if clone.BOF and clone.EOF:
            raise ValueError("OpenForm found no record at the requested key")
        clone.MoveFirst()
        actual = clone.Fields.Item(field).Value
        clone.MoveNext()
        if actual != key or not clone.EOF:
            raise ValueError("OpenForm did not filter to the requested key")
    finally:
        clone.Close()


def unavailable_item(name, record=None):
    return {
        "item": name, "record": record, "rect": None, "text": None, "value": None,
        "rows": None, "state": None, "properties": {}, "notJudged": ENGINE_UNAVAILABLE,
    }


def unavailable_scenario(label, steps, controls):
    return {
        "id": label, "steps": steps, "state": {"notJudged": ENGINE_UNAVAILABLE}, "window": None,
        "items": [unavailable_item(name) for name in controls], "tables": [],
    }


def open_step(page, field, key):
    return {"kind": "open", "page": page,
            "at": [] if key is None else [{"field": field, "value": exact(key)}]}


class HtmlTable(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.rows = []
        self.row = None
        self.cell = None

    def handle_starttag(self, tag, _attrs):
        if tag == "tr":
            self.row = []
        elif tag in ("th", "td") and self.row is not None:
            self.cell = []

    def handle_data(self, text):
        if self.cell is not None:
            self.cell.append(text)

    def handle_endtag(self, tag):
        if tag in ("th", "td") and self.cell is not None:
            text = "".join(self.cell)
            self.row.append("" if text == "\u00a0" else text)
            self.cell = None
        elif tag == "tr" and self.row is not None:
            if self.row:
                self.rows.append(self.row)
            self.row = None


class Readings:
    def __init__(self, app, scratch, slots, unavailable_controls, focus_events, *, geometry_only=False):
        self.app = app
        self.scratch = scratch
        self.slots = slots
        self.unavailable_controls = unavailable_controls
        self.focus_events = focus_events
        self.geometry_only = geometry_only
        self.readers = []
        self.effects = []
        self.formats = []
        self.exports = 0

    def html(self, name):
        path = self.scratch / f"form-output-{self.exports}.html"
        self.exports += 1
        try:
            self.app.DoCmd.OutputTo(AC_FORM, name, "HTML (*.html)", str(path), False)
        except UNAVAILABLE as error:
            return [], [], first_line(error)
        data = path.read_bytes()
        meta = re.search(rb"""<meta\b[^>]*\bcharset\s*=\s*["']?([-\w.]+)""", data, re.I)
        parser = HtmlTable()
        parser.feed(data.decode(meta[1].decode("ascii") if meta else "windows-1252"))
        parser.close()
        if not parser.rows:
            return [], [], "OutputTo did not produce a table"
        return parser.rows[0], parser.rows[1:], None

    def snapshot_state(self, form):
        watched = self.slots.get(form.Name, ())
        return (
            tuple(get(form, name) for name in ("Dirty", "NewRecord", "CurrentRecord", "FilterOn", "Filter")),
            tuple((name, *(get(form.Controls.Item(name), flag) for flag in ("Visible", "Enabled", "Locked")))
                  for name in watched),
        )

    def measure_text(self, form, control, kind, record, html, index, rich):
        column_names, data, output_error = html
        before = self.snapshot_state(form)
        active_before = get(get(self.app.Screen, "ActiveControl"), "Name")
        events_before = self.focus_events()
        try:
            control.SetFocus()
            raw_text = control.Text
            raw_text = "" if raw_text is None else str(raw_text)
            focus = self.app.PlainText(raw_text) if rich else raw_text
            focus_error = None
        except UNAVAILABLE as error:
            focus, focus_error = None, text_read_fault(error)
        events_after = self.focus_events()
        active_after = get(get(self.app.Screen, "ActiveControl"), "Name")
        changed = before != self.snapshot_state(form)
        source = get(control, "ControlSource") or ""
        aliases = [control.Name, source]
        if kind in (TEXT, COMBO):
            labels = get(control, "Controls")
            if labels is not None:
                aliases.extend(get(label, "Caption", "") for label in labels)
        positions = [j for j, heading in enumerate(column_names) if heading in aliases]
        output = None
        if output_error is None:
            if len(positions) == 1 and index < len(data) and positions[0] < len(data[index]):
                output = data[index][positions[0]]
            else:
                output_error = "OutputTo did not have a cell for the control and record"
        row = {
            "form": form.Name, "control": control.Name, "kind": KINDS[kind], "record": record,
            "section": control.Section, "source": "expression" if source.startswith("=") else
            "bound" if source else "unbound",
            "visible": get(control, "Visible"), "enabled": get(control, "Enabled"),
            "locked": get(control, "Locked"), "view": form.CurrentView, "defaultView": form.DefaultView,
            "focus": {"text": focus} if focus_error is None else focus_error,
            "outputTo": {"text": output} if output_error is None else {"notJudged": output_error},
            "agree": None if focus is None or output is None else focus == output,
            "dirtyBefore": before[0][0], "dirtyAfter": get(form, "Dirty"),
            "stateChanged": changed,
            "activeControlChanged": active_before != active_after,
            "focusEvents": (events_after - events_before if events_after is not None else
                            {"notJudged": "No focus event observer"}),
        }
        if kind == TEXT:
            row.update(format=get(control, "Format"), decimalPlaces=get(control, "DecimalPlaces"))
            if form.Name == "M2" and control.Name.startswith("Format"):
                self.formats.append(row)
        self.readers.append(row)
        if changed:
            self.effects.append({
                "form": form.Name, "control": control.Name, "record": record,
                "before": before, "after": self.snapshot_state(form),
            })
        return focus, output, focus_error

    @staticmethod
    def sheet_columns(controls):
        return [
            {
                "name": control.Name,
                "order": get(control, "ColumnOrder"),
                "tabIndex": get(control, "TabIndex"),
                "width": get(control, "ColumnWidth"),
                "hidden": get(control, "ColumnHidden"),
            }
            for control in controls
            if control.Section == DETAIL and control.ControlType in (TEXT, COMBO)
        ]

    def item(self, form, control, record, html, index, repeated):
        if control.Name in self.unavailable_controls.get(form.Name, ()):
            return unavailable_item(control.Name, record)
        kind = None if self.geometry_only else control.ControlType
        try:
            rect, reason = rectangle(*(getattr(control, name) for name in RECT_PROPS)), None
        except UNAVAILABLE as error:
            rect, reason = None, first_line(error)
        if self.geometry_only:
            return {"item": control.Name, "record": record, "rect": rect}
        properties = {}
        for name in (
            "ControlSource", "RowSource", "BoundColumn", "ColumnCount", "LimitToList",
            "LinkMasterFields", "LinkChildFields", "TabStop", "Format", "DecimalPlaces",
            "Visible", "Enabled", "Locked", "Caption",
        ):
            value = get(control, name)
            if value is not None:
                properties[name] = str(value)
        flags = {name.lower(): get(control, name) for name in ("Visible", "Enabled", "Locked")}
        state = flags if all(flag is not None for flag in flags.values()) else None
        rows = value = text = None
        text_error = None
        rich = kind == TEXT and bool(properties.get("ControlSource")) and get(control, "TextFormat") == 1
        focus, output, focus_error = self.measure_text(form, control, kind, record, html, index, rich)
        if kind in (TEXT, COMBO, GROUP):
            try:
                value = exact(control.Value)
            except (*UNAVAILABLE, TypeError) as error:
                reason = reason or first_line(error)
            if rich:
                text = focus
            else:
                text = output if repeated and output is not None else focus if focus is not None else output
            if text is None:
                text_error = focus_error or {"error": "accessReadError"}
        elif kind in (LABEL, BUTTON):
            try:
                caption = control.Caption
                text = "" if caption is None else str(caption)
            except UNAVAILABLE as error:
                text_error = text_read_fault(error)
        else:
            # The option label and the controls inside a subform are separate items.
            text = ""
        if kind == OPTION:
            try:
                properties["OptionValue"] = str(control.OptionValue)
            except UNAVAILABLE as error:
                reason = reason or first_line(error)
            try:
                control.Value
            except UNAVAILABLE as error:
                self.readers[-1]["standaloneValue"] = {"notJudged": first_line(error)}
        if kind == COMBO:
            try:
                count, width = control.ListCount, control.ColumnCount
                properties["ListCount"] = str(count)
                rows = [[exact(indexed_property(control, "Column", c, r)) for c in range(width)]
                        for r in range(count)]
            except (*UNAVAILABLE, TypeError) as error:
                reason = reason or first_line(error)
        if kind == SUBFORM:
            try:
                clone = control.Form.RecordsetClone
                try:
                    columns, rows = dao_snapshot(clone)
                    properties["Columns"] = json.dumps([field["name"] for field in columns])
                    properties["RecordCount"] = str(len(rows))
                finally:
                    clone.Close()
            except UNAVAILABLE as error:
                reason = reason or first_line(error)
        if text_error is not None:
            reason = text_error.get("notJudged") or text_error["error"]
        elif control.Name in self.slots.get(form.Name, ()):
            reason = "set by a slot"
        item = {
            "item": control.Name, "record": record, "rect": rect, "text": text, "value": value,
            "rows": rows, "state": state, "properties": properties, "notJudged": reason,
        }
        if text_error is not None and "accessError" in text_error:
            item["accessError"] = text_error["accessError"]
        return item

    def scenario(self, form, label, host, key_field, key, *, subform=None, edit=False, measure=False):
        form_name = form.Name
        states = {}
        window = None
        if not self.geometry_only:
            for name in FORM_STATE:
                try:
                    states[name] = str(getattr(form, name))
                except UNAVAILABLE as error:
                    states[name] = f"notJudged: {first_line(error)}"
            try:
                states["Recordset.Updatable"] = str(form.Recordset.Updatable)
            except UNAVAILABLE as error:
                states["Recordset.Updatable"] = f"notJudged: {first_line(error)}"
            if edit:
                states.update(DataMode="Edit", WindowMode="Normal")
            try:
                window = rectangle(0, 0, form.InsideWidth, form.InsideHeight)
            except UNAVAILABLE:
                pass
        controls = [control for control in form.Controls if control.ControlType in KINDS]
        repeated = form.DefaultView in (1, 2)
        ordered = []
        keys = []
        read_keys = not self.geometry_only and not measure
        if not self.geometry_only and form.CurrentView == AC_CURRENT_DATASHEET and not measure:
            states["DatasheetColumns"] = json.dumps(self.sheet_columns(controls), ensure_ascii=False)
            height = get(form, "RowHeight")
            if height is not None:
                states["RowHeight"] = str(height)
        if repeated:
            cursor = form.RecordsetClone
            try:
                fields = list(cursor.Fields) if read_keys else ()
                if not (cursor.BOF and cursor.EOF):
                    cursor.MoveFirst()
                    while not cursor.EOF:
                        ordered.append(cursor.Bookmark)
                        if read_keys:
                            try:
                                keys.append([{"field": field.Name, "value": exact(field.Value)} for field in fields])
                            except (*UNAVAILABLE, TypeError):
                                keys.append(None)
                        cursor.MoveNext()
            finally:
                cursor.Close()
            if read_keys:
                states["RecordKeys"] = json.dumps(keys, ensure_ascii=False)
        html = None
        if not self.geometry_only:
            states["RecordCount"] = str(len(ordered) if repeated else int(not form.Recordset.EOF))
            html = self.html(form_name)
            if repeated and html[2] is None and len(html[1]) != len(ordered):
                html = ([], [], "OutputTo did not export the same set of records")
        items = []
        if subform is not None:
            try:
                subform.SetFocus()
            except UNAVAILABLE:
                pass
        for control in controls:
            if repeated and control.Section == DETAIL:
                for index, bookmark in enumerate(ordered):
                    form.Bookmark = bookmark
                    items.append(self.item(form, control, index, html, index, True))
            else:
                items.append(self.item(form, control, None, html, 0, False))
        if states.get("RecordCount") == "0":
            for item in items:
                if (item.get("accessError") == 2185 and item["text"] is None
                        and item["properties"].get("ControlSource", "").startswith("=")):
                    item["notJudged"] = "sourceReaderLimit"
        return {
            "id": label, "steps": [] if measure else [open_step(host, key_field, key)],
            "state": states, "window": window, "items": items, "tables": [],
        }


def source_key(name, query_names, table_names, *, rowsource=None):
    if name in query_names:
        return f"query:{name}", name
    if name in table_names:
        return f"table:{name}", name
    if name.lstrip().upper().startswith("SELECT") and rowsource is not None:
        return rowsource, name
    raise ValueError("No engine identity for the source")


def sample_plan(app):
    # Identify the two hosts by their bindings and child views, not by their names.
    names = [item.Name for item in app.CurrentProject.AllForms]
    query_names = {item.Name for item in app.CurrentData.AllQueries}
    table_names = {item.Name for item in app.CurrentData.AllTables}
    profiles, controls, footers = {}, {}, {}
    for name in names:
        with opened_form(app, name, view=AC_DESIGN) as form:
            subs, combos = [], []
            controls[name] = {}
            footers[name] = []
            for index, control in enumerate(form.Controls):
                kind = control.ControlType
                if kind in KINDS:
                    source = get(control, "ControlSource") or ""
                    controls[name][control.Name] = source
                    if kind == TEXT and control.Section == FOOTER:
                        footers[name].append((index, source))
                if kind == SUBFORM and control.SourceObject:
                    child = control.SourceObject.removeprefix("Form.")
                    subs.append((control.Name, child, control.LinkMasterFields, control.LinkChildFields))
                if kind == COMBO:
                    combos.append((control.Name, control.ControlSource, control.RowSource))
            profiles[name] = (form.DefaultView, form.PopUp, form.RecordSource, subs, combos)
    f1 = [
        name for name, (view, popup, _source, subs, combos) in profiles.items()
        if view == 0 and popup and len(subs) == 1 and profiles.get(subs[0][1], (-1,))[0] == 2
        and any(not source and rows and rows.lstrip().upper().startswith("SELECT") for _, source, rows in combos)
    ]
    f3 = [
        name for name, (view, popup, _source, subs, combos) in profiles.items()
        if view == 0 and popup and len(subs) == 2 and sum(bool(link[2]) for link in subs) == 1
        and sum(bool(bound and rows in query_names) for _, bound, rows in combos) == 2
    ]
    if len(f1) != 1 or len(f3) != 1:
        raise ValueError("Could not identify exactly one host of each form shape")
    hosts, sources, pages = {}, {}, []
    for name in (f1[0], f3[0]):
        _view, _popup, _source, subs, _combos = profiles[name]
        linked = next(link for link in subs if link[2])
        field = linked[2]
        if ";" in field:
            raise ValueError("Expected one host key")
        subs = sorted(subs, key=lambda sub: not sub[2])
        hosts[name] = {"key": field, "children": [(c, target) for c, target, _, _ in subs]}
        pages.extend((name, *(target for _, target, _, _ in subs)))
    records, lists = {}, {}
    for name in pages:
        _view, _popup, source, _subs, combos = profiles[name]
        identity, sql = source_key(source, query_names, table_names)
        sources[identity] = sql
        records[name] = identity
        lists[name] = {}
        for control, _bound, rows in combos:
            identity, sql = source_key(rows, query_names, table_names, rowsource=f"rowsource:{name}.{control}")
            sources[identity] = sql
            lists[name][control] = identity
    _, f2, f3_name, f4, _ = pages
    _, _, host_key, child_link = next(sub for sub in profiles[f3_name][3] if sub[1] == f4)
    totals = [
        (index, match.groups()) for index, source in footers[f4]
        if (match := re.fullmatch(r"=Sum\(\[([^\]]+)\]\s*\*\s*\[([^\]]+)\]\)", source, re.I))
    ]
    if len(totals) != 1 or ";" in child_link:
        raise ValueError("Expected one linked footer sum over two fields")
    index, factors = totals[0]
    return {
        "hosts": hosts, "sources": sources, "pages": pages, "navigation": f3_name,
        "navigationSource": f2,
        "records": records, "controls": {name: controls[name] for name in pages}, "lists": lists,
        "aggregate": {"entity": records[f4], "hostEntity": records[f3_name], "hostKey": host_key,
                      "link": child_link, "field": f"rfm_sum_{index}", "factors": factors},
    }


def apply_engine_availability(plan, engine):
    unavailable = {name for name, entity in engine["entities"].items() if "notJudged" in entity}
    pages = {page for page, source in plan["records"].items() if source in unavailable}
    controls = {
        page: {control for control, source in lists.items() if source in unavailable}
        for page, lists in plan["lists"].items()
    }
    for page, host in plan["hosts"].items():
        for control, child in host["children"]:
            if page in pages:
                pages.add(child)
            if child in pages:
                controls[page].add(control)
    for page, expressions in plan["controls"].items():
        while True:
            blocked = controls[page]
            references = {f"[{name.casefold()}]" for name in blocked}
            dependent = {
                control for control, expression in expressions.items()
                if expression.startswith("=") and any(ref in expression.casefold() for ref in references)
            }
            if dependent <= blocked:
                break
            blocked.update(dependent)
    plan["unavailablePages"] = pages
    plan["unavailableControls"] = controls


SYNTHETIC_PLAN = {
    "hosts": {
        "F1": {"key": "PartID", "keys": [1, 2, 3], "children": [("PartLots", "F2")]},
        "F3": {"key": "LotID", "keys": [1, 2, 3], "children": [("LotLines", "F4"), ("History", "F5")]},
    },
    "pages": ["F1", "F2", "F3", "F4", "F5"],
    "navigation": "F3",
    "navigationKey": 2,
    "slots": {"F3": ["StageHint"]},
}


def read_run(app, database, folder, plan, measure, focus_events, *, regional=None, geometry_only=False):
    app.OpenCurrentDatabase(str(database), False)
    try:
        close_startup_objects(app)
        blocked = plan.get("unavailablePages", ())
        reader = Readings(
            app, folder, plan["slots"], plan.get("unavailableControls", {}), focus_events,
            geometry_only=geometry_only,
        )
        if regional is None and not geometry_only:
            regional = regional_settings(app)
        views = {}
        boxes = {}
        if measure is not None:
            for name, creation in measure.items():
                if "notMade" in creation:
                    views[name] = creation
                    continue
                with opened_form(app, name) as form:
                    if not geometry_only:
                        views[name] = {**creation, "defaultView": form.DefaultView, "currentView": form.CurrentView}
                    if name == "P":
                        boxes = reader.scenario(form, "positions", name, "", 0, measure=True)
            with opened_form(app, "M2", view=AC_DATASHEET) as form:
                reader.scenario(form, "formats", "M2", "", 0, measure=True)
        pages = {name: [] for name in plan["pages"]}
        for name, host in plan["hosts"].items():
            field = host["key"]
            if name in blocked:
                steps = [open_step(name, field, None)]
                for page in (name, *(target for _, target in host["children"])):
                    pages[page].append(unavailable_scenario("unavailable", steps, plan["controls"][page]))
                continue
            for index, key in enumerate(host["keys"], 1):
                label = f"key-{index}"
                with opened_form(app, name, where_key(field, key)) as form:
                    check_opened_key(form, field, key)
                    pages[name].append(reader.scenario(form, label, name, field, key))
                    for link, child in host["children"]:
                        if child in blocked:
                            steps = [open_step(name, field, key)]
                            pages[child].append(unavailable_scenario(label, steps, plan["controls"][child]))
                            continue
                        subform = form.Controls.Item(link)
                        try:
                            child_form = subform.Form
                        except UNAVAILABLE as error:
                            pages[child].append({
                                "id": label, "steps": [{"kind": "open", "page": name,
                                    "at": [{"field": field, "value": exact(key)}]}],
                                "state": {"read": f"notJudged: {first_line(error)}"},
                                "window": None, "items": [], "tables": [],
                            })
                            continue
                        pages[child].append(reader.scenario(
                            child_form, label, name, field, key, subform=subform
                        ))
        target = plan["navigation"]
        host = plan["hosts"][target]
        field = host["key"]
        if target in blocked or plan.get("navigationSource") in blocked:
            pages[target].append(unavailable_scenario(
                "navigation", [open_step(target, field, None)], plan["controls"][target],
            ))
        else:
            key = plan.get("navigationKey", host["keys"][0])
            with opened_form(app, target, where_key(field, key), edit=True) as form:
                check_opened_key(form, field, key)
                pages[target].append(reader.scenario(form, "navigation", target, field, key, edit=True))
        return {
            "version": 1, "source": "synthetic7" if measure is not None else "sample",
            "capturedWith": f"Microsoft Access {app.Version} build {app.Build}", "regional": regional,
            "pages": [{"page": name, "scenarios": scenarios} for name, scenarios in pages.items()],
            "complete": True,
        }, {
            "views": views, "positions": boxes, "formats": reader.formats,
            "readers": reader.readers, "focusEffects": reader.effects,
        }
    finally:
        app.CloseCurrentDatabase()


OBJECTS = "template/database/objects"
APPLICATION_XML = "{http://schemas.microsoft.com/office/accessservices/2009/11/application}"


def macro_documents(text):
    active = False
    payload = []
    for line in (line.strip() for line in text.splitlines()):
        comment = re.fullmatch(r'Comment\s*="(.*)"', line)
        if comment:
            active = comment[1].startswith("_AXL:")
            fragment = comment[1][5:] if active else None
        else:
            continuation = re.fullmatch(r'"(.*)"', line) if active else None
            active = continuation is not None
            fragment = continuation[1] if active else None
        if fragment is not None:
            payload.append(re.sub(r"\\(0[0-7]{2}|.)",
                                  lambda m: chr(int(m[1], 8)) if len(m[1]) == 3 else m[1], fragment))
    for text in re.split(r"(?=<\?xml)", "".join(payload)):
        xml = re.sub(r"^<\?xml[^>]*\?>", "", text.strip())
        if xml.strip():
            if re.search(r"<!\s*(?:DOCTYPE|ENTITY)\b", xml, re.I):
                raise ValueError("Macro document declarations are not read")
            yield ET.fromstring(xml)


def sample_slots(package, plan):
    names = {name.casefold(): name for name in plan["pages"]}
    controls = {page: {name.casefold(): name for name in sources}
                for page, sources in plan["controls"].items()}
    subforms = {page: {name.casefold(): child for name, child in host["children"]}
                for page, host in plan["hosts"].items()}
    slots = {page: set() for page in plan["pages"]}
    with ZipFile(package) as archive:
        for page in plan["pages"]:
            member = archive.getinfo(f"{OBJECTS}/form{page}.txt")
            if member.file_size > 8 * 1024 * 1024:
                raise ValueError("Form part is too large to read")
            text, _, _ = decode_part(archive.read(member))
            for doc in macro_documents(text):
                for action in doc.iter(APPLICATION_XML + "Action"):
                    argument = {"SetProperty": "ControlName", "SetValue": "Item"}.get(action.get("Name"))
                    if argument is None:
                        continue
                    path = next((arg.text for arg in action.iter(APPLICATION_XML + "Argument")
                                 if arg.get("Name") == argument), "") or ""
                    terms = [(bracketed or bare).strip().casefold() for bracketed, bare
                             in re.findall(r"\[([^\]]+)\]|([^!\.\[\]]+)", path)]
                    target = page
                    if len(terms) >= 3 and terms[0] == "forms":
                        target = names.get(terms[1])
                        terms = terms[2:]
                    if len(terms) == 3 and terms[1] == "form":
                        target = subforms.get(target, {}).get(terms[0])
                        terms = terms[2:]
                    if len(terms) == 1 and terms[0] in controls.get(target, {}):
                        slots[target].add(controls[target][terms[0]])
    return slots


def package_views(fixture, measured):
    for name, view in measured["views"].items():
        part = fixture.get(f"{OBJECTS}/form{name}.txt")
        found = re.search(rb"(?m)^    DefaultView =(\d+)$", part) if part else None
        view["formWritten"] = part is not None
        view["defaultViewWritten"] = int(found[1]) if found else None
    text = fixture[f"{OBJECTS}/formP.txt"].decode("utf-8")
    for item in measured["positions"]["items"]:
        name = re.escape(item["item"])
        before = re.search(rf'(?m)^([ \t]+)Name ="{name}"$', text)
        if before is None:
            raise RuntimeError("A measured control was not written")
        properties = {}
        for line in reversed(text[:before.start()].splitlines()):
            line = line.strip()
            if line.startswith("Begin "):
                break
            match = re.fullmatch(r"(Left|Top|Width|Height) =(-?\d+)", line)
            if match:
                properties[match[1].lower()] = int(match[2])
        item["written"] = properties


def edges(rect):
    if rect is None:
        return ()
    left, top, width, height = (rect[name.lower()] for name in RECT_PROPS)
    return left, top, left + width, top + height


def runtime_spread(first, second):
    def geometry(capture):
        ref, measured = capture
        pages = [*ref["pages"], {"page": "P", "scenarios": [measured["positions"]]}]
        return {
            (page["page"], scenario["id"], item["item"], item["record"]): edges(item["rect"])
            for page in pages for scenario in page["scenarios"] for item in scenario["items"]
        }

    a, b = geometry(first), geometry(second)
    if a.keys() != b.keys():
        raise ValueError("The two Access runs did not read the same controls")
    differences = Counter(abs(x - y) for key in a for x, y in zip(a[key], b[key], strict=True))
    return {
        "edgeDifferencesTwips": dict(sorted(differences.items())),
        "maximumTwips": max(differences, default=0),
    }


def dialog_result(database, form):
    try:
        with access(limit=12) as app:
            app.OpenCurrentDatabase(str(database), False)
            start = time.monotonic()
            with opened_form(app, form, window=AC_DIALOG) as opened:
                return {"returned": True, "seconds": round(time.monotonic() - start, 2),
                        "popUp": opened.PopUp, "modal": opened.Modal}
    except TimeoutError:
        return {"returned": False, "instanceLimitSeconds": 12}


def discrepancies(measured):
    if measured["dpi"] != 96:
        yield {"case": "P dpi", "access": measured["dpi"], "expected": 96}
    for name, expected in (("M0", 0), ("M1", None), ("M2", 2), ("M3", 5), ("M4", None)):
        view = measured["views"][name]
        if name == "M4" and "notMade" in view:
            continue
        if not view["formWritten"] or view["defaultViewWritten"] != expected:
            yield {"case": f"{name} DefaultView", "access": view, "expected": expected}
    for item in measured["positions"]["items"]:
        runtime = item["rect"]
        if runtime is None:
            continue
        for name, value in item["written"].items():
            if abs(runtime[name] - value) > 15:
                yield {"case": f"P {item['item']} {name}", "access": runtime[name], "expected": value}
    for effect in measured["focusEffects"]:
        yield {"case": "SetFocus changed state", "access": effect, "expected": "unchanged"}
    for row in measured["formats"]:
        if row["agree"] is False:
            yield {"case": f"OutputTo {row['control']}", "access": row["outputTo"],
                   "expected": row["focus"]}


def clean_folder(folder):
    for attempt in range(50):
        try:
            shutil.rmtree(folder)
            return
        except PermissionError as error:
            if error.winerror not in (32, 33) or attempt == 49:
                raise
            time.sleep(0.1)


def close_startup_objects(app):
    for kind, objects in ((AC_FORM, app.Forms), (3, app.Reports)):
        for name in [obj.Name for obj in objects]:
            app.DoCmd.Close(kind, name, AC_SAVE_NO)


def instantiate(sample, folder):
    template, database = folder / "template.accdt", folder / "sample.accdb"
    shutil.copyfile(sample, template)
    with access(limit=120) as app:
        app.NewCurrentDatabase(str(database), 12, str(template))
        current = app.CurrentProject
        counts = {
            "instantiated": database.is_file(), "automationSecurity": app.AutomationSecurity,
            "forms": current.AllForms.Count, "reports": current.AllReports.Count,
            "macros": current.AllMacros.Count, "modules": current.AllModules.Count,
            "openForms": app.Forms.Count, "openReports": app.Reports.Count,
        }
        close_startup_objects(app)
        app.CloseCurrentDatabase()
    return database, counts


def read_sample_plan(database):
    with access(limit=120) as app:
        app.OpenCurrentDatabase(str(database), False)
        try:
            close_startup_objects(app)
            return sample_plan(app)
        finally:
            app.CloseCurrentDatabase()


def prepare_sample_plan(plan, engine, package):
    apply_engine_availability(plan, engine)
    plan["slots"] = sample_slots(package, plan)
    for page, host in plan["hosts"].items():
        if page in plan["unavailablePages"]:
            continue
        entity = engine["entities"][plan["records"][page]]
        host["keys"] = integer_keys(entity, host["key"])[:3]
        if not host["keys"]:
            raise ValueError("No key to read")
    source, target = (plan[key] for key in ("navigationSource", "navigation"))
    if source not in plan["unavailablePages"] and target not in plan["unavailablePages"]:
        field = plan["hosts"][target]["key"]
        source_keys, target_keys = (
            set(integer_keys(engine["entities"][plan["records"][page]], field))
            for page in (source, target)
        )
        candidates = source_keys & target_keys
        if not candidates:
            raise ValueError("No navigation key in the source form belongs to the target")
        plan["navigationKey"] = min(candidates)


def engine_losses(engine, reference):
    scenarios = [scenario for page in reference["pages"] for scenario in page["scenarios"]]
    return {
        ENGINE_UNAVAILABLE: {
            "entities": sum("notJudged" in entity for entity in engine["entities"].values()),
            "scenarios": sum(scenario["state"].get("notJudged") == ENGINE_UNAVAILABLE for scenario in scenarios),
            "items": sum(item["notJudged"] == ENGINE_UNAVAILABLE
                         for scenario in scenarios for item in scenario["items"]),
        },
    }


def write_files(out, files):
    for name, blob in files.items():
        target = out.joinpath(*PurePosixPath(name).parts)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(blob)


def run(args):
    output = args.out.resolve() if args.out else HERE
    source_root = HERE.parents[4]
    if args.sample is not None:
        if args.out is None or output.is_relative_to(source_root) or output.exists():
            raise ValueError("Sample output needs a new directory outside the source tree")
        output.mkdir()
        folder = output / "scratch"
    else:
        if args.out is not None and (not output.is_relative_to(source_root) or output.exists()):
            raise ValueError("Synthetic output needs a new directory under the source root")
        folder = Path.cwd() / ".access-forms-oracle"
    fixture_dir = output / "synthetic7" if args.out else HERE.parent / "synthetic7"
    if any((output / name).exists() for name in ("access.json", "engine.json", "measured.json")):
        raise ValueError("Output records already exist; choose a new directory with --out")
    if args.sample is None and fixture_dir.exists():
        raise ValueError("Fixture already exists; choose a new directory with --out")
    folder.mkdir()
    try:
        dpi = read_dpi()
        if args.sample is None:
            database, package, measure = build_database(folder)
            fixture = parts(package)
            sample_counts = None
        else:
            database, sample_counts = instantiate(args.sample.resolve(), folder)
            fixture, measure = {}, None
        engine_copy, access_copy = folder / "engine.accdb", folder / "read.accdb"
        shutil.copyfile(database, engine_copy)
        shutil.copyfile(database, access_copy)
        plan = SYNTHETIC_PLAN if args.sample is None else read_sample_plan(access_copy)
        engine = engine_record(engine_copy, sample_plan=None if args.sample is None else plan)
        if args.sample is not None:
            prepare_sample_plan(plan, engine, folder / "template.accdt")
        first_folder = folder / "first"
        first_folder.mkdir()
        with access(limit=REFERENCE_READ_SECONDS) as app, observe_focus(app) as focus_events:
            reference, measured = read_run(app, access_copy, first_folder, plan, measure, focus_events)
        engine["regional"] = reference["regional"]
        if measure is not None:
            second_folder = folder / "second"
            second_folder.mkdir()
            with access(limit=REFERENCE_READ_SECONDS) as app:
                second = read_run(
                    app, access_copy, second_folder, plan, measure, None,
                    regional=engine["regional"], geometry_only=True,
                )
            measured["runtimeSpread"] = runtime_spread((reference, measured), second)
            measured["g4bTolerance"] = {"dpi": 96, "pixelsPerEdge": 1}
            package_views(fixture, measured)
        measured["dpi"] = dpi
        dialog = next((page for page in plan["hosts"] if page not in plan.get("unavailablePages", ())), None)
        measured["dialog"] = dialog_result(access_copy, dialog) if dialog else {"notJudged": ENGINE_UNAVAILABLE}
        if sample_counts is not None:
            sample_counts["notJudged"] = engine_losses(engine, reference)
            measured["sample"] = sample_counts
        measured["discrepancies"] = list(discrepancies(measured)) if measure is not None else []
        measured["complete"] = True
        files = {
            "engine.json": json_bytes(engine), "measured.json": json_bytes(measured),
            "access.json": json_bytes(reference),
        }
        assert_public(files, folder)
        assert_public(fixture, folder)
        if fixture:
            write_files(fixture_dir, fixture)
        write_files(output, files)
        print(json.dumps({
            "entities": len(engine["entities"]), "pages": len(reference["pages"]),
            "scenarios": sum(len(page["scenarios"]) for page in reference["pages"]),
            "readers": len(measured["readers"]), "discrepancies": len(measured["discrepancies"]),
            **({"sample": sample_counts} if sample_counts is not None else
               {"parts": len(json.loads(fixture["parts.json"]))}),
        }))
        return int(bool(measured["discrepancies"]))
    finally:
        clean_folder(folder)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--sample", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    try:
        return run(args)
    except Exception as error:
        line = first_line(error) if args.sample is None else type(error).__name__
        try:
            assert_public({"error": line.encode("utf-8")}, Path.cwd())
        except ValueError:
            line = type(error).__name__
        print(f"Access reading failed: {line}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
