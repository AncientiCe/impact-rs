package web

func (s *Server) Handle() string {
	return s.stores.Load("1")
}

func (s *Server) Routes() map[string]func() string {
	return map[string]func() string{"/": s.Handle}
}

func render() string {
	return ""
}

var pages = []func() string{render}
