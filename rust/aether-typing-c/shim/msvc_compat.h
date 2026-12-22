// Force-included (cl /FI, gcc -include) ahead of every file of the vendored core, which stays as upstream wrote it.
//
// MSVC has no __attribute__. The core uses it once, `__attribute__((weak))` on keyboard.c's kb_trace, which makes the
// empty trace one a debug build may replace. Erasing it leaves that empty kb_trace as an ordinary definition: the
// trace receives typed words, and here nothing can replace it (a second definition is a link error), so they go
// nowhere. gcc and clang (clang-cl too) keep the attribute.
#pragma once

#if defined(_MSC_VER) && !defined(__clang__)
#    define __attribute__(x)
#endif
