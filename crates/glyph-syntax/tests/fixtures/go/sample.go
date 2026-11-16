// Package shapes measures things.
package shapes

import "fmt"

const Limit = 10

var count int = 0

type Point struct {
	X int
	Y int
}

type Shape interface {
	Area() float64
}

func (p *Point) Move(dx int, dy int) {
	p.X += dx
	total := dx + dy
	fmt.Println("moved", total, 1.5)
}

func New(x int) *Point {
	f := func(a int) int { return a * 2 }
	return &Point{X: f(x), Y: 0}
}
