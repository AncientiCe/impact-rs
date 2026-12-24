#include "printer.h"

struct List {};

template <>
struct Printer<List> {
  Printer() {}
  int print(List value) { return 2; }
};
