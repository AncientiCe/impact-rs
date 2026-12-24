package shop

type User struct {
	Email, Name string
}

type Shop struct {
	Owner User
}

type Firm struct{ Email string }

func typed(u User) string { return u.Email }

func other(u User) string { return u.Name }

func nested(s Shop) string { return s.Owner.Email }

func firm(f Firm) string { return f.Email }

func made() User { return User{Email: "a", Name: "b"} }

func given() string { return made().Email }

func written(u *User) { u.Email = "c" }
