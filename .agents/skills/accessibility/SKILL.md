---
name: accessibility
description: "Make new or changed UI usable by keyboard and assistive technology: semantics, labels, focus, announcements, reduced motion and forced colors. Use whenever a change adds or alters an interactive control, page, dialog or dynamic status, even when accessibility is not mentioned."
---

# Accessibility

Every new or changed interactive surface must be operable and understandable with keyboard and assistive technology. Apply this skill even when accessibility is not named in the request.

## Baseline behavior

- Build on gpui-base's controls (`Switch`, `RadioGroup`, `Select`, `Input`, `Slider`, `Tabs`), which give the accessibility tree the control's role, state and keys; a custom element sets its role and its selected, checked or expanded state itself. Every control has an accessible label (`accessibility_label`, `aria_label`) naming what the row beside it shows.
- Icon-only actions have localized action labels. Decorative icons are hidden from the accessibility tree. Keep logical tab order and appropriate arrow-key navigation for tablists, toolbars, lists and trees; pointer-only actions need keyboard equivalents.
- Focus remains visible. Modals trap focus; dismissible overlays support Escape and restore focus. Page/tab changes, failed operations and disposal do not leave focus on removed elements.
- Announce important dynamic results once. Prefer polite status for ordinary progress/completion; reserve assertive alerts for urgent interruptions. Avoid duplicating visible status with multiple live regions/signals.
- Disabled/unavailable states explain the actual reason and preserve access to that explanation. Loading, validation and errors remain accessible. Respect reduced motion and forced colors (`ux-theming`).

## Shared help and rich content

A feature with substantial shortcuts or non-trivial visual content (a remote desktop, a camera) needs discoverable shortcuts and an equivalent accessible representation; a basic labeled setting does not. The workbench has no shared accessibility help or announcement service yet: a feature that needs one includes that foundation in its scope or reports the dependency, rather than inventing a per-page substitute.

## Verification

Exercise keyboard navigation, focus restoration, labels and dynamic announcements in representative states. A test can read the accessibility tree a window builds (gpui-base's `test_support::snapshots`), but it does not prove what VoiceOver, Narrator/NVDA or Orca announces. For changes affecting screen-reader behavior, obtain native evidence where available and name manual/unverified checks. Validation follows `workbench` and `cross-platform-validation`.
