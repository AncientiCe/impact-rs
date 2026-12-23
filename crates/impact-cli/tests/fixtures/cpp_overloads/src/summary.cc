#include "report.h"

namespace shop {

static int Round(int value) { return value + 1; }

int Summary() { return Round(2) + total("c"); }

int Broken() { return total(); }

}  // namespace shop
