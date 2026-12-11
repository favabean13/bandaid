#!/usr/bin/env python3
"""Writes crates/larp-d3d/src/types.rs: the D3D12, DXGI and D3D data types (structs, unions,
flag and enum newtypes, constants) that crates/larp-gpu names, and every type they name in
turn, copied from the `windows` crate's generated bindings and made platform-independent
(`windows_core` paths go to `windows_result` and the crate's own `GUID`, `PCSTR` and `PCWSTR`).

COM interfaces, functions, and the structs that hold COM pointers are left out: larp-d3d
defines those itself (`HAND_WRITTEN`).

Usage: scripts/gen_d3d_types.py [path to windows-0.62.x/src/Windows/Win32]
"""

import glob
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WIN32 = (
    sys.argv[1]
    if len(sys.argv) > 1
    else glob.glob(
        os.path.expanduser("~/.cargo/registry/src/*/windows-0.62.*/src/Windows/Win32")
    )[0]
)
SOURCES = [
    "Graphics/Direct3D12/mod.rs",
    "Graphics/Dxgi/mod.rs",
    "Graphics/Dxgi/Common/mod.rs",
    "Graphics/Direct3D/mod.rs",
]
# Structs that hold COM pointers, and the unions and groups around them: larp-d3d's own.
HAND_WRITTEN = {
    "D3D12_RESOURCE_BARRIER",
    "D3D12_RESOURCE_BARRIER_0",
    "D3D12_RESOURCE_TRANSITION_BARRIER",
    "D3D12_RESOURCE_ALIASING_BARRIER",
    "D3D12_RESOURCE_UAV_BARRIER",
    "D3D12_TEXTURE_COPY_LOCATION",
    "D3D12_TEXTURE_COPY_LOCATION_0",
    "D3D12_BARRIER_GROUP",
    "D3D12_BARRIER_GROUP_0",
    "D3D12_TEXTURE_BARRIER",
    "D3D12_BUFFER_BARRIER",
    "D3D12_GRAPHICS_PIPELINE_STATE_DESC",
    "D3D12_COMPUTE_PIPELINE_STATE_DESC",
    "D3D12_GLOBAL_ROOT_SIGNATURE",
    "D3D12_LOCAL_ROOT_SIGNATURE",
    "D3D12_EXISTING_COLLECTION_DESC",
    "D3D12_STATE_OBJECT_CONFIG",
    "DXGI_FRAME_STATISTICS_MEDIA",
    "D3D12_AUTO_BREADCRUMB_NODE",
    "D3D12_AUTO_BREADCRUMB_NODE1",
}
# Foundation types the bindings name, defined in the crate itself.
OWN = {"BOOL", "HANDLE", "HWND", "LUID", "RECT", "POINT", "HMONITOR", "GUID", "PCSTR", "PCWSTR", "HRESULT"}


def items(text):
    """The file's top-level items: (attributes and body text)."""
    out = []
    lines = text.split("\n")
    pending = []
    current = []
    depth = 0
    for line in lines:
        if depth == 0 and not current:
            if line.startswith("#[") or line.startswith("#!["):
                pending.append(line)
                continue
            if not line.strip():
                continue
            current = pending + [line]
            pending = []
        else:
            current.append(line)
        depth += line.count("{") - line.count("}")
        depth += line.count("(") - line.count(")") if line.startswith("windows_core::imp::") else 0
        if depth <= 0 and (line.rstrip().endswith("}") or line.rstrip().endswith(";")):
            out.append("\n".join(current))
            current = []
            depth = 0
    return out


NAME = re.compile(
    r"^(?:#\[.*\]\n)*\s*(?:pub (?:struct|union|type|const|trait) (\w+)|impl(?:<[^>]*>)? (?:[\w:]+(?:<[^>]*>)? for )?(\w+))",
    re.M,
)


def classify(item):
    body = "\n".join(l for l in item.split("\n") if not l.startswith("#"))
    m = re.match(r"\s*pub (struct|union|type|const) (\w+)", body)
    if m:
        return m.group(1), m.group(2)
    m = re.match(r"\s*impl(?:<[^>]*>)? (?:([\w:]+)(?:<[^>]*>)? for )?(\w+)", body)
    if m:
        return "impl:" + (m.group(1) or ""), m.group(2)
    return None, None


def main():
    defs = {}  # name -> [items]
    impls = {}  # name -> [impl items]
    for rel in SOURCES:
        text = open(os.path.join(WIN32, rel)).read()
        for it in items(text):
            kind, name = classify(it)
            if not name:
                continue
            if kind.startswith("impl"):
                trait = kind[5:]
                if "TypeKind" in trait or "Interface" in trait or "Deref" in trait or "Param" in trait:
                    continue
                impls.setdefault(name, []).append(it)
            elif kind in ("struct", "union", "type", "const"):
                if re.search(r"windows_core::imp::define_interface|_Vtbl\b", it) or name.endswith("_Vtbl"):
                    continue
                defs.setdefault(name, []).append(it)
    used = set()
    called = set()
    for f in glob.glob(os.path.join(ROOT, "crates/larp-gpu/src/**/*.rs"), recursive=True):
        text = open(f).read()
        used |= set(re.findall(r"\b((?:D3D12|DXGI|D3D)_\w+)\b", text))
        called |= set(re.findall(r"\.([A-Z]\w+)\(", text))
    # What this crate's own code names (but these types themselves).
    for f in glob.glob(os.path.join(ROOT, "crates/larp-d3d/src/*.rs")):
        if not f.endswith("types.rs"):
            used |= set(re.findall(r"\b((?:D3D12|DXGI|D3D)_\w+)\b", open(f).read()))
    # And the types in the signatures of the methods larp-gpu calls (what they return, above
    # all: a value larp-gpu reads the fields of without naming its type).
    for rel in SOURCES:
        text = open(os.path.join(WIN32, rel)).read()
        for m in re.finditer(r"    pub unsafe fn (\w+)(?:<[^>]*>)?\((.*?)\{\n", text, re.S):
            if m.group(1) in called:
                used |= set(re.findall(r"\b((?:D3D12|DXGI|D3D)_\w+)\b", m.group(2)))
    # Constants name their type; types name the types of their fields.
    want = set()
    todo = [n for n in used if n in defs and n not in HAND_WRITTEN]
    # Everything a hand-written struct names comes too.
    hand_fields = {
        "D3D12_RESOURCE_BARRIER_TYPE", "D3D12_RESOURCE_BARRIER_FLAGS", "D3D12_RESOURCE_STATES",
        "D3D12_TEXTURE_COPY_TYPE", "D3D12_PLACED_SUBRESOURCE_FOOTPRINT", "D3D12_BARRIER_TYPE",
        "D3D12_GLOBAL_BARRIER", "D3D12_BARRIER_SYNC", "D3D12_BARRIER_ACCESS", "D3D12_BARRIER_LAYOUT",
        "D3D12_BARRIER_SUBRESOURCE_RANGE", "D3D12_TEXTURE_BARRIER_FLAGS", "D3D12_SHADER_BYTECODE",
        "D3D12_STREAM_OUTPUT_DESC", "D3D12_BLEND_DESC", "D3D12_RASTERIZER_DESC",
        "D3D12_DEPTH_STENCIL_DESC", "D3D12_INPUT_LAYOUT_DESC", "D3D12_INDEX_BUFFER_STRIP_CUT_VALUE",
        "D3D12_PRIMITIVE_TOPOLOGY_TYPE", "DXGI_FORMAT", "DXGI_SAMPLE_DESC", "D3D12_CACHED_PIPELINE_STATE",
        "D3D12_PIPELINE_STATE_FLAGS", "DXGI_FRAME_PRESENTATION_MODE",
    }
    todo += [n for n in hand_fields if n in defs]
    while todo:
        n = todo.pop()
        if n in want or n in HAND_WRITTEN or n in OWN:
            continue
        want.add(n)
        for it in defs[n]:
            body = re.sub(r"^#.*$", "", it, flags=re.M)
            # a constant: only its type (its value names the type again)
            if re.match(r"\s*pub const", body):
                m = re.match(r"\s*pub const \w+: ([\w:]+)", body)
                refs = [m.group(1).split("::")[-1]] if m else []
            else:
                refs = re.findall(r"\b([A-Z][A-Z0-9_]*[A-Z0-9])\b", body)
            for r in refs:
                if r in defs and r not in want and r not in HAND_WRITTEN and r not in OWN:
                    todo.append(r)
    # Constants of every wanted newtype come with it, so that the values have their names.
    for n, its in defs.items():
        for it in its:
            m = re.match(r"(?:#.*\n)*\s*pub const \w+: (\w+) = ", it)
            if m and m.group(1) in want and n not in want:
                want.add(n)
    out = [
        "//! D3D12, DXGI and D3D data types, generated by `scripts/gen_d3d_types.py` from the",
        "//! `windows` crate's bindings (MIT or Apache-2.0, Microsoft): the ones `larp-gpu` names and",
        "//! those they name. Do not edit; run the script again.",
        "",
        "#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code, clippy::all)]",
        "",
        "use crate::own::*;",
        "use crate::com::IUnknown;",
        "use crate::hand::*;",
        "",
    ]

    def fix(text):
        text = re.sub(r"^#\[cfg\(feature = [^\]]*\]\n", "", text, flags=re.M)
        text = re.sub(r"^#\[cfg\(all\([^\]]*\]\n", "", text, flags=re.M)
        text = text.replace("windows_core::BOOL", "BOOL").replace("windows_core::IUnknown", "IUnknown")
        text = text.replace("windows_core::PCSTR", "PCSTR").replace("windows_core::PCWSTR", "PCWSTR")
        text = text.replace("windows_core::PSTR", "*mut u8").replace("windows_core::PWSTR", "*mut u16")
        text = text.replace("windows_core::GUID", "GUID").replace("windows_core::HRESULT", "HRESULT")
        text = re.sub(r"\b(?:super::)+(?:Foundation|Dxgi::Common|Dxgi|Direct3D12|Direct3D|Gdi)::", "", text)
        text = re.sub(r"\bsuper::(?:super::)*Common::", "", text)
        text = re.sub(r"\bsuper::(?:super::)*Graphics::Gdi::", "", text)
        text = re.sub(r"\bsuper::(?:super::)*Foundation::", "", text)
        text = re.sub(r"\bsuper::", "", text)
        text = re.sub(r"\bCommon::", "", text)
        return text

    for n in sorted(want):
        for it in defs[n]:
            if re.search(r"ManuallyDrop<Option<I|Option<I[A-Z]", it):
                raise SystemExit(f"{n} holds a COM pointer: add it to HAND_WRITTEN")
            out.append(fix(it))
        for it in impls.get(n, []):
            out.append(fix(it))
    path = os.path.join(ROOT, "crates/larp-d3d/src/types.rs")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    open(path, "w").write("\n".join(out) + "\n")
    print(f"{len(want)} items to {os.path.relpath(path, ROOT)}")


if __name__ == "__main__":
    main()
