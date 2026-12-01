package worker

import "context"

type Store interface {
	Load()
}

type Worker struct {
	store Store
}

func New(store Store) *Worker {
	return &Worker{store: store}
}

func (w *Worker) WithName(name string) *Worker {
	return w
}

func (w *Worker) Run(ctx context.Context) error {
	w.store.Load()
	return nil
}
