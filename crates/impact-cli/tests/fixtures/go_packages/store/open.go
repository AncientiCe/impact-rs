package store

func Open(name string) (*Store, error) {
	return &Store{}, nil
}

func All() []*Store {
	return nil
}

func (s *Store) Load(id string) string {
	return id
}

type Cache struct{}

func (c *Cache) Load(id string) string {
	return id
}

func (c *Cache) Close() error {
	return nil
}

func (c *Cache) Name() string {
	return "cache"
}

func Validate(id string) bool {
	return id != ""
}
