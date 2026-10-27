"""Dumps the AT-SPI tree of every application on the (isolated) accessibility bus."""
import sys

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi  # noqa: E402

MAX_DEPTH = int(sys.argv[1]) if len(sys.argv) > 1 else 8
MAX_CHILDREN = int(sys.argv[2]) if len(sys.argv) > 2 else 40


def states(acc):
    try:
        ss = acc.get_state_set()
        names = []
        for s in (Atspi.StateType.FOCUSABLE, Atspi.StateType.FOCUSED, Atspi.StateType.SHOWING,
                  Atspi.StateType.VISIBLE, Atspi.StateType.SELECTABLE, Atspi.StateType.ENABLED):
            if ss.contains(s):
                names.append(s.value_nick)
        return ",".join(names)
    except Exception as e:  # noqa: BLE001
        return f"?{e}"


def actions(acc):
    try:
        act = acc.get_action_iface()
        if act is None:
            return ""
        return ",".join(act.get_action_name(i) for i in range(act.get_n_actions()))
    except Exception:  # noqa: BLE001
        return ""


def walk(acc, depth, counts):
    try:
        role = acc.get_role_name()
        name = acc.get_name()
        desc = acc.get_description()
        n = acc.get_child_count()
    except Exception as e:  # noqa: BLE001
        print("  " * depth + f"<error {e}>")
        return
    counts[role] = counts.get(role, 0) + 1
    extra = []
    if desc:
        extra.append(f"desc={desc!r}")
    a = actions(acc)
    if a:
        extra.append(f"actions={a}")
    print("  " * depth + f"[{role}] {name!r} children={n} states={states(acc)} {' '.join(extra)}")
    if depth >= MAX_DEPTH:
        return
    for i in range(min(n, MAX_CHILDREN)):
        child = acc.get_child_at_index(i)
        if child is not None:
            walk(child, depth + 1, counts)
    if n > MAX_CHILDREN:
        print("  " * (depth + 1) + f"... {n - MAX_CHILDREN} more")


desktop = Atspi.get_desktop(0)
print(f"desktop apps={desktop.get_child_count()}")
counts = {}
for i in range(desktop.get_child_count()):
    app = desktop.get_child_at_index(i)
    if app is not None:
        walk(app, 0, counts)
print("role counts:", dict(sorted(counts.items())))
