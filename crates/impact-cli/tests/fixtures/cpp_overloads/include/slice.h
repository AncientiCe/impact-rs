#pragma once
#define SHOP_EXPORT
#define LOCKS_REQUIRED(x)

namespace shop {

class SHOP_EXPORT Slice {
 public:
  Slice() : data_(nullptr), size_(0) {}
  Slice(const char* data, int size) : data_(data), size_(measure(data, size)) {}
  explicit Slice(const char* text);

  int size() const { return size_; }
  char operator[](int at) const { return data_[at]; }

 private:
  const char* data_;
  int size_;
};

class Base {
 public:
  explicit Base(int limit) { note(limit); }
};

class Block : public Base {
 public:
  explicit Block(const Slice& contents) : Base(1) {}
  Block(const Slice& contents, int limit) : Base(limit) {}
  void Lock() LOCKS_REQUIRED(mutex_) { note(1); }
  int Peek(int at) { return Read(at); }
  int Read(int at);
  int Read(int at, int limit);
};

template <typename T>
struct Writer {
  void write(T value) {}
};

template <>
struct Writer<int> {
  void write(int value) { note(value); }
};

}  // namespace shop
