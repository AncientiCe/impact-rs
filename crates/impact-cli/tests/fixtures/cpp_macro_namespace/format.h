#include "config.h"

SHOP_BEGIN_NAMESPACE

template <typename T>
struct formatter {
  int format(const T& value) { return 1; }
};

template <typename T>
int format(const T& value) { return 2; }

int printf(const char* text) { return 3; }

SHOP_END_NAMESPACE
