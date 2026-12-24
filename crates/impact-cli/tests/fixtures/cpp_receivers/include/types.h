#pragma once
#include <map>
#include <memory>
#include <vector>

namespace shop {

class Row {
 public:
  void Scan();
};

class Shelf {
 public:
  virtual void Scan();
  struct Options {
    void Apply() {}
  };
};

class DeepShelf : public Shelf {
 public:
  void Scan() override;
};

class Cart {
 public:
  typedef std::vector<Row> Rows;
  using Next = Cart*;
  struct Options {
    void Apply() {}
  };

  static Cart* Make();
  void Scan();
  Cart& Copy();
  Options GetOptions() { return Options(); }
  Row operator[](int at) { return rows_[at]; }

  Rows rows_;
  std::map<int, Row> by_id_;
  std::unique_ptr<Shelf> shelf_;
  Next next_;
  Shelf *spare_, plain_;
};

template <typename T>
class Handle {
 public:
  T* operator->() { return value_; }
  T& operator*() { return *value_; }
  T* Get() { return value_; }

 private:
  T* value_;
};

namespace racks {
class Rack {
 public:
  explicit Rack(int size) {}
};
}  // namespace racks

Shelf Rack(int at);

using Picked = Cart;
Picked Take();

class Source {
 public:
  virtual Cart* Current() = 0;
};

}  // namespace shop
