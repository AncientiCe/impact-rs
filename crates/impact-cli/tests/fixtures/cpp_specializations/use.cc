#include "lists.h"

// Not the one for lists, though only that one writes a constructor.
int print_number() {
  Printer<int> printer;
  return printer.print(1);
}
