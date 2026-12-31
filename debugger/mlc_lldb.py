"""LLDB display for MLC units and tagged unions."""


import lldb


def is_mlc_union(value_type, _):
    fields = {field.GetName(): field.GetType() for field in value_type.get_fields_array()}
    payload = fields.get("__mlc_payload")
    return "__mlc_tag" in fields and payload is not None and bool(
        payload.GetTypeClass() & lldb.eTypeClassUnion
    )


def is_mlc_unit(value_type, _):
    if not value_type.GetTypeClass() & lldb.eTypeClassStruct:
        return False
    name = value_type.GetName() or ""
    return (
        "::" in name
        and not name.startswith(("res ", "res<"))
        and not is_mlc_union(value_type, _)
    )


def unit_summary(value, _):
    return value.GetNonSyntheticValue().GetType().GetDisplayTypeName()


def _active(value):
    raw = value.GetNonSyntheticValue()
    tag = raw.GetChildMemberWithName("__mlc_tag")
    if not tag.IsValid() or not tag.GetError().Success():
        return "<unavailable>", None
    number = tag.GetValueAsUnsigned()
    if number == 0:
        return "<no active variant>", None
    payload = raw.GetChildMemberWithName("__mlc_payload")
    prefix = f"__mlc_variant_{number}_"
    for index in range(payload.GetNumChildren()):
        child = payload.GetChildAtIndex(index)
        name = child.GetName() or ""
        if name.startswith(prefix):
            return bytes.fromhex(name[len(prefix):]).decode("utf-8"), child
    return f"<invalid tag {number}>", None


def union_summary(value, _):
    return _active(value)[0]


class UnionChildren:
    def __init__(self, value, _):
        self.value = value

    def update(self):
        _, child = _active(self.value)
        self.child = child.Clone("value") if child is not None else None
        return False

    def num_children(self):
        return int(self.child is not None)

    def get_child_index(self, name):
        return 0 if name == "value" and self.child is not None else -1

    def get_child_at_index(self, index):
        return self.child if index == 0 else None


def __lldb_init_module(debugger, _):
    debugger.HandleCommand(
        f"type summary add -e -p -w mlc --recognizer-function -F {__name__}.unit_summary "
        f"{__name__}.is_mlc_unit"
    )
    debugger.HandleCommand(
        f"type summary add -e -w mlc --recognizer-function -F {__name__}.union_summary "
        f"{__name__}.is_mlc_union"
    )
    debugger.HandleCommand(
        f"type synthetic add -w mlc --recognizer-function -l {__name__}.UnionChildren "
        f"{__name__}.is_mlc_union"
    )
    debugger.HandleCommand("type category enable mlc")

