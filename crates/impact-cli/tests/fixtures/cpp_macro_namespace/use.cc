#include <cstdio>

#include "format.h"

// `shop` is a namespace, though only a macro says so. A member can't be meant.
int free_function() { return shop::format(1); }

int by_namespace() { return shop::printf("one"); }

// C's own.
int by_library() { return printf("two"); }
