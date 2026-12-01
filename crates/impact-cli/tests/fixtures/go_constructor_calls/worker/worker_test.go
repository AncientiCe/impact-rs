package worker

import (
	"context"
	"testing"
)

func TestRun(t *testing.T) {
	if err := New(nil).Run(context.Background()); err != nil {
		t.Fatal(err)
	}
}
