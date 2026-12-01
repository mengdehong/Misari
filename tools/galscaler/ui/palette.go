package main

import (
	"image"
	"image/color"
	"math"

	"github.com/egoist/mygo/ui"
)

type palette struct {
	theme                                  *ui.Theme
	canvas, panel, raised, line            ui.Color
	heading, ink, muted, accent, selection ui.Color
	sky, mist, title                       ui.Color
	actionFrom, actionTo, actionInk        ui.Color
	shadow, live, gold, failure            ui.Color
}

type palettes struct{ day, night *palette }

func (p palettes) forMode(dark bool) *palette {
	if dark {
		return p.night
	}
	return p.day
}

var defaultPalette = newPalette(false, palette{
	canvas: ui.Hex("#f4fbff"), panel: ui.Hex("#fbfdff"),
	raised: ui.Hex("#eff8fd"), line: ui.Hex("#d9eaf3"),
	heading: ui.Hex("#203e50"), ink: ui.Hex("#274555"), muted: ui.Hex("#4d6472"),
	accent: ui.Hex("#276481"), selection: ui.Hex("#377d9b"),
	sky: ui.Hex("#d0efff"), mist: ui.Hex("#ffebf0"), title: ui.Hex("#e0f4ff"),
	actionFrom: ui.Hex("#c9f0ff"), actionTo: ui.Hex("#ade0fa"), actionInk: ui.Hex("#163949"),
	shadow: ui.Hex("#163a51"),
})

// GalScaler builds a single window on the UI thread.
var framePalette *palette

func skin(c *ui.Context) *palette {
	if framePalette != nil && c.Theme() == framePalette.theme {
		return framePalette
	}
	return defaultPalette
}

type colorSeed struct{ hue, chroma float32 }

func (s colorSeed) tone(lightness, strength float32) ui.Color {
	return ui.Oklch(lightness, s.chroma*strength, s.hue)
}

func makePalettes(primary, secondary colorSeed) palettes {
	tone, secondaryTone := primary.tone, secondary.tone
	from, to, onAction := tone(.86, .70), tone(.81, .68), tone(.23, .35)
	return palettes{
		day: newPalette(false, palette{
			canvas: tone(.985, .10), panel: tone(.978, .13),
			raised: tone(.943, .28), line: tone(.885, .32),
			heading: tone(.28, .45), ink: tone(.30, .34), muted: tone(.46, .37),
			accent: tone(.44, .85), selection: tone(.50, .88),
			sky: tone(.90, .53), mist: secondaryTone(.92, .62), title: secondaryTone(.915, .65),
			actionFrom: from, actionTo: to, actionInk: onAction,
			shadow: tone(.18, .25),
		}),
		night: newPalette(true, palette{
			canvas: tone(.215, .23), panel: tone(.26, .26),
			raised: tone(.316, .32), line: tone(.387, .37),
			heading: tone(.965, .13), ink: tone(.937, .16), muted: tone(.788, .27),
			accent: tone(.854, .70), selection: tone(.80, .82),
			sky: tone(.405, .51), mist: secondaryTone(.365, .60), title: secondaryTone(.365, .60),
			actionFrom: from, actionTo: to, actionInk: onAction,
			shadow: tone(.13, .20),
		}),
	}
}

func newPalette(dark bool, p palette) *palette {
	t := ui.LightTheme()
	p.live, p.gold, p.failure = ui.Hex("#356b58"), ui.Hex("#8b591b"), ui.Hex("#a44554")
	if dark {
		t = ui.DarkTheme()
		p.live, p.gold, p.failure = ui.Hex("#9ecdb8"), ui.Hex("#efbf83"), ui.Hex("#ffadb7")
	}
	t = t.WithAccent(p.accent)
	t.AccentText = p.panel
	if dark {
		t.AccentText = p.actionInk
	}
	t.Background = p.canvas
	t.Surface = p.raised
	t.SurfaceHover = p.raised.Mix(p.selection, .12)
	t.SurfacePressed = p.raised.Mix(p.selection, .23)
	t.Border = p.line
	t.Text = p.ink
	t.TextMuted = p.muted
	t.InactiveAccent = p.accent
	t.Selection = p.selection.Alpha(.30)
	t.Focus = p.selection
	t.Inverse = p.heading
	t.InverseText = p.panel
	t.Success = p.live
	t.Warning = p.gold
	t.Danger = p.failure
	t.Scrollbar = p.muted.Alpha(.36)
	t.ScrollbarWidth = 5
	t.Font = "Noto Sans CJK SC"
	t.FontSize = 14
	t.Radius = controlRadius
	p.theme = t
	return &p
}

func imagePalettes(img image.Image) palettes {
	const hueBins = 24
	type bin struct{ area, score, a, b float64 }
	var bins [hueBins]bin
	var area float64
	bounds := img.Bounds()
	cols, rows := min(bounds.Dx(), 64), min(bounds.Dy(), 64)
	for row := range rows {
		y := bounds.Min.Y + (2*row+1)*bounds.Dy()/(2*rows)
		for col := range cols {
			x := bounds.Min.X + (2*col+1)*bounds.Dx()/(2*cols)
			pixel := color.NRGBAModel.Convert(img.At(x, y)).(color.NRGBA)
			if pixel.A == 0 {
				continue
			}
			weight := float64(pixel.A) / 255
			area += weight
			a, b := oklabChroma(pixel)
			chroma := math.Hypot(a, b)
			if chroma < .028 {
				continue
			}
			hue := math.Atan2(b, a) * 180 / math.Pi
			i := int((hue+360)/(360/hueBins)) % hueBins
			bins[i].area += weight
			bins[i].score += weight * min(chroma, .18)
			bins[i].a += weight * a
			bins[i].b += weight * b
		}
	}

	// Score neighboring hues together so colors near a bin edge stay grouped.
	var groups [hueBins]bin
	var best bin
	for i := range bins {
		group := &groups[i]
		for _, j := range [...]int{(i + hueBins - 1) % hueBins, i, (i + 1) % hueBins} {
			group.area += bins[j].area
			group.score += bins[j].score
			group.a += bins[j].a
			group.b += bins[j].b
		}
		if group.area >= area*.02 && group.score > best.score {
			best = *group
		}
	}
	if best.area == 0 {
		return makePalettes(colorSeed{}, colorSeed{})
	}
	seed := func(group bin) colorSeed {
		hue := math.Atan2(group.b, group.a) * 180 / math.Pi
		chroma := math.Hypot(group.a, group.b) / group.area
		return colorSeed{float32(hue), float32(min(chroma, .19))}
	}
	primary := seed(best)
	secondary := primary
	var secondaryScore float64
	for _, group := range groups {
		if group.area < area*.05 || group.score <= secondaryScore {
			continue
		}
		candidate := seed(group)
		if math.Abs(math.Remainder(float64(candidate.hue-primary.hue), 360)) >= 45 {
			secondary, secondaryScore = candidate, group.score
		}
	}
	return makePalettes(primary, secondary)
}

func oklabChroma(pixel color.NRGBA) (a, b float64) {
	r, g, blue := linearSRGB(pixel.R), linearSRGB(pixel.G), linearSRGB(pixel.B)
	l := math.Cbrt(.4122214708*r + .5363325363*g + .0514459929*blue)
	m := math.Cbrt(.2119034982*r + .6806995451*g + .1073969566*blue)
	s := math.Cbrt(.0883024619*r + .2817188376*g + .6299787005*blue)
	return 1.9779984951*l - 2.4285922050*m + .4505937099*s,
		.0259040371*l + .7827717662*m - .8086757660*s
}

func linearSRGB(channel uint8) float64 {
	v := float64(channel) / 255
	if v <= .04045 {
		return v / 12.92
	}
	return math.Pow((v+.055)/1.055, 2.4)
}
