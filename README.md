# unmatte

Cut a flat-colour background out of an image **without the pixel fringe**, deterministically, from the command line.

![input, plain flood-fill delete, and unmatte side by side](docs/demo.png)

`unmatte` automates a trick many GIMP users do by hand:

1. **Fuzzy-select** the background from a point (contiguous region of similar colour).
2. **Grow** the selection by a pixel or two, so it covers the anti-aliased edge of the subject.
3. Apply **Color to Alpha** to that selection only.

Step 3 is what makes the edge clean. Instead of deleting pixels, it works out how much background colour is mixed into each edge pixel, removes exactly that, and stores the rest as partial transparency. The subject's interior is never touched, because the selection never reaches it.

It is a single static binary with no runtime dependencies, built for scripts and AI agents: the caller says *where* the background is, and the tool does the rest the same way every time.

## Install

Download a binary from the [releases page](https://github.com/greymd/unmatte/releases), or build from source:

```sh
cargo install --git https://github.com/greymd/unmatte
```

## Usage

```sh
unmatte input.png output.png --seed 2,2
```

`--seed X,Y` is a pixel that is known to be background (origin is the top-left corner). The background colour is read from the first seed.

```
Usage: unmatte <in.png> <out.png> --seed X,Y [--seed X,Y ...] [options]
       unmatte --gui [--port N]

Options:
  --seed X,Y                  Flood-fill start point in pixels, origin top-left (repeatable)
  --threshold N               Colour tolerance for the selection, 0-255 [default: 15]
  --grow N                    Grow the selection by N px before Color to Alpha [default: 2]
  --color RRGGBB              Background colour [default: colour of the first seed pixel]
  --diagonal                  Let the flood fill cross diagonal gaps (8-connected)
  --classic                   Plain GIMP-style Color to Alpha in the grown edge (no local normalisation)
  --transparency-threshold N  Colour distance (0-255) at or below which a pixel is fully transparent [default: 0]
  --opacity-threshold N       Colour distance (0-255) at or above which a pixel stays fully opaque [default: 255]
  --preview FILE              Also write the result flattened onto a solid colour, for inspection
  --preview-bg RRGGBB         Colour used by --preview [default: ff00ff]
  --gui                       Serve a click-to-remove web UI on 127.0.0.1 instead of processing a file
  --port N                    Port for --gui [default: 8686]
```

A one-line JSON summary is printed to stdout:

```json
{"width":400,"height":400,"background":"00ff00","flooded_px":100871,"selected_px":103827,"transparent_px":99136,"selected_ratio":0.6489}
```

### Enclosed regions

A flood fill cannot reach background that is fully enclosed by the subject, such as the gap between an arm and the body. Add one seed per enclosed region:

```sh
unmatte input.png output.png --seed 2,2 --seed 190,190
```

### Choosing values

| Option | Guidance |
|---|---|
| `--grow` | 1 to 3. It should cover the soft edge but stay **smaller than the outline thickness**; too large and it starts eating into the subject. |
| `--threshold` | Raise it if JPEG noise or a slight gradient stops the fill early. Lower it if the fill leaks into pale parts of the subject. |
| `--preview` | Flattens the result onto magenta so leftover fringe or holes are easy to see. |

## GUI

For working by hand, the same binary serves a small web UI:

```sh
unmatte --gui
```

Open the printed address (`http://127.0.0.1:8686/`) in a browser, then drop, paste or open an image and click the background. Each click is one run of the same algorithm as the command line, seeded at that pixel, using the Threshold, Grow, Diagonal and Classic settings in the toolbar.

| Action | Input |
|---|---|
| Remove background | Click it (once per enclosed region) |
| Scroll | Mouse wheel (Shift for sideways), middle-drag, or Space + drag |
| Zoom | Ctrl/Cmd + wheel, pinch, `+` `-`, `0` to fit, `1` for 100% |
| Undo / Redo | Ctrl/Cmd+Z / Ctrl/Cmd+Shift+Z |
| Save PNG | Ctrl/Cmd+S |

The Backdrop menu swaps the checkerboard for a solid colour so leftover fringe is easy to see, and the status bar shows the pixel coordinates and colour under the pointer (handy for picking `--seed` values).

The server listens on the loopback interface only and keeps no state; the image lives in the browser tab. PNG files are decoded and encoded by `unmatte` itself, so the result matches the command line byte for byte. Other formats (JPEG, WebP, ...) are decoded by the browser.

## How the edge is computed

For every selected pixel, Color to Alpha finds the smallest alpha that could explain the pixel as "some colour blended over the background", then solves for that colour. Compositing the result back onto the original background reproduces the input.

Plain Color to Alpha has one weakness: a solid colour that is not the exact opposite of the background (dark brown ink on a green screen, say) is also rated as partly transparent, which tints it when placed on a new background. By default `unmatte` therefore rates each pixel in the grown edge against the most opaque colour found right next to it in the edge zone, so solid ink stays solid and only genuinely blended pixels become translucent. `--classic` turns this off and gives the plain GIMP result.

Pixels reached by the flood fill itself always get the plain conversion.

The alpha formula follows GEGL's `gegl:color-to-alpha`, the operation behind GIMP's *Colors > Color to Alpha*.

## Limitations

- PNG in, PNG out (8-bit RGBA output). The GUI also opens whatever else the browser can decode.
- The background must be a roughly uniform colour. Gradients and photographs need a different tool.
- Colours are processed as stored (no linear-light conversion), like GIMP's default for this filter.

## For AI agents

[`skills/unmatte/SKILL.md`](skills/unmatte/SKILL.md) is an agent skill that teaches a multimodal agent the loop: look at the image, pick seeds, run, inspect the preview, adjust.

## License

MIT
