package web

import "example.com/shop/v2/store"

func Explicit() {
	store.Convert[string, int]("a").Run("b")
	store.One[string]("a").Run("b")
}

func Passed() any {
	return store.One[string]
}
