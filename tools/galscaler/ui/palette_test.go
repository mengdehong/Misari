package main

import (
	"image"
	"image/color"
	"image/draw"
	"testing"

	"github.com/egoist/mygo/ui"
)

func TestBackgroundPaletteFollowsProminentColor(t *testing.T) {
	img := image.NewNRGBA(image.Rect(0, 0, 100, 100))
	draw.Draw(img, img.Bounds(), image.NewUniform(color.Gray{Y: 210}), image.Point{}, draw.Src)
	draw.Draw(img, image.Rect(0, 0, 30, 100), image.NewUniform(color.NRGBA{R: 170, G: 78, B: 180, A: 255}), image.Point{}, draw.Src)
	for y := range 100 {
		for x := 70; x < 100; x++ {
			img.SetNRGBA(x, y, color.NRGBA{G: 255})
		}
	}
	img.SetNRGBA(38, 24, color.NRGBA{G: 255, A: 255})

	colors := imagePalettes(img)
	for _, p := range []*palette{colors.day, colors.night} {
		if c := p.accent; c.R <= c.G || c.B <= c.G {
			t.Errorf("accent = %v, want purple from the prominent color", c)
		}
	}
}

func TestBackgroundPaletteUsesTwoProminentColors(t *testing.T) {
	img := image.NewNRGBA(image.Rect(0, 0, 100, 100))
	blue := image.NewUniform(color.NRGBA{R: 101, G: 184, B: 222, A: 255})
	pink := image.NewUniform(color.NRGBA{R: 240, G: 154, B: 179, A: 255})
	draw.Draw(img, img.Bounds(), blue, image.Point{}, draw.Src)
	draw.Draw(img, image.Rect(72, 0, 100, 100), pink, image.Point{}, draw.Src)

	colors := imagePalettes(img)
	for _, p := range []*palette{colors.day, colors.night} {
		for _, c := range []ui.Color{p.actionFrom, p.actionTo, p.selection} {
			if c.B <= c.G || c.G <= c.R {
				t.Errorf("dark=%t, action or selection color = %v, want blue", p.theme.Dark, c)
			}
		}
		for _, c := range []ui.Color{p.title, p.mist} {
			if c.R <= c.B || c.B <= c.G {
				t.Errorf("dark=%t, title or gradient color = %v, want pink", p.theme.Dark, c)
			}
		}
	}
}

func TestBackgroundPaletteKeepsNearbyAndSmallColorsInOneFamily(t *testing.T) {
	img := image.NewNRGBA(image.Rect(0, 0, 100, 100))
	blue := image.NewUniform(color.NRGBA{R: 101, G: 184, B: 222, A: 255})
	darkerBlue := image.NewUniform(color.NRGBA{R: 45, G: 91, B: 131, A: 255})
	pink := image.NewUniform(color.NRGBA{R: 247, G: 91, B: 156, A: 255})
	draw.Draw(img, img.Bounds(), blue, image.Point{}, draw.Src)
	draw.Draw(img, image.Rect(65, 0, 100, 100), darkerBlue, image.Point{}, draw.Src)
	draw.Draw(img, image.Rect(96, 0, 100, 100), pink, image.Point{}, draw.Src)

	p := imagePalettes(img).day
	for _, c := range []ui.Color{p.accent, p.title, p.mist} {
		if c.B <= c.G || c.G <= c.R {
			t.Errorf("palette color = %v, want blue from the prominent color family", c)
		}
	}
}

func TestBackgroundPaletteWithOnlyRareColorIsNeutral(t *testing.T) {
	art := image.NewNRGBA(image.Rect(0, 0, 32, 32))
	draw.Draw(art, art.Bounds(), image.NewUniform(color.Gray{Y: 210}), image.Point{}, draw.Src)
	art.SetNRGBA(16, 16, color.NRGBA{R: 255, A: 255})

	c := imagePalettes(art).day.accent
	if c.R != c.G || c.G != c.B {
		t.Errorf("accent = %v, want neutral gray", c)
	}
}

func TestDefaultPaletteIsPaleSkyBlueInDarkAppearance(t *testing.T) {
	var a appearance
	p := a.palette(true)
	if c := p.canvas; p.theme.Dark || c.R < 242 || c.R >= c.G || c.G >= c.B {
		t.Errorf("dark=%t, canvas=%v, want a near-white sky blue", p.theme.Dark, c)
	}
	if c := p.mist; c.G < 225 || c.R <= c.B || c.B <= c.G {
		t.Errorf("mist=%v, want pale pink", c)
	}
}

func TestPaletteTextContrast(t *testing.T) {
	luminance := func(c ui.Color) float64 {
		return .2126*linearSRGB(c.R) + .7152*linearSRGB(c.G) + .0722*linearSRGB(c.B)
	}
	check := func(primary, secondary int, p *palette) {
		for _, pair := range []struct {
			name     string
			text, bg ui.Color
		}{
			{"card", p.ink, p.panel},
			{"title subtitle", p.muted, p.title},
			{"selected tab", p.theme.AccentText, p.theme.Accent},
			{"primary gradient start", p.actionInk, p.actionFrom},
			{"primary gradient end", p.actionInk, p.actionTo},
			{"pressed primary gradient end", p.actionInk, p.actionTo.Mix(p.shadow, .18)},
		} {
			a, b := luminance(pair.text), luminance(pair.bg)
			if ratio := (max(a, b) + .05) / (min(a, b) + .05); ratio < 4.5 {
				t.Errorf("hues %d/%d, dark=%t, %s contrast = %.2f, want at least 4.5", primary, secondary, p.theme.Dark, pair.name, ratio)
			}
		}
	}
	check(220, 14, defaultPalette)
	for primary := 0; primary < 360; primary += 15 {
		for secondary := 0; secondary < 360; secondary += 15 {
			colors := makePalettes(colorSeed{float32(primary), .19}, colorSeed{float32(secondary), .19})
			check(primary, secondary, colors.day)
			check(primary, secondary, colors.night)
		}
	}
}
