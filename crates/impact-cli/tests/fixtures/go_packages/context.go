package shop

type Context struct{}

func (c Context) WithValue(key string) Context {
	return c
}

func Background() Context {
	return Context{}
}
