#include "types.h"

namespace shop {

Slice::Slice(const char* text) {}
Slice::Slice(const std::string& text) {}

void Store::Find(const Row& row) {}
void Store::Find(const Slice& name) {}

void Store::Seek(int id) {}
void Store::Seek(const Key& key) {}

void Store::Write(bool value) {}
void Store::Write(double value) {}
void Store::Write(const std::string& value) {}

void Store::Feed(const Base& base) {}
void Store::Feed(const Row& row) {}

void Store::Hold(Row* row) {}
void Store::Hold(Key* key) {}

template <typename T>
void Store::Any(const T& value) {}
void Store::Any(const Row& row) {}

void Store::Tie(const std::vector<const void*>& ends) {}
void Store::Tie(const std::string& ends) {}

void Store::Fill(const std::vector<Row>& rows) {}
void Store::Fill(const std::vector<Key>& keys) {}

}  // namespace shop
