package service

type Closer interface {
	Close() error
}

type Loader interface {
	Load(id string) string
}

type Service interface {
	Closer
	Loader
	Name() string
}

type Broken struct{}

func (b Broken) Close() error {
	return nil
}

func (b Broken) Name() string {
	return ""
}

func Shutdown(s Service) string {
	s.Close()
	return s.Name()
}
