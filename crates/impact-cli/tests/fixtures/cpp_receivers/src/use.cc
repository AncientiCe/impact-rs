#include "types.h"

namespace shop {

void ByParameter(Cart* cart) { cart->Scan(); }

void ByReference(const Cart& cart) { cart.Scan(); }

void ByVariable() {
  Cart cart;
  cart.Scan();
}

void ByAuto() {
  auto* cart = new Cart();
  cart->Scan();
  auto other = Cart();
  other.Scan();
}

void ByResult() { Cart::Make()->Scan(); }

void ByChain(Cart& cart) { cart.Copy().next_->Scan(); }

void ByCast(void* any) { static_cast<Cart*>(any)->Scan(); }

void ByDereference(Cart* cart) {
  (*cart).Scan();
  (&*cart)->Scan();
}

void ByHandle(Handle<Cart> handle) {
  handle->Scan();
  (*handle).Scan();
  handle.Get()->Scan();
}

void ByShared() {
  auto cart = std::make_shared<Cart>();
  cart->Scan();
  cart.get()->Scan();
}

void ByMove(Cart cart) { std::move(cart).Scan(); }

void ByCondition(Source* source) {
  if (Cart* cart = source->Current()) cart->Scan();
}

void ByLambda() {
  auto run = [](Cart& cart) { cart.Scan(); };
}

void RowByIndex(Cart& cart) { cart.rows_[0].Scan(); }

void RowByLoop(Cart& cart) {
  for (const auto& row : cart.rows_) row.Scan();
}

void RowByIterator(Cart& cart) {
  for (auto it = cart.rows_.begin(); it != cart.rows_.end(); ++it) it->Scan();
}

void RowByPair(Cart& cart) {
  for (auto& [id, row] : cart.by_id_) row.Scan();
  cart.by_id_.find(1)->second.Scan();
}

void RowByOperator(Cart& cart) { cart[0].Scan(); }

void RowByMember(Cart& cart) { cart.rows_.front().Scan(); }

void ShelfByPointer(Cart& cart) { cart.shelf_->Scan(); }

void ShelfByList(Cart& cart) {
  cart.spare_->Scan();
  cart.plain_.Scan();
}

void ShelfByShadow(Cart& item) {
  Shelf* shelf = nullptr;
  {
    Cart* shelf = nullptr;
  }
  shelf->Scan();
}

template <typename T>
void Unknown(T item) {
  item.Scan();
}

void Outside(std::thread& item) { item.Scan(); }

void OptionsOf(Cart& cart) { cart.GetOptions().Apply(); }

void OptionsNamed(Shelf::Options options) { options.Apply(); }

void ByNearAlias() { Take().Scan(); }

void SharedAlias(Picked picked) { picked.Scan(); }

void ByAlias() {
  using Mine = Cart;
  Mine cart;
  cart.Scan();
}

void ByLocalClass() {
  struct Small : Cart {
    int size;
  } small;
  small.Scan();
  struct Smaller : Cart {};
  Smaller smaller;
  smaller.Scan();
}

Shelf* Pick(int at);

void ShelfByNamedLikeType() { Rack(1).Scan(); }

}  // namespace shop
