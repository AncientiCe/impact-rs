#include "slice.h"

namespace shop {

class BlockTest : public testing::Test {
 public:
  void Fill(int n) {}
};

TEST_F(BlockTest, Empty) {
  Fill(1);
}

TEST_F(BlockTest, Limited) {
  Fill(2);
  OpenLimited(Slice());
}

}  // namespace shop

TEST_CASE("opens a block", "[block]") {
  SECTION("once") {
    shop::Open(shop::Slice("a", 1));
  }
}

TEST_CASE("measures: a::b") {
  shop::measure("a");
}

TEMPLATE_TEST_CASE("typed", "[block]", int, float) {
  shop::note(1);
}
