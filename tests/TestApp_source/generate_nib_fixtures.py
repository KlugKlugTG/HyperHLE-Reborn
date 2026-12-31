# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Regenerate synthetic nibs for lookup, placeholder and control tests."""

from pathlib import Path
import plistlib


def generate():
    uid = plistlib.UID
    objects = [
        "$null",
        {"$class": uid(5), "UIProxiedObjectIdentifier": uid(9)},
        {"$class": uid(5), "UIProxiedObjectIdentifier": uid(10)},
        {"$class": uid(6)},
        {"$class": uid(7), "NS.objects": [uid(1), uid(2), uid(3)]},
        {"$classname": "UIProxyObject", "$classes": ["UIProxyObject", "NSObject"]},
        {"$classname": "NibTopLevelProbe", "$classes": ["NibTopLevelProbe", "NSObject"]},
        {"$classname": "NSArray", "$classes": ["NSArray", "NSObject"]},
        {"$class": uid(7), "NS.objects": []},
        "IBFilesOwner",
        "IBFirstResponder",
    ]
    archive = {
        "$archiver": "NSKeyedArchiver",
        "$version": 100000,
        "$objects": objects,
        "$top": {
            "UINibObjectsKey": uid(4),
            "UINibTopLevelObjectsKey": uid(4),
            "UINibConnectionsKey": uid(8),
            "UINibVisibleWindowsKey": uid(8),
        },
    }
    output = Path(__file__).resolve().parent.parent / "TestApp.app" / "ProxyTopLevel.nib"
    output.write_bytes(plistlib.dumps(archive, fmt=plistlib.FMT_BINARY, sort_keys=False))


def generate_cell_controls():
    uid = plistlib.UID
    objects = [
        "$null",
        {"$class": uid(8), "UIFrame": uid(17), "UISubviews": uid(6), "UIContentView": uid(2)},
        {"$class": uid(9), "UIFrame": uid(17), "UISubviews": uid(7)},
        {"$class": uid(10), "UIFrame": uid(18), "UISwitchOn": False},
        {"$class": uid(11), "UIFrame": uid(19), "UIValue": 0.5},
        {"$class": uid(12), "UIFrame": uid(20), "UIText": uid(21), "UIFont": uid(22), "UITextColor": uid(23)},
        {"$class": uid(13), "NS.objects": [uid(2)]},
        {"$class": uid(13), "NS.objects": [uid(3), uid(4), uid(5)]},
        {"$classname": "UITableViewCell", "$classes": ["UITableViewCell", "UIView", "NSObject"]},
        {"$classname": "UITableViewCellContentView", "$classes": ["UITableViewCellContentView", "UIView", "NSObject"]},
        {"$classname": "UISwitch", "$classes": ["UISwitch", "UIControl", "UIView", "NSObject"]},
        {"$classname": "UISlider", "$classes": ["UISlider", "UIControl", "UIView", "NSObject"]},
        {"$classname": "UITextField", "$classes": ["UITextField", "UIControl", "UIView", "NSObject"]},
        {"$classname": "NSArray", "$classes": ["NSArray", "NSObject"]},
        {"$class": uid(13), "NS.objects": [uid(1), uid(2), uid(3), uid(4), uid(5)]},
        {"$class": uid(13), "NS.objects": [uid(1)]},
        {"$class": uid(13), "NS.objects": []},
        "{{0, 0}, {320, 132}}",
        "{{200, 6}, {94, 27}}",
        "{{20, 45}, {280, 31}}",
        "{{20, 90}, {280, 25}}",
        "Guest",
        {"$class": uid(24), "UIFontName": uid(26), "UIFontPointSize": 17.0},
        {"$class": uid(25), "UIWhite": 0.0, "UIAlpha": 1.0},
        {"$classname": "UIFont", "$classes": ["UIFont", "NSObject"]},
        {"$classname": "UIColor", "$classes": ["UIColor", "NSObject"]},
        "Helvetica",
    ]
    archive = {
        "$archiver": "NSKeyedArchiver",
        "$version": 100000,
        "$objects": objects,
        "$top": {
            "UINibObjectsKey": uid(14),
            "UINibTopLevelObjectsKey": uid(15),
            "UINibConnectionsKey": uid(16),
            "UINibVisibleWindowsKey": uid(16),
        },
    }
    output = Path(__file__).resolve().parent.parent / "TestApp.app" / "CellControls.nib"
    output.write_bytes(plistlib.dumps(archive, fmt=plistlib.FMT_BINARY, sort_keys=False))


def generate_launch_windows():
    uid = plistlib.UID
    objects = [
        "$null",
        {"$class": uid(3), "UIHidden": True, "UIBounds": uid(7), "UICenter": uid(8)},
        {"$class": uid(3), "UIHidden": True, "UIBounds": uid(7), "UICenter": uid(8)},
        {"$classname": "NibWindowProbe", "$classes": ["NibWindowProbe", "UIWindow", "UIView", "UIResponder", "NSObject"]},
        {"$class": uid(9), "NS.objects": [uid(1), uid(2)]},
        {"$class": uid(9), "NS.objects": [uid(1)]},
        {"$class": uid(9), "NS.objects": []},
        "{{0, 0}, {320, 480}}",
        "{160, 240}",
        {"$classname": "NSArray", "$classes": ["NSArray", "NSObject"]},
    ]
    archive = {
        "$archiver": "NSKeyedArchiver",
        "$version": 100000,
        "$objects": objects,
        "$top": {
            "UINibObjectsKey": uid(4),
            "UINibTopLevelObjectsKey": uid(4),
            "UINibConnectionsKey": uid(6),
            "UINibVisibleWindowsKey": uid(5),
        },
    }
    output = Path(__file__).resolve().parent.parent / "TestApp.app" / "LaunchWindows.nib"
    output.write_bytes(plistlib.dumps(archive, fmt=plistlib.FMT_BINARY, sort_keys=False))


def generate_archived_properties():
    objects = ["$null"]

    def add(value):
        objects.append(value)
        return plistlib.UID(len(objects) - 1)

    def make_class(*names):
        return add({"$classname": names[0], "$classes": [*names, "NSObject"]})

    array_class = make_class("NSArray")

    def array(*items):
        return add({"$class": array_class, "NS.objects": list(items)})

    frame = add("{{0, 0}, {100, 40}}")
    label = add({
        "$class": make_class("UILabel", "UIView"),
        "UIFrame": frame,
        "UIText": add("Scores:"),
        "UIAdjustsFontSizeToFit": True,
        "UIMinimumFontSize": 10.0,
        "UIMinimumScaleFactor": 0.5,
        "UIBaselineAdjustment": 1,
        "UIShadowOffset": add("{2, 3}"),
        "UIHighlighted": True,
        "UIDisabled": True,
    })
    scroll_view = add({
        "$class": make_class("UIScrollView", "UIView"),
        "UIFrame": frame,
        "UIContentSize": add("{300, 400}"),
        "UIContentInset": add("{{1, 2}, {3, 4}}"),
        "UIPagingEnabled": True,
        "UIScrollDisabled": True,
        "UIMaximumZoomScale": 4.0,
    })
    button = add({
        "$class": make_class("UIButton", "UIControl", "UIView"),
        "UIFrame": frame,
        "UIDisabled": True,
        "UISelected": True,
        "UIShowsTouchWhenHighlighted": True,
    })
    field = add({
        "$class": make_class("UITextField", "UIControl", "UIView"),
        "UIFrame": frame,
        "UIPlaceholder": add("Name"),
        "UISecureTextEntry": True,
        "UIReturnKeyType": 9,
    })
    segment_class = make_class("UISegment", "UIView")
    segments = array(*(
        add({"$class": segment_class, "UIFrame": frame, "UISegmentInfo": add(title)})
        for title in ["Easy", "Hard"]
    ))
    segmented_control = add({
        "$class": make_class("UISegmentedControl", "UIControl", "UIView"),
        "UIFrame": frame,
        "UISegments": segments,
        "UISelectedSegmentIndex": 1,
    })
    page_control = add({
        "$class": make_class("UIPageControl", "UIControl", "UIView"),
        "UIFrame": frame,
        "UINumberOfPages": 5,
        "UICurrentPage": 2,
    })
    views = array(label, scroll_view, button, field, segmented_control, page_control)
    archive = {
        "$archiver": "NSKeyedArchiver",
        "$version": 100000,
        "$objects": objects,
        "$top": {
            "UINibObjectsKey": views,
            "UINibTopLevelObjectsKey": views,
            "UINibConnectionsKey": array(),
            "UINibVisibleWindowsKey": array(),
        },
    }
    output = Path(__file__).resolve().parent.parent / "TestApp.app" / "ArchivedProperties.nib"
    output.write_bytes(plistlib.dumps(archive, fmt=plistlib.FMT_BINARY, sort_keys=False))


def generate_lookup_fixtures():
    directory = Path(__file__).resolve().parent.parent / "TestApp.app" / "TestResources.bundle"
    for name in [
        "NibSearchFullController.nib",
        "NibSearchPadView~ipad.nib",
        "NibSearchView.nib",
        "NibSearchViewController.nib",
    ]:
        # These resources are only searched by name; they are never loaded.
        (directory / name).write_bytes(b"Fixture for nibName selection only; not an archive.\n")


if __name__ == "__main__":
    generate()
    generate_cell_controls()
    generate_lookup_fixtures()
    generate_launch_windows()
    generate_archived_properties()
