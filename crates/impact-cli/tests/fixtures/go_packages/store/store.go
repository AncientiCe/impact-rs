package store

type Base struct{}

func (b *Base) Close() error {
	return nil
}

func (b *Base) Name() string {
	return "store"
}

type Store struct {
	*Base
	Log Logger
}

type Logger struct{}

func (l Logger) Print(text string) {}

func (l Logger) Named(name string) Logger {
	return l
}
