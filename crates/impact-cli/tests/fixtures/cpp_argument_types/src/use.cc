#include "types.h"

namespace shop {

void FindRow(Store& store, const Row& row) { store.Find(row); }

void FindText(Store& store) { store.Find("name"); }

void FindString(Store& store, const std::string& name) { store.Find(name); }

void FindResult(Store& store, const Key& key) { store.Find(key.Name()); }

void FindHandle(Store& store, const Handle& handle) { store.Find(handle); }

void FindUnknown(Store& store) { store.Find(Outside()); }

void SeekNumber(Store& store) { store.Seek(3); }

void SeekKey(Store& store, Key* key) { store.Seek(*key); }

void WriteFlag(Store& store) { store.Write(true); }

void WriteNumber(Store& store) { store.Write(1.5); }

void WriteString(Store& store, std::string text) { store.Write(text); }

void FeedDerived(Store& store, Derived derived) { store.Feed(derived); }

void HoldRow(Store& store, Row row) { store.Hold(&row); }

void HoldKey(Store& store) { store.Hold(new Key()); }

void AnyRow(Store& store, Row row) { store.Any(row); }

void AnyNumber(Store& store) { store.Any(1); }

void FillRows(Store& store, std::vector<Row> rows) { store.Fill(rows); }

void TieAll(Store& store, std::vector<const void*> ends) { store.Tie(ends); }

void SliceOfText() { Slice slice("text"); }

void SliceOfString(const std::string& text) { Slice slice(text); }

}  // namespace shop
