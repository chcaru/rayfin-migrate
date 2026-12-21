"""The fixture exporter and reference reader, using COM-shaped fakes."""

from contextlib import contextmanager
import ctypes
import importlib.util
from io import BytesIO
import json
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import Mock, patch
from zipfile import ZipFile


def load_reader():
    modules = {name: ModuleType(name) for name in (
        "pythoncom", "win32api", "win32process", "win32com", "win32com.client", "winreg",
    )}
    modules["pythoncom"].com_error = type("ComError", (Exception,), {})
    client = modules["win32com.client"]
    client.Dispatch = client.DispatchEx = client.VARIANT = Mock(side_effect=AssertionError("native COM"))
    spec = importlib.util.spec_from_file_location("forms_access", Path(__file__).with_name("forms_access.py"))
    reader = importlib.util.module_from_spec(spec)
    with patch.dict(sys.modules, modules), patch.object(ctypes, "windll", Mock(), create=True), \
            patch.object(ctypes, "WINFUNCTYPE", ctypes.CFUNCTYPE, create=True):
        spec.loader.exec_module(reader)
    return reader


reader = load_reader()


class TemplatePartsTest(unittest.TestCase):
    def test_image_scrub_preserves_the_saved_part_shape(self):
        name = "template/database/objects/formInvented.txt"
        text = (
            '    Caption ="Invented"\r\n'
            "    ImageData = Begin\r\n"
            "        0x789abc,\r\n"
            "        0xF1\r\n"
            "    End\r\n"
        )
        raw = b"\xff\xfe" + text.encode("utf-16le")
        package = BytesIO()
        with ZipFile(package, "w") as archive:
            archive.writestr(name, raw)
        files = reader.parts(package)
        scrubbed = files[name].decode("utf-8")
        expected = text.replace("\r\n", "\n").replace("789abc", "000000").replace("F1", "00")
        self.assertEqual(scrubbed, expected)
        self.assertEqual(len(b"\xff\xfe" + scrubbed.replace("\n", "\r\n").encode("utf-16le")), len(raw))
        self.assertEqual(json.loads(files["parts.json"]), [{
            "name": name, "bytes": len(raw), "encoding": "utf-16le", "bom": True,
            "newline": "crlf", "scrubbed": ["image"],
        }])


class MacroEncodingTest(unittest.TestCase):
    def test_set_property_axl_agrees_with_legacy_argument(self):
        property_numbers = {"Enabled": "0", "Visible": "1", "Locked": "2"}
        for form, macros in reader.MACROS.items():
            for control, event, action, axl, legacy in macros:
                if action == "SetProperty":
                    with self.subTest(form=form, control=control, event=event):
                        self.assertEqual(property_numbers[axl["Property"]], legacy[1])


class Collection(list):
    def Item(self, name):
        return next(value for value in self if value.Name == name)


class Cursor:
    def __init__(self, keys):
        self.keys, self.Bookmark = keys, 0

    BOF = property(lambda self: not self.keys)
    EOF = property(lambda self: self.Bookmark >= len(self.keys))

    @property
    def Fields(self):
        class Field:
            Name, Type, Size = "Id", 3, 4
            Value = property(lambda _: self.keys[self.Bookmark])

        return Collection([Field()])

    def MoveFirst(self):
        self.Bookmark = 0

    def MoveNext(self):
        self.Bookmark += 1

    def Close(self):
        pass


class Form:
    def __init__(self, name, keys, *, repeated=False):
        self.Name, self.keys = name, keys
        self.Controls = Collection()
        self.Bookmark = 0
        self.DefaultView = 1 if repeated else 0
        self.CurrentView = 1
        self.Recordset = SimpleNamespace(Updatable=True, EOF=not keys)
        self.InsideWidth, self.InsideHeight = 600, 300
        self.geometry_only = False

    def __getattribute__(self, name):
        if name in ("Recordset", "CurrentView", "InsideWidth", "Visible", "Dirty") and self.geometry_only:
            raise AssertionError(f"Second read requested form state: {name}")
        return object.__getattribute__(self, name)

    RecordsetClone = property(lambda self: Cursor(self.keys))


class Control:
    Width, Height, Top = 120, 60, 20
    Visible, Enabled, Locked = True, True, False
    Caption, Text, Value = "Invented", "Invented", "Invented"

    def __init__(self, form, name, kind, *, child=None, no_bounds=False):
        self.form, self.Name, self.ControlType = form, name, kind
        self.Form, self.no_bounds = child, no_bounds
        self.Section = reader.DETAIL
        form.Controls.append(self)

    def __getattribute__(self, name):
        if name in ("Text", "Caption", "Value", "Visible", "ControlSource") and self.form.geometry_only:
            raise AssertionError(f"Second read requested a control value or state: {name}")
        return object.__getattribute__(self, name)

    @property
    def Left(self):
        if self.no_bounds:
            raise AttributeError("No bounds")
        return 15 + self.form.Bookmark * 45

    def SetFocus(self):
        if self.form.geometry_only and self.ControlType != reader.SUBFORM:
            raise AssertionError("Second read focused a control")


class GeometryRepeatTest(unittest.TestCase):
    def capture(self, geometry_only):
        host, child = Form("Slips", [7]), Form("SlipLines", [4, 9], repeated=True)
        positions, formats = Form("P", [1]), Form("M2", [1], repeated=True)
        Control(host, "Lines", reader.SUBFORM, child=child)
        Control(host, "UnavailableBounds", reader.LABEL, no_bounds=True)
        Control(child, "Quantity", reader.TEXT)
        Control(positions, "Example", reader.LABEL)
        Control(formats, "FormatExample", reader.TEXT)
        forms = {form.Name: form for form in (host, child, positions, formats)}
        for form in forms.values():
            form.geometry_only = geometry_only
        opens = []
        app = SimpleNamespace(
            Forms=(), Reports=(), Version="16.0", Build=1, Screen=SimpleNamespace(ActiveControl=None),
            OpenCurrentDatabase=Mock(), CloseCurrentDatabase=Mock(),
        )

        @contextmanager
        def open_form(_app, name, where="", **options):
            opens.append((name, where, options))
            forms[name].Bookmark = 0
            yield forms[name]

        plan = {
            "pages": ("Slips", "SlipLines"), "navigation": "Slips", "slots": {},
            "hosts": {"Slips": {"key": "Id", "keys": [7], "children": [("Lines", "SlipLines")]}},
        }
        focus = Mock(return_value=0)
        with patch.object(reader, "opened_form", open_form), \
                patch.object(reader.Readings, "html", return_value=([], [], "No HTML fixture")) as html:
            result = reader.read_run(
                app, Path("unused.accdb"), Path("."), plan, {"P": {}}, focus,
                regional={}, geometry_only=geometry_only,
            )
        if geometry_only:
            focus.assert_not_called()
            html.assert_not_called()
        else:
            self.assertTrue(focus.called)
            self.assertTrue(html.called)
        return result, opens

    def test_repeat_reads_the_same_edges_without_reading_text_or_state(self):
        full, full_opens = self.capture(False)
        geometry, geometry_opens = self.capture(True)
        self.assertEqual(geometry_opens, full_opens)
        self.assertEqual(reader.runtime_spread(full, geometry), {
            "edgeDifferencesTwips": {0: 20}, "maximumTwips": 0,
        })
        host, child = geometry[0]["pages"]
        self.assertIsNone(host["scenarios"][0]["items"][1]["rect"])
        self.assertEqual(
            [(item["record"], item["rect"]["left"]) for item in child["scenarios"][0]["items"]],
            [(0, 15), (1, 60)],
        )


class EmptyExpressionReaderLimitTest(unittest.TestCase):
    def test_2185_needs_both_an_expression_and_an_empty_scenario(self):
        class UnreadableControl(Control):
            @property
            def Text(self):
                error = reader.pythoncom.com_error()
                error.hresult = -2147352567
                error.excepinfo = (2185, None, None, None, 0, 0)
                raise error

        for keys, source, reason in (
            ([], "=Sum([Amount])", "sourceReaderLimit"),
            ([7], "=Sum([Amount])", "accessReadError"),
            ([], "Amount", "accessReadError"),
        ):
            with self.subTest(count=len(keys), source=source):
                form = Form("Slips", keys)
                control = UnreadableControl(form, "Example", reader.TEXT)
                control.ControlSource = source
                app = SimpleNamespace(Screen=SimpleNamespace(ActiveControl=None))
                readings = reader.Readings(app, Path("."), {}, {}, lambda: 0)
                with patch.object(readings, "html", return_value=([], [], "No HTML fixture")):
                    scenario = readings.scenario(form, "example", "Slips", "Id", 0)
                item, = scenario["items"]
                self.assertIsNone(item["text"])
                self.assertEqual((item["accessError"], item["notJudged"]), (2185, reason))


if __name__ == "__main__":
    unittest.main()
