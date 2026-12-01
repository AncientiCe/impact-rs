package main

import (
	"context"
	"io"

	"example.com/app/worker"
)

func main() {
	ctx := context.Background()
	done := make(chan struct{})
	w := worker.New(nil)
	go func() {
		defer close(done)
		w.Run(ctx)
	}()
	<-done
}

func serve(ctx context.Context) {
	w := worker.New(nil).WithName("serve")
	w.Run(ctx)
}

func report(w io.Writer) {
	_, _ = w.Write([]byte("done"))
}

type Job struct{}

func (j Job) Run(ctx context.Context) error {
	return nil
}

func runJob(ctx context.Context) {
	var j Job
	j.Run(ctx)
}
