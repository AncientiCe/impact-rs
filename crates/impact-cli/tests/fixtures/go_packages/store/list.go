package store

type List[T any] struct{}

func (l *List[T]) Append(item T) {}

func Fill() {
	items := &List[string]{}
	items.Append("a")
}
