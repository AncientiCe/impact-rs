package web

import (
	"os"
	"sync"
	"sync/atomic"

	"example.com/shop/v2/store"
)

var shared = sync.OnceValue(func() *store.Registry {
	return &store.Registry{}
})

var current atomic.Pointer[store.Registry]

func UseShared() {
	shared().Register()
}

func UseCurrent() {
	current.Load().Register()
}

func Unrelated() {
	os.Stdout.Register()
}
