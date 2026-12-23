#include "slice.h"

namespace shop {

Slice::Slice(const char* text) : Slice(text, 0) {}

int Block::Read(int at) { return Read(at, 10); }

int Block::Read(int at, int limit) { return at + limit; }

void note(int value) {}

int measure(const char* data, int size) { return size; }

int measure(const char* data) { return 0; }

static void DropBlock(void* block) {}

static int first = measure("first");

Block* Open(const Slice& contents) {
  return new Block(contents);
}

Block* OpenLimited(const Slice& contents) {
  Block* block = new shop::Block(contents, 3);
  Register(block, &DropBlock);
  return block;
}

void Local() {
  Slice text("abc", 3);
  std::sort(text);
}

void sort(Slice text) {}

}  // namespace shop
