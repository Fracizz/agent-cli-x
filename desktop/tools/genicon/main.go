// genicon 生成应用、托盘和页面图标：两个箭头相对组成 X，表示两台机器互相连通。
//
//	go run ./tools/genicon
package main

import (
	"image"
	"image/color"
	"image/png"
	"log"
	"math"
	"os"
)

type pt struct{ x, y float64 }

const (
	half   = 46.0 // 线宽的一半，画布按 1024 设计
	corner = 232.0
)

var (
	left  = []pt{{292, 300}, {450, 512}, {292, 724}}
	right = []pt{{732, 300}, {574, 512}, {732, 724}}
)

// segment 返回点到线段的距离。
func segment(p, a, b pt) float64 {
	dx, dy := b.x-a.x, b.y-a.y
	t := math.Max(0, math.Min(1, ((p.x-a.x)*dx+(p.y-a.y)*dy)/(dx*dx+dy*dy)))
	return math.Hypot(p.x-a.x-t*dx, p.y-a.y-t*dy)
}

func chevron(p pt, c []pt) float64 {
	return math.Min(segment(p, c[0], c[1]), segment(p, c[1], c[2])) - half
}

func tile(p pt) float64 {
	const inset = 40
	q := pt{math.Abs(p.x-512) - (512 - inset - corner), math.Abs(p.y-512) - (512 - inset - corner)}
	return math.Hypot(math.Max(q.x, 0), math.Max(q.y, 0)) + math.Min(math.Max(q.x, q.y), 0) - corner
}

func render(size int) image.Image {
	img := image.NewNRGBA(image.Rect(0, 0, size, size))
	scale := 1024 / float64(size)
	cover := func(d float64) float64 { return math.Max(0, math.Min(1, 0.5-d/scale)) }
	mix := func(a, b [3]float64, t float64) [3]float64 {
		return [3]float64{a[0] + (b[0]-a[0])*t, a[1] + (b[1]-a[1])*t, a[2] + (b[2]-a[2])*t}
	}
	for y := range size {
		for x := range size {
			p := pt{(float64(x) + .5) * scale, (float64(y) + .5) * scale}
			c := mix([3]float64{255, 255, 255}, [3]float64{222, 243, 232}, p.y/1024)
			// 浅色底块描一圈细边，放在白色背景上也看得清轮廓
			c = mix(c, [3]float64{176, 212, 194}, cover(-tile(p)-math.Max(14, scale)))
			c = mix(c, [3]float64{47, 66, 57}, cover(chevron(p, left)))
			c = mix(c, [3]float64{22, 178, 112}, cover(chevron(p, right)))
			img.SetNRGBA(x, y, color.NRGBA{uint8(c[0]), uint8(c[1]), uint8(c[2]), uint8(255 * cover(tile(p)))})
		}
	}
	return img
}

func main() {
	for path, size := range map[string]int{"resources/icon.png": 1024, "resources/tray.png": 64, "frontend/logo.png": 128} {
		f, err := os.Create(path)
		if err != nil {
			log.Fatal(err)
		}
		if err := png.Encode(f, render(size)); err != nil {
			log.Fatal(err)
		}
		if err := f.Close(); err != nil {
			log.Fatal(err)
		}
	}
}
