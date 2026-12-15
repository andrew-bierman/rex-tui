---
title: Preserve Rune modal focus and page geometry through inspector changes
date: 2026-12-15
category: ui-bugs
module: Rex Rune Diagnostics
problem_type: ui_bug
component: development_workflow
severity: medium
symptoms:
  - Restricted keyboard navigation could tab out of the selected Diagnostics row and lose the route back.
  - The inspector docked in dialogs with less than 900 points of usable width.
  - A key first pressed inside the dialog could repeat into the terminal after dismissal.
root_cause: logic_error
resolution_type: code_fix
tags: [rune, accessibility, focus, modal, responsive-layout]
---

# Rune modal focus and inspector layout

## Problem

The Diagnostics sidebar uses Rune's tab group, which selects rows on arrow navigation. With macOS Full Keyboard Access off, Rune's Tab filter omits a tab that has no keyboard handler. The inspector also used the viewport width to choose its layout even though the dialog subtracts a gutter and caps the resulting surface.

## Solution

Attach a scoped Return handler to the selected tab and keep the other rows in the group for arrow navigation. Give the inspector toggle a stable key whose label changes with visibility. Rune can then retain focus when the dialog resizes or the button label changes. The selection marker remains visible while the focus ring follows the keyboard.

Measure the docking threshold on the same zoom-adjusted, clamped width used to lay out the dialog. Give the overlay absolute positioning inside the body so the header and sidebar keep their bounds. Wrap the underlying page copy within the exposed column while the overlay is open.

Rune's modal handles Escape and restores widget focus. Terminal input follows the active Rex view, so the dialog doesn't issue a server focus request on dismissal. Require a forwarded press before passing a repeat or release to the terminal.

## Prevention

Exercise both restricted and full Tab order through the actual Rune runtime. Keep the inspector open across 900 → 899 → 900 usable points and assert the selected row and toggle focus at each width. Send a physical press in the modal, dismiss with Escape, and check outboxes across held-key repeats and releases. Exercise the same sequence after replacing the active pane and verify which pane receives the next fresh key. [Diagnostics tests](../../../src/app/diagnostics_tests.rs)
