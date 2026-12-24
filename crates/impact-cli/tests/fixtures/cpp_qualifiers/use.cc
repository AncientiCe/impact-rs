#include "buffer.h"

void reads(const Buffer& buffer) { buffer.front(); }

void changes(Buffer& buffer) { buffer.front(); }

void points(const Buffer* buffer) { buffer->front(); }

void owns() {
  Buffer buffer;
  buffer.front();
}

void loops(const std::vector<Buffer>& all) {
  for (const auto& buffer : all) buffer.front();
}

// Nothing says whether it can be changed.
void unknown(std::shared_ptr<Buffer> buffer) { buffer->front(); }

void keeps(Buffer buffer) { buffer.take(); }

void moves(Buffer buffer) { std::move(buffer).take(); }

// The template takes a number as it is, and neither of the others does.
void number(Buffer buffer) { buffer.write(1); }

void flag(Buffer buffer) { buffer.write(true); }
