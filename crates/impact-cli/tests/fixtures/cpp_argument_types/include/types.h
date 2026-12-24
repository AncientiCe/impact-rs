#pragma once

#include <string>
#include <vector>

namespace shop {

class Slice {
 public:
  Slice(const char* text);
  Slice(const std::string& text);
};

struct Row {
  int id;
};

struct Key {
  Slice Name() const;
};

class Handle {
 public:
  operator Row() const;
};

class Base {};

class Derived : public Base {};

class Store {
 public:
  void Find(const Row& row);
  void Find(const Slice& name);

  void Seek(int id);
  void Seek(const Key& key);

  void Write(bool value);
  void Write(double value);
  void Write(const std::string& value);

  void Feed(const Base& base);
  void Feed(const Row& row);

  void Hold(Row* row);
  void Hold(Key* key);

  template <typename T>
  void Any(const T& value);
  void Any(const Row& row);

  void Tie(const std::vector<const void*>& ends);
  void Tie(const std::string& ends);

  void Fill(const std::vector<Row>& rows);
  void Fill(const std::vector<Key>& keys);
};

}  // namespace shop
