#include "report.h"

namespace shop {

int total(const char* text, int count) { return count; }

int widen(long value) { return 0; }

static int Round(int value) { return value; }

int Guarded() {
  SHOP_TRY {
    total("a");
  } SHOP_CATCH (Failure&) {
    total("b", 2);
  } SHOP_CATCH_ALL {
    return Round(1);
  }
  return 0;
}

int target() { return 1; }

int Wrapped() {
  class Local {
   public:
    explicit Local(int target) : target_(target) {}
    int target_;
  };
  return target();
}

}  // namespace shop
