"""Makes `trash-ds-store` and `trash-ds-store-deep`, files in the form of the `.DS_Store` of a macOS trash
folder.

    python3 -m venv v && v/bin/pip install ds_store==1.3.4 && v/bin/python trash-ds-store.py

The records are the two that Finder writes for each item it puts in the trash. The files are not Finder's
own: such a file would hold the names of somebody's files. The first is written by the package `ds_store`,
which others use to make files that Finder reads. It cannot write a tree of more than one node, so this
script builds the second itself, and the package reads it back.
"""

import struct

from ds_store import DSStore
from ds_store.store import DSStoreEntry

ITEMS = [
    ("a.txt", "Users/me/Desktop/", "a.txt"),
    ("a 12.34.56.txt", "Users/me/Documents/일/", "a.txt"),
    ("사진", "Users/me/사진 모음/", "사진"),
    ("top.txt", "/", "top.txt"),
    ("half.txt", "Users/me/", None),
    ("up.txt", "Users/../../etc/", "up.txt"),
    ("slash.txt", "Users/me/", "a/b.txt"),
]

with DSStore.open("trash-ds-store", "w+") as store:
    store["."]["bwsp"] = {"ShowSidebar": False}
    store["moved.txt"]["Iloc"] = (10, 20)
    for item, folder, name in ITEMS:
        store[item]["ptbL"] = ("ustr", folder)
        if name is not None:
            store[item]["ptbN"] = ("ustr", name)


class Bytes(bytearray):
    """What an entry of the package writes itself to."""

    def write(self, form, *values):
        self.extend(struct.pack(form, *values) if values else form)


def entry(item, code, text):
    out = Bytes()
    DSStoreEntry(item, code, "ustr", text).write(out)
    return bytes(out)


def deep(path, count, per_node):
    records = []
    for n in range(count):
        item = f"번호 {n:04}"
        records += [entry(item, b"ptbL", "Volumes/"), entry(item, b"ptbN", item)]
    total = len(records)
    pages = []  # Nodes, each up to a page of 4 KiB.

    def node(children, own):
        body = struct.pack(">II", children[-1] if children else 0, len(own))
        for place, record in enumerate(own):
            body += (struct.pack(">I", children[place]) if children else b"") + record
        assert len(body) <= 4096
        pages.append(body.ljust(4096, b"\0"))
        return len(pages) + 1  # Blocks 0 and 1 are the list of blocks and the head of the tree.

    levels, children, own = 0, [], records
    while True:
        if len(own) <= per_node:
            top = node(children, own)
            break
        parts, between, start = [], [], 0
        while start < len(own):
            part = own[start : start + per_node]
            parts.append(node(children[start : start + len(part) + 1], part))
            start += len(part)
            if start < len(own):
                between.append(own[start])
                start += 1
                if start == len(own):  # The last node would have no record: give it none, but its child.
                    parts.append(node(children[start : start + 1], []))
        children, own, levels = parts, between, levels + 1

    # A block's place is told from byte 4 on and is a multiple of its size, whose logarithm it holds too.
    tree_at, info_at, first_page = 0x20, 0x800, 0x1000
    blocks = [info_at | 11, tree_at | 5] + [first_page + 4096 * n | 12 for n in range(len(pages))]
    info = struct.pack(">II", len(blocks), 0) + b"".join(struct.pack(">I", b) for b in blocks).ljust(1024, b"\0")
    info += struct.pack(">IB4sI", 1, 4, b"DSDB", 1) + struct.pack(">32I", *[0] * 32)
    out = bytearray(first_page + 4096 * len(pages))
    out[: 32] = struct.pack(">4sIII16s", b"Bud1", info_at, 2048, info_at, b"\0" * 16)
    out[tree_at : tree_at + 20] = struct.pack(">IIIII", top, levels, total, len(pages), 0x1000)
    out[info_at : info_at + len(info)] = info
    for n, page in enumerate(pages):
        out[first_page + 4096 * n : first_page + 4096 * (n + 1)] = page
    with open(path, "wb") as file:
        file.write(b"\0\0\0\1" + out)
    with DSStore.open(path, "r") as store:
        assert sum(1 for _ in store) == total
        assert store._levels == levels == 2, levels


deep("trash-ds-store-deep", 300, 16)
