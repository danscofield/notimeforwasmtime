#!/usr/bin/env python3
"""Adds dirty-page tracking to wasm2c output (for the warm reset).

usage: patch_dirty.py <input.c> <output.c>

Patches the wasm2c prelude so every write to a linear memory calls RT_MARK_DIRTY:
  - the body of DEFINE_STORE (all i32/i64/f32/f64 stores, all variants go through it)
  - memory_fill, memory_copy, memory_init
and includes rt-dirty.h. Each patch must match exactly once, otherwise the script fails: a
changed wasm2c version must not silently produce an untracked build. It also refuses modules
that use atomic stores, which this patch does not cover.
"""
import re
import sys

src, dst = sys.argv[1], sys.argv[2]
s = open(src).read()


def patch_once(s, old, new, what):
    n = s.count(old)
    if n != 1:
        sys.exit(f"patch_dirty: {what}: expected exactly 1 match, found {n}. wasm2c output changed?")
    return s.replace(old, new)


s = re.sub(r'(#include "(?:guest|provider)\.h"\n)', r'\1#include "rt-dirty.h"\n', s, count=1)
if '#include "rt-dirty.h"' not in s:
    sys.exit("patch_dirty: could not add the rt-dirty.h include")

s = patch_once(
    s,
    "                   sizeof(t1));                                        \\\n"
    "  }                                                                    \\\n"
    "  DEF_MEM_CHECKS1(name, _, t1, , void, t2)",
    "                   sizeof(t1));                                        \\\n"
    "    RT_MARK_DIRTY(mem, addr, sizeof(t1));                              \\\n"
    "  }                                                                    \\\n"
    "  DEF_MEM_CHECKS1(name, _, t1, , void, t2)",
    "DEFINE_STORE",
)
s = patch_once(
    s,
    "  memset(MEM_ADDR(mem, d, n), val, n);\n}",
    "  memset(MEM_ADDR(mem, d, n), val, n);\n  RT_MARK_DIRTY(mem, d, n);\n}",
    "memory_fill",
)
s = patch_once(
    s,
    "  memmove(MEM_ADDR(dest, dest_addr, n), MEM_ADDR(src, src_addr, n), n);\n}",
    "  memmove(MEM_ADDR(dest, dest_addr, n), MEM_ADDR(src, src_addr, n), n);\n  RT_MARK_DIRTY(dest, dest_addr, n);\n}",
    "memory_copy",
)
s = patch_once(
    s,
    "  LOAD_DATA((*dest), dest_addr, src + src_addr, n);\n}",
    "  LOAD_DATA((*dest), dest_addr, src + src_addr, n);\n  RT_MARK_DIRTY(dest, dest_addr, n);\n}",
    "memory_init",
)

# Atomic stores are not covered. They only exist with the threads proposal, which admission rejects.
if re.search(r"\b[if](?:32|64)_atomic_(?:store|rmw)\w*\s*\(", s.split("typedef enum { RefFunc")[-1]):
    sys.exit("patch_dirty: module uses atomic stores, which are not tracked")

open(dst, "w").write(s)
print(f"patched {src} -> {dst}")
