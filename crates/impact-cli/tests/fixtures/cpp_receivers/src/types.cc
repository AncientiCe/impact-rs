#include "types.h"

namespace shop {

void Row::Scan() {}

void Shelf::Scan() {}

void DeepShelf::Scan() {}

Cart* Cart::Make() { return new Cart(); }

void Cart::Scan() {}

Cart& Cart::Copy() { return *this; }

}  // namespace shop
