#include <memory>
#include <utility>

struct Row {
  int scan();
};

class Buffer {
 public:
  Row& front() { return row_; }
  const Row& front() const { return row_; }

  Row take() const& { return row_; }
  Row take() && { return std::move(row_); }

  template <typename T>
  void write(T const& value) {}
  void write(bool value) {}
  void write(double value) {}

  int peek() const { return front().scan(); }
  int poke() { return front().scan(); }

 private:
  Row row_;
};
