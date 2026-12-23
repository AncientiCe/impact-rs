#ifndef SHOP_GUARDED_H_
#define SHOP_GUARDED_H_

extern "C" {
inline int plain(int value) { return value; }
}

inline int guarded(int value) { return plain(value); }

#endif  // SHOP_GUARDED_H_
