---
name: ux-theming
description: "Colours, themes and native materials: semantic colour tokens, light and dark, macOS vibrancy and Windows Mica, focus and interaction states, forced colors. Use when changing colours, theme behaviour, window materials, or hover, focus and selected states."
---

# Theming

## Target and migration

Colour roles live in one place, `theme::Colors` in the workbench, with a scheme each for dark, light and high contrast (`Scheme`). A view picks a role by what an element means and never writes a literal colour; a new meaning adds a role to every scheme. Sizes, spacing, type sizes and radii come from the same module (`space`, `size`, `text`, `Radii`, which differ by platform). The Theme setting chooses the scheme or follows the system's appearance (`Scheme::for_setting`).

High contrast is a scheme of its own, chosen explicitly until the platform layer reports the system's forced-colours setting; a change that depends on that report says it is not there yet rather than claiming support.

## Native materials

macOS vibrancy and supported Windows Mica are native window effects, set through the window's background appearance, not effects any element can carry. Areas meant to reveal the material are drawn transparent; every other surface stays opaque. Use real availability and OS version/session constraints. Unsupported/disabled material uses a coherent opaque theme.

Check light and dark foreground readability, focused/unfocused window states and theme changes at runtime. Avoid double tinting or an unexplained washed-out light surface. A macOS inspection does not establish Windows Mica behavior; see `cross-platform-validation`.

## Interaction and accessibility

Hover, active, selected, disabled and keyboard focus have consistent semantic styling. Every focusable control draws `Theme::focus_ring` for keyboard focus; GPUI draws no outline, so the ring is an inset shadow. Keep sufficient contrast. Do not encode meaningful state by color alone; use labels, icons or shapes and the control's accessible state (checked, selected, disabled). Honor forced-colors and reduced-motion preferences. OS forced-colors testing and a product high-contrast theme are distinct evidence.

Use `accessibility` and the visual check in `workbench` for relevant inspections. Report missing theme foundations or untested native materials accurately.
