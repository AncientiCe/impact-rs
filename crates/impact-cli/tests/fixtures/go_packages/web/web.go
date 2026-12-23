package web

import (
	"context"
	"os"

	shop "example.com/shop/v2"
	"example.com/shop/v2/store"
)

type Server struct {
	stores *store.Store
	check  func(string) bool
}

func Standard(ctx context.Context) context.Context {
	context.Background()
	return context.WithValue(ctx, "k", "v")
}

func Root() shop.Context {
	return shop.Background().WithValue("k")
}

func Opened() string {
	s, err := store.Open("main")
	if err != nil {
		return err.Error()
	}
	return s.Load("1")
}

func Closed() {
	s, _ := store.Open("main")
	s.Close()
	file, _ := os.Open("x")
	file.Close()
}

func File() {
	file, _ := os.Open("x")
	defer file.Close()
}

func Each() {
	for _, s := range store.All() {
		s.Load("1")
	}
}

func Checked() *Server {
	return &Server{check: store.Validate}
}

func Literal() string {
	c := &store.Cache{}
	return c.Load("1")
}

func Shadowed() string {
	s := &store.Cache{}
	if s != nil {
		s := store.All()[0]
		s.Log.Named("x").Print("y")
	}
	return s.Load("1")
}
