# Themes

A theme is one small text file with the extension `.cbtheme`. It holds colours only, never code,
so a file from someone else cannot do anything but change how the app looks.

## Install a theme

- Open Settings (the gear), press **Install theme...** and choose the file; or
- drop the `.cbtheme` file anywhere in the app window.

The theme is applied at once and copied to the `themes` folder in the app's local data folder.
Installing a file with the same `id` again updates it. To remove one, press the bin icon on its
card in Settings. Examples: the `themes` folder of the repository (`kapton`, `blueprint`, `silkscreen`).

## Make your own

1. In Settings pick a theme close to what you want and press **Save a copy...**. You get a file
   with every colour written out and an `id` of the form `my-...`.
2. Open it in a text editor and change the colours.
3. Keep the file name equal to the `id` plus `.cbtheme` (`my-theme.cbtheme` for `"id": "my-theme"`).
4. Install it. If something is wrong, the message says which field to fix.

## The file

```json
{
  "schema": 1,
  "id": "kapton",
  "name": "Kapton",
  "author": "You",
  "version": "1.0.0",
  "appearance": "dark",
  "colors": { "background": "#1a1206", "text": "#f6ead2", "accent": "#e8a33d" },
  "radius": 8
}
```

| Field | Required | Meaning |
|---|---|---|
| `schema` | yes | Always `1`. |
| `id` | yes | Lowercase letters, digits and hyphens, 1 to 40 characters, not starting with a hyphen. Not `system` or a built-in name (`bench`, `graphite`, `soldermask`, `violet`, `high-contrast`). |
| `name` | yes | Shown in Settings, 1 to 40 characters. |
| `author`, `version` | no | Up to 60 and 20 characters. |
| `appearance` | yes | `light` or `dark`. Sets the window frame, scrollbars and form controls. |
| `radius` | no | Corner roundness in pixels, 0 to 16. Default 8. |
| `colors.background` | yes | The window. |
| `colors.text` | yes | Main text. |
| `colors.accent` | yes | Primary button, selection, focus ring. |
| `colors.surface` | no | Panels and dialogs. Default: a little towards the text colour. |
| `colors.raised` | no | Inputs, hover and selected fills. |
| `colors.border` | no | Hairlines. A clearly visible one (3:1) also outlines controls. |
| `colors.muted` | no | Secondary text. |
| `colors.onAccent` | no | Text on the accent. Default: black or white, whichever reads better. |
| `colors.hot`, `colors.cold` | no | Hot and cold findings. |
| `colors.ok`, `colors.warn` | no | Good and caution states. |
| `colors.stage` | no | The area behind images. |

Missing optional colours are worked out from the others. Colours are `#rgb` or `#rrggbb` only.

## Limits

- File size up to 64 KB, plain UTF-8 JSON. Unknown keys are ignored.
- No `rgb()`, colour names, gradients, images or fonts. Thermal images keep their fixed palette.
- Keep the accent clearly different from `hot` and `cold`: the only strong colour on screen
  should mean temperature.
- Aim for a contrast of 4.5 or more between `text` and `background`, `muted` and `surface`,
  `hot` and `cold` on `surface`, and `onAccent` on `accent`. Settings marks a theme "Low contrast"
  when `text`, `muted`, `hot`, `cold`, `ok` or `warn` is below 4.5 against the background or
  surfaces, or `onAccent` is below 4.5 on `accent`. The app then adjusts those colours on screen
  only, so they can be read; the theme file is not changed.
- A file that cannot be read is skipped, never breaks the app. Settings lists it with the reason.
