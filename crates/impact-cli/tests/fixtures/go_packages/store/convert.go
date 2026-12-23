package store

type Converter[In, Out any] struct{}

func (c *Converter[In, Out]) Run(in In) {}

func Convert[In, Out any](in In) *Converter[In, Out] {
	return &Converter[In, Out]{}
}

func One[In any](in In) *Converter[In, In] {
	return Convert[In, In](in)
}
