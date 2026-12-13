---
name: unmatte
description: Remove a flat single-colour background (white, green screen, etc.) from an illustration or character image with clean anti-aliased edges and no pixel fringe, using the deterministic unmatte CLI. Use when asked to cut out a subject, make a background transparent, or clean up a cutout whose edges show speckles or a halo.
---

# Cutting out a flat-colour background with unmatte

`unmatte` flood-selects the background from seed points you choose, grows the selection over the subject's soft edge, and applies Color to Alpha there. You supply the judgement (where the background is); the tool does the pixel work deterministically.

Use it only when the background is one roughly uniform colour. For photographs or gradient backgrounds, use a different method.

## Setup

Check `unmatte --version`. If it is missing, install it with `cargo install --git https://github.com/greymd/unmatte`, or download a binary from https://github.com/greymd/unmatte/releases.

Input must be PNG. Convert other formats first.

## Procedure

1. **Look at the image** and note its pixel size. Find the background.
2. **Pick a seed**: a pixel that is certainly background, away from the subject. A corner such as `2,2` usually works. Coordinates are `X,Y` in pixels from the top-left.
3. **Find enclosed background**: regions the outer background cannot reach, such as the gap inside a bent arm, between legs, or inside an "OK" hand sign. Pick one seed inside each.
4. **Run**, always with a preview:

   ```sh
   unmatte in.png out.png --seed 2,2 --seed 412,655 --preview preview.png
   ```

5. **Check the JSON** on stdout.
   - `background` must be the colour you expect. If it is not, a seed landed on the subject; pick another.
   - `selected_ratio` should roughly match the share of the image that is background. Near 0 means the fill was blocked; near 1 means it leaked into the subject.
6. **Look at `preview.png`** (the result on magenta) and fix what you see, changing one thing at a time:

   | Symptom | Fix |
   |---|---|
   | Background remains in an enclosed area | Add a `--seed` inside it |
   | Thin halo of background colour around the subject | Raise `--grow` by 1 (rarely above 3) |
   | Outline looks thinned or eaten, pale ring inside the edge | Lower `--grow` |
   | Speckles or patches of background left over | Raise `--threshold` (try 25, then 40) |
   | Pale parts of the subject vanished | Lower `--threshold`; if the fill leaks through a gap in the outline, the image needs manual repair first |
   | Preview colour clashes with the subject | `--preview-bg RRGGBB` |

7. Deliver `out.png`. Delete the preview unless asked for it.

## Notes

- Defaults: `--threshold 15 --grow 2`. Keep `--grow` smaller than the outline thickness.
- The background colour comes from the first seed. Override with `--color RRGGBB` if that pixel is noisy.
- Re-running with the same arguments gives the same output, so report the final command with the result.
