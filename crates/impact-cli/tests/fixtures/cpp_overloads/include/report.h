#pragma once
#define SHOP_TRY try
#define SHOP_CATCH(type) catch (type)
#define SHOP_CATCH_ALL catch (...)

namespace shop {

// The count has a default value here, and not where it is defined.
int total(const char* text, int count = 1);

int widen(long value);

int widen(short value, int by) { return widen(value * by); }

}  // namespace shop
